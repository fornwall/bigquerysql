//! `REGEXP_EXTRACT_GROUPS`, whose result has a field for each capturing group of its pattern.

use std::borrow::Cow;

use super::argument_check::Arguments;
use crate::analyzer::types::explicit_cast_allowed;
use crate::ascii::NameSet;
use crate::bigquery::type_name::{self, TypeNames};
use crate::error::Result;
use crate::lexer::c_escape;
use crate::resolved as r;
use crate::types::{StructField, Type};

/// The STRUCT with a field for each group of the pattern. The type of a field is that of the text,
/// or the one that the name of its group ends in, as in `n__INT64`.
pub(super) fn result(call: &Arguments<'_>) -> Result<Type> {
    let (args, span) = (call.args, call.span);
    let pattern = pattern(&args[1]);
    let names = match capturing_groups(&pattern) {
        Ok(names) => names,
        Err(problem) => {
            let problem: String = problem.bytes().map(c_escape).collect();
            reject!(
                span,
                "Cannot parse regular expression: {problem}; Invalid regexp"
            );
        }
    };
    if names.is_empty() {
        reject!(
            span,
            "Regular expression does not contain any capturing groups"
        );
    }
    let text = args[1].ty();
    let mut seen = NameSet::default();
    let mut fields = Vec::with_capacity(names.len());
    for name in &names {
        let (field, _) = field_and_type_name(name);
        if !field.is_empty() && !seen.insert(field) {
            reject!(
                span,
                "Regular expression contains duplicate capturing group name: {field}"
            );
        }
        fields.push(StructField {
            name: (!field.is_empty()).then(|| field.to_owned()),
            ty: text.clone(),
        });
    }
    for (field, name) in fields.iter_mut().zip(names) {
        let (_, type_name) = field_and_type_name(name);
        if type_name.is_empty() {
            continue;
        }
        let Some(ty) = type_name::lookup(type_name, TypeNames::BuiltinOnly) else {
            reject!(
                span,
                "Expected a type name as the suffix of the capturing group '{name}' in the regexp \
                 argument to REGEXP_EXTRACT_GROUPS. The suffix '{type_name}' is not a valid type \
                 name."
            );
        };
        field.ty = ty;
    }
    for (index, field) in fields.iter().enumerate() {
        if !explicit_cast_allowed(text, &field.ty) {
            let group = match &field.name {
                Some(name) => Cow::Borrowed(name.as_str()),
                None => (index + 1).to_string().into(),
            };
            reject!(
                span,
                "The extracted value for capturing group {group} cannot be cast from {text} to {}",
                field.ty
            );
        }
    }
    Ok(Type::Struct(fields.into()))
}

/// `call`, which has the type [`result`], as the call that gives texts, cast to that type if it
/// has other fields too.
pub(crate) fn of_texts(mut call: r::Expr) -> r::Expr {
    let r::Expr::FunctionCall { args, ty, .. } = &mut call else {
        unreachable!("the call that `result` was asked for");
    };
    let text = args[1].ty();
    let mut fields = ty.struct_fields().expect("the type of `result`").to_vec();
    if fields.iter().all(|field| field.ty.equals(text)) {
        return call;
    }
    for field in &mut fields {
        field.ty = text.clone();
    }
    let named = std::mem::replace(ty, Type::Struct(fields.into()));
    r::Expr::cast(call, named)
}

/// The pattern, with each byte of a BYTES one as the character that RE2 takes it for.
fn pattern(arg: &r::Expr) -> Cow<'_, str> {
    match arg {
        r::Expr::Literal {
            value: r::Value::String(pattern),
            ..
        } => Cow::Borrowed(pattern),
        r::Expr::Literal {
            value: r::Value::Bytes(pattern),
            ..
        } => pattern.iter().copied().map(char::from).collect(),
        _ => unreachable!("`ArgumentCheck::RegexpGroups` requires a literal"),
    }
}

fn field_and_type_name(group: &str) -> (&str, &str) {
    group.rsplit_once("__").unwrap_or((group, ""))
}

/// The names of the capturing groups of a pattern in RE2's syntax, empty for a group without
/// one, or what is wrong with its brackets. Whoever evaluates the call finds other mistakes.
fn capturing_groups(pattern: &str) -> std::result::Result<Vec<&str>, String> {
    let mut names = Vec::new();
    let mut open = 0_usize;
    let mut rest = pattern;
    while let Some(next) = rest.chars().next() {
        if let Some(quoted) = rest.strip_prefix(r"\Q") {
            rest = quoted.split_once(r"\E").map_or("", |(_, after)| after);
        } else if next == '[' {
            rest = after_class(rest)?;
        } else if rest.starts_with("(?") {
            let group = PerlGroup::read(rest)?;
            names.extend(group.name);
            open += usize::from(group.opens);
            rest = group.after;
        } else {
            match next {
                '(' => {
                    names.push("");
                    open += 1;
                }
                ')' if open == 0 => return Err(format!("unexpected ): {pattern}")),
                ')' => open -= 1,
                _ => {}
            }
            rest = after_character(rest)?;
        }
    }
    if open > 0 {
        return Err(format!("missing ): {pattern}"));
    }
    Ok(names)
}

/// What follows the first character of `text`, or the escaped one.
fn after_character(text: &str) -> std::result::Result<&str, String> {
    let mut rest = text.chars();
    if rest.next() == Some('\\') && rest.next().is_none() {
        return Err(r"trailing \".to_owned());
    }
    Ok(rest.as_str())
}

/// What follows the character class that `text` starts with.
fn after_class(text: &str) -> std::result::Result<&str, String> {
    let mut rest = &text[1..];
    rest = rest.strip_prefix('^').unwrap_or(rest);
    let mut is_first = true;
    while !rest.is_empty() {
        if !is_first && let Some(after) = rest.strip_prefix(']') {
            return Ok(after);
        }
        is_first = false;
        let named = rest
            .strip_prefix("[:")
            .and_then(|name| name.split_once(":]"));
        rest = match named {
            Some((_, after)) => after,
            None => after_character(rest)?,
        };
    }
    Err(format!("missing ]: {text}"))
}

/// A `(?`, up to the pattern in the group if it opens one.
struct PerlGroup<'a> {
    name: Option<&'a str>,
    opens: bool,
    after: &'a str,
}

impl<'a> PerlGroup<'a> {
    fn read(text: &'a str) -> std::result::Result<Self, String> {
        let bad_operator = |length: usize| format!("invalid perl operator: {}", &text[..length]);
        for operator in ["(?=", "(?!", "(?<=", "(?<!"] {
            if text.starts_with(operator) {
                return Err(bad_operator(operator.len()));
            }
        }
        if let Some(name) = text
            .strip_prefix("(?P<")
            .or_else(|| text.strip_prefix("(?<"))
        {
            let invalid = |group: &str| format!("invalid named capture group: {group}");
            let Some((name, after)) = name.split_once('>') else {
                return Err(invalid(text));
            };
            let in_a_name = |c: char| c.is_ascii_alphanumeric() || c == '_' || !c.is_ascii();
            if name.is_empty() || !name.chars().all(in_a_name) {
                return Err(invalid(&text[..text.len() - after.len()]));
            }
            return Ok(PerlGroup {
                name: Some(name),
                opens: true,
                after,
            });
        }
        let mut flags = text["(?".len()..].chars();
        let mut negated = false;
        let mut has_flags = false;
        loop {
            match flags.next() {
                Some('i' | 'm' | 's' | 'U') => has_flags = true,
                Some('-') if !negated => {
                    negated = true;
                    has_flags = false;
                }
                Some(end @ (':' | ')')) if has_flags || !negated => {
                    return Ok(PerlGroup {
                        name: None,
                        opens: end == ':',
                        after: flags.as_str(),
                    });
                }
                _ => return Err(bad_operator(text.len() - flags.as_str().len())),
            }
        }
    }
}

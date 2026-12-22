use crate::analyzer::expr::CallArguments;
use crate::ascii;
use crate::ascii::EqIgnoreCase as _;
use crate::ast;
use crate::catalog::TableValuedFunctionArgument;
use crate::error::{Error, Result, Span};
use crate::function::BuiltinFunction;

use super::signature::{BIGQUERY_GROUP, Param, accepts_at_most, requires_at_least};

/// The name in `name => value`.
#[derive(Clone, Copy)]
pub(in crate::analyzer) struct ArgumentName<'a> {
    pub(in crate::analyzer) name: &'a str,
    pub(in crate::analyzer) span: Span,
}

/// Rejects a repeated name, an argument by position after a named one and an incomplete run of
/// repeated arguments, where a signature of `builtin` declares the names and takes as many
/// arguments.
pub(super) fn check_named_arguments(
    builtin: BuiltinFunction,
    names: &[Option<ArgumentName<'_>>],
    span: Span,
) -> Result<()> {
    let Some(positional) = names.iter().position(Option::is_some) else {
        return Ok(());
    };
    let mut candidates = (builtin.definition().signatures.iter())
        .filter(|signature| undeclared_name(signature.params, names).is_none())
        .filter(|signature| signature.takes(names.len()))
        .peekable();
    if candidates.peek().is_none() {
        return Ok(());
    }
    if let Some(misplaced) = misplaced_argument(names) {
        return Err(misplaced.error(&full_name(builtin)));
    }
    if candidates.any(|signature| {
        signature.repeated() > 0 && signature.repeated_end(names.len()) > positional
    }) {
        return Err(Error::invalid_clause_argument(
            Some(span),
            format!(
                "Call to function {} is missing repeated arguments.",
                full_name(builtin)
            ),
        ));
    }
    Ok(())
}

/// Where each argument of a call is in the SQL.
pub(in crate::analyzer) enum ArgumentSpans<'a> {
    Source(CallArguments<'a>),
    Each(Vec<Option<Span>>),
    With(&'a dyn Fn(usize) -> Option<Span>),
}

impl ArgumentSpans<'_> {
    pub(in crate::analyzer) fn at(&self, index: usize) -> Option<Span> {
        match self {
            ArgumentSpans::Source(args) => args.get(index).map(ast::Expr::span),
            ArgumentSpans::Each(spans) => *spans.get(index)?,
            ArgumentSpans::With(span) => span(index),
        }
    }
}

pub(in crate::analyzer) fn argument_value(arg: &ast::Expr) -> &ast::Expr {
    match arg {
        ast::Expr::NamedArgument { value, .. } => value,
        ast::Expr::ExpressionWithAlias { expr, .. } => expr,
        _ => arg,
    }
}

/// The position of `name` among the names a signature declares.
pub(in crate::analyzer) fn position_of_name<'n>(
    declared: impl IntoIterator<Item = Option<&'n str>>,
    name: &str,
) -> Option<usize> {
    declared
        .into_iter()
        .position(|declared| declared.is_some_and(|declared| declared.eq_ignore_case(name)))
}

/// The first of `names` that `params` does not declare.
pub(super) fn undeclared_name<'a>(
    params: &[Param],
    names: &[Option<ArgumentName<'a>>],
) -> Option<&'a str> {
    let declared = || params.iter().map(|param| param.named_argument_name());
    names
        .iter()
        .flatten()
        .map(|name| name.name)
        .find(|name| position_of_name(declared(), name).is_none())
}

pub(in crate::analyzer) enum Misplaced<'a> {
    RepeatedName(ArgumentName<'a>),
    PositionalAfterNamed { last_named: ArgumentName<'a> },
}

impl Misplaced<'_> {
    pub(in crate::analyzer) fn error(&self, function_name: &str) -> Error {
        match self {
            Misplaced::RepeatedName(entry) => Error::invalid_clause_argument(
                Some(entry.span),
                format!(
                    "Duplicate named argument {} found in call to function {function_name}",
                    entry.name,
                ),
            ),
            Misplaced::PositionalAfterNamed { last_named } => Error::invalid_clause_argument(
                Some(last_named.span),
                format!(
                    "Call to function {function_name} must not specify positional arguments after \
                     named arguments; named arguments must be specified last in the argument list",
                ),
            ),
        }
    }
}

pub(in crate::analyzer) fn misplaced_argument<'a>(
    names: &[Option<ArgumentName<'a>>],
) -> Option<Misplaced<'a>> {
    let mut seen = ascii::NameSet::default();
    let mut last_named = None;
    let mut positional_after_named = false;
    for &name in names {
        match name {
            Some(name) => {
                if !seen.insert(name.name) {
                    return Some(Misplaced::RepeatedName(name));
                }
                last_named = Some(name);
            }
            None => positional_after_named |= last_named.is_some(),
        }
    }
    last_named
        .filter(|_| positional_after_named)
        .map(|last_named| Misplaced::PositionalAfterNamed { last_named })
}

pub(in crate::analyzer) fn not_found_in_signature(
    function_name: &str,
    name: ArgumentName<'_>,
) -> Error {
    Error::invalid_clause_argument(
        Some(name.span),
        format!(
            "Named argument {} not found in signature for call to function {function_name}",
            name.name
        ),
    )
}

pub(in crate::analyzer) fn does_not_exist_in_signature(name: &str) -> String {
    format!("Named argument `{name}` does not exist in signature")
}

pub(in crate::analyzer) fn at_argument(
    declared: Option<&str>,
    slot: usize,
    reason: &str,
) -> String {
    match declared {
        Some(name) => format!("Named argument `{name}`: {reason}"),
        None => format!("Argument {}: {reason}", slot + 1),
    }
}

pub(in crate::analyzer) fn requires_argument_name(name: &str, slot: usize) -> String {
    format!(
        "Positional argument at {} is invalid because argument `{name}` can only be referred to by name",
        slot + 1
    )
}

pub(in crate::analyzer) fn required_argument_is_not_provided(
    declared: Option<&str>,
    slot: usize,
) -> String {
    match declared {
        Some(name) => format!("Required named argument `{name}` is not provided"),
        None => format!(
            "Required positional argument number {} is not provided",
            slot + 1
        ),
    }
}

pub(in crate::analyzer) fn duplicates_positional_argument(declared: &str, slot: usize) -> String {
    format!(
        "Named argument `{declared}` duplicates positional argument {}, which also provides \
         `{declared}`",
        slot + 1
    )
}

fn full_name(builtin: BuiltinFunction) -> String {
    let group = match builtin.sql().group {
        Some(BIGQUERY_GROUP) => BIGQUERY_GROUP,
        _ => "GoogleSQL",
    };
    format!("{group}:{}", builtin.name())
}

pub(in crate::analyzer) fn named_argument_value(expr: &ast::Expr) -> &ast::Expr {
    match expr.unparenthesized() {
        ast::Expr::NamedArgument { value, .. } => value,
        _ => expr,
    }
}

pub(in crate::analyzer) fn tvf_argument_name(
    argument: &ast::TvfArgument,
) -> Option<ArgumentName<'_>> {
    let ast::TvfArgumentValue::Expr(expr) = &argument.value else {
        return None;
    };
    match expr.unparenthesized() {
        ast::Expr::NamedArgument { name, .. } => Some(ArgumentName {
            name: name.as_str(),
            span: name.span,
        }),
        _ => None,
    }
}

/// Checks the names and number of a call's arguments against parameters that declare `declared`,
/// the first `required` of which take an argument; any number may fill a repeated last one. The
/// error is why the signature does not match.
pub(in crate::analyzer) fn check_names_and_arity(
    names: &[Option<ArgumentName<'_>>],
    declared: &[Option<&str>],
) -> std::result::Result<(), String> {
    let undeclared =
        |name: &&ArgumentName<'_>| position_of_name(declared.iter().copied(), name.name).is_none();
    if let Some(name) = names.iter().flatten().find(undeclared) {
        Err(does_not_exist_in_signature(name.name))
    } else if names.len() < declared.len() {
        Err(requires_at_least(declared.len(), names.len(), ""))
    } else if names.len() > declared.len() {
        Err(accepts_at_most(declared.len(), names.len(), ""))
    } else {
        Ok(())
    }
}

/// The argument each of the parameters that declare `declared` takes. The names are declared and
/// follow the arguments given by position.
pub(in crate::analyzer) fn bind_declared_names(
    names: &[Option<ArgumentName<'_>>],
    declared: &[Option<&str>],
) -> std::result::Result<Vec<usize>, String> {
    let Some(first_named) = names.iter().position(Option::is_some) else {
        return Ok((0..names.len()).collect());
    };
    let mut arguments = vec![usize::MAX; declared.len()];
    for (argument, name) in names.iter().enumerate() {
        let Some(name) = name else {
            arguments[argument] = argument;
            continue;
        };
        let slot = position_of_name(declared.iter().copied(), name.name)
            .expect("the caller checked that the name is declared");
        if slot < first_named {
            return Err(duplicates_positional_argument(name.name, slot));
        }
        arguments[slot] = argument;
    }
    if let Some(slot) = arguments
        .iter()
        .position(|argument| *argument == usize::MAX)
    {
        return Err(required_argument_is_not_provided(declared[slot], slot));
    }
    Ok(arguments)
}

pub(in crate::analyzer) fn declared_tvf_slot(
    arguments: &[TableValuedFunctionArgument],
    name: &str,
) -> Option<usize> {
    position_of_name(
        arguments.iter().map(|argument| argument.name.as_deref()),
        name,
    )
}

pub(in crate::analyzer) fn tvf_argument_slots(
    arguments: &[TableValuedFunctionArgument],
    names: &[Option<ArgumentName<'_>>],
    implicit_index: Option<usize>,
) -> Vec<usize> {
    let positional = (0..).filter(|slot| Some(*slot) != implicit_index);
    names
        .iter()
        .zip(positional)
        .map(|(name, position)| {
            name.and_then(|name| declared_tvf_slot(arguments, name.name))
                .unwrap_or(position)
        })
        .collect()
}

pub(in crate::analyzer) fn bind_tvf_arguments(
    arguments: &[TableValuedFunctionArgument],
    names: &[Option<ArgumentName<'_>>],
    implicit_index: Option<usize>,
) -> std::result::Result<Vec<usize>, String> {
    let undeclared = |name: &&ArgumentName<'_>| declared_tvf_slot(arguments, name.name).is_none();
    if let Some(name) = names.iter().flatten().find(undeclared) {
        return Err(does_not_exist_in_signature(name.name));
    }
    let slots = tvf_argument_slots(arguments, names, implicit_index);
    let mut filled = vec![false; arguments.len()];
    if let Some(index) = implicit_index {
        filled[index] = true;
    }
    // A slot filled twice is reported before an argument given the wrong way.
    let mut wrong_way = None;
    for (name, &slot) in names.iter().zip(&slots) {
        let argument = &arguments[slot];
        let declared = argument.name.as_deref();
        if let Some(name) = name {
            if filled[slot] {
                let declared = declared.expect("the name found this slot");
                return Err(duplicates_positional_argument(declared, slot));
            }
            if argument.positional_only {
                wrong_way.get_or_insert_with(|| does_not_exist_in_signature(name.name));
            }
        } else if argument.named_only {
            let declared = declared.expect("a named-only argument has a name");
            wrong_way.get_or_insert_with(|| requires_argument_name(declared, slot));
        }
        filled[slot] = true;
    }
    if let Some(reason) = wrong_way {
        return Err(reason);
    }
    if let Some(slot) =
        (0..arguments.len()).find(|slot| !filled[*slot] && !arguments[*slot].optional)
    {
        return Err(required_argument_is_not_provided(
            arguments[slot].name.as_deref(),
            slot,
        ));
    }
    Ok(slots)
}

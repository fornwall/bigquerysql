use crate::analyzer::types::{
    Operand, is_literal, is_untyped_argument, is_untyped_empty_array, is_untyped_null_argument,
};
use crate::ascii::AsciiCase as _;
use crate::ascii::EqIgnoreCase as _;
use crate::error::{Error, Result, Span};
use crate::resolved as r;
use crate::stable_sort;
use crate::types::Type;

use super::argument_set::distinct_members;
use super::named::{NamedCall, WrittenName};
use super::signature::{CallInput, NoMatch, Render, Signature, extract_argument_text};
use crate::function::BuiltinFunction;
use std::fmt::Write as _;

#[derive(Clone)]
pub(super) enum Member<'a> {
    Written(&'a r::Expr),
    Element {
        ty: Type,
        literal: bool,
        parameter: bool,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Category {
    Expression,
    Parameter,
    LiteralNull,
    Literal,
    UntypedNull,
    UntypedEmptyArray,
    UntypedParameter,
}

impl Category {
    fn sort_class(self) -> u8 {
        match self {
            Category::Expression | Category::Parameter => 0,
            Category::Literal => 1,
            Category::LiteralNull
            | Category::UntypedNull
            | Category::UntypedEmptyArray
            | Category::UntypedParameter => 2,
        }
    }
}

impl Member<'_> {
    fn is_untyped(&self) -> bool {
        match self {
            Member::Written(e) => is_untyped_argument(e) || is_untyped_empty_array(e),
            Member::Element { .. } => false,
        }
    }

    pub(super) fn ty(&self) -> Option<&Type> {
        match self {
            Member::Written(e) => (!self.is_untyped()).then(|| e.ty()),
            Member::Element { ty, .. } => Some(ty),
        }
    }

    pub(super) fn operand(&self) -> Option<Operand<'_>> {
        Some(match self {
            Member::Written(e) => {
                if self.is_untyped() {
                    return None;
                }
                Operand::of(e)
            }
            Member::Element {
                ty,
                literal,
                parameter,
            } => Operand {
                ty,
                literal: *literal,
                parameter: *parameter,
                fields: crate::analyzer::types::Fields::FromType,
            },
        })
    }

    pub(super) fn category(&self) -> Category {
        match self {
            Member::Written(e) if is_untyped_null_argument(e) => Category::UntypedNull,
            Member::Written(e) if is_untyped_empty_array(e) => Category::UntypedEmptyArray,
            Member::Written(e) if is_untyped_argument(e) => Category::UntypedParameter,
            Member::Written(r::Expr::Parameter { .. }) => Category::Parameter,
            Member::Written(r::Expr::Literal {
                has_explicit_type: false,
                ..
            }) => Category::Literal,
            Member::Written(_) => Category::Expression,
            Member::Element { literal: true, .. } => Category::LiteralNull,
            Member::Element {
                parameter: true, ..
            } => Category::Parameter,
            Member::Element { .. } => Category::Expression,
        }
    }

    fn set_member_name(&self) -> String {
        match self {
            Member::Written(e) => set_member_name(e),
            Member::Element { ty, .. } => ty.internal_short_type_name(),
        }
    }

    fn set_type(&self) -> &Type {
        match self {
            Member::Written(e) => match self.category() {
                Category::UntypedNull | Category::UntypedParameter => &Type::Int64,
                _ => e.ty(),
            },
            Member::Element { ty, .. } => ty,
        }
    }

    fn set_debug_string(&self) -> String {
        match self.category() {
            Category::UntypedNull => "NULL".to_string(),
            Category::UntypedEmptyArray => "empty array".to_string(),
            Category::LiteralNull => format!("null {}", self.set_type().debug_string()),
            _ => self.set_type().debug_string(),
        }
    }

    fn set_order(&self, other: &Member<'_>) -> std::cmp::Ordering {
        let (ty, other_ty) = (self.set_type(), other.set_type());
        let (class, other_class) = (self.category().sort_class(), other.category().sort_class());
        ty.kind().cmp(&other_ty.kind()).then_with(|| {
            if class == other_class && !ty.is_simple_type() {
                self.set_debug_string().cmp(&other.set_debug_string())
            } else {
                class.cmp(&other_class)
            }
        })
    }

    pub(super) fn user_facing_name(&self) -> String {
        match self {
            Member::Written(e) => argument_user_facing_name(e),
            Member::Element { ty, .. } => ty.short_type_name(),
        }
    }
}

pub(in crate::analyzer) fn argument_type_set(args: &[&r::Expr]) -> String {
    member_type_set(&distinct_members(args.iter().copied().map(Member::Written)))
}

pub(super) fn member_type_set(members: &[Member<'_>]) -> String {
    let mut ordered: Vec<&Member<'_>> = members.iter().collect();
    stable_sort::sort_by(&mut ordered, |a, b| a.set_order(b));
    let names: Vec<String> = ordered.into_iter().map(Member::set_member_name).collect();
    format!("{{{}}}", names.join(", "))
}

fn untyped_argument_name(e: &r::Expr) -> Option<&'static str> {
    if is_untyped_null_argument(e) {
        Some("NULL")
    } else if is_untyped_empty_array(e) {
        Some("[]")
    } else {
        None
    }
}

pub(in crate::analyzer) fn unable_to_coerce(found: &str, expected: &str) -> String {
    format!("Unable to coerce type {found} to expected type {expected}")
}

pub(in crate::analyzer) fn argument_user_facing_name(e: &r::Expr) -> String {
    named_or(e, Type::short_type_name)
}

fn named_or(e: &r::Expr, name_of: fn(&Type) -> String) -> String {
    match untyped_argument_name(e) {
        Some(name) => name.to_string(),
        None => name_of(e.ty()),
    }
}

pub(in crate::analyzer) fn argument_debug_string(e: &r::Expr) -> String {
    if is_untyped_null_argument(e) {
        return argument_user_facing_name(e);
    }
    if is_untyped_empty_array(e) {
        return "empty array".to_string();
    }
    let r::Expr::Literal {
        value,
        ty,
        has_explicit_type: false,
        ..
    } = e
    else {
        return e.ty().debug_string();
    };
    let debug = ty.debug_string();
    match value {
        r::Value::Null => format!("null {debug}"),
        _ if !ty.is_simple_type() => debug,
        _ => format!("literal {debug}"),
    }
}

pub(in crate::analyzer) fn set_member_name(e: &r::Expr) -> String {
    named_or(e, Type::internal_short_type_name)
}

fn argument_types_text(args: &[r::Expr], input: CallInput<'_>) -> String {
    let mut written = String::new();
    let mut push = |index: usize, name: Option<&str>, arg: &r::Expr| {
        if index > 0 {
            written.push_str(", ");
        }
        if let Some(name) = name {
            written.push_str(name);
            written.push_str(" => ");
        }
        written.push_str(&argument_user_facing_name(arg));
        if index == 0 {
            written.push_str(input.first_argument_note());
        }
    };
    match input.named() {
        Some(named) => {
            for (index, (name, slot)) in named.written_order().enumerate() {
                push(index, name, &args[slot]);
            }
        }
        None => {
            for (index, arg) in args.iter().enumerate() {
                push(index, None, arg);
            }
        }
    }
    written
}

fn append_signatures(
    message: &mut String,
    b: BuiltinFunction,
    reasons: &[String],
    text: impl Fn(&Signature) -> String,
) -> usize {
    let mut listed = 0usize;
    for (signature, reason) in b.signatures().iter().zip(reasons) {
        if signature.disabled() {
            continue;
        }
        listed += 1;
        push_signature_listing(message, &text(signature), reason);
    }
    listed
}

/// Appends one candidate signature to a `No matching signature` message, with the reason the
/// call did not match it indented below.
fn push_signature_listing(message: &mut String, signature: &str, reason: &str) {
    message.push_str(SIGNATURE_LISTING);
    message.push_str(signature);
    for line in reason.split('\n') {
        message.push_str(REASON_LINE);
        message.push_str(line);
    }
}

/// Appends a user-defined function's signature, `name(T, ...)`, and the reason a call did not
/// match it to a `No matching signature` message. `arguments` gives each declared argument's
/// name and type; when the call names an argument, each declared name shows as `[name=>]T`.
pub(in crate::analyzer) fn push_user_defined_signature<'n>(
    message: &mut String,
    name: &str,
    arguments: impl Iterator<Item = (Option<&'n str>, String)>,
    by_name: bool,
    reason: &str,
) {
    let arguments: Vec<String> = arguments
        .map(|(argument, ty)| match argument.filter(|_| by_name) {
            Some(argument) => format!("[{argument}=>]{ty}"),
            None => ty,
        })
        .collect();
    push_signature_listing(
        message,
        &format!("{name}({})", arguments.join(", ")),
        reason,
    );
}

const SIGNATURE_LISTING: &str = "\n  Signature: ";

const REASON_LINE: &str = "\n    ";

const IN_DIFFERENTIAL_PRIVACY_CONTEXT: &str = " in DIFFERENTIAL_PRIVACY context";

/// Whether `message` is a "No matching signature" error for a differential privacy
/// aggregate whose every listed signature was rejected for its `report_format` argument,
/// which no BigQuery differential privacy aggregate accepts.
pub fn is_report_format_error(message: &str) -> bool {
    let rejected = super::does_not_exist_in_signature("report_format");
    message
        .split_once(SIGNATURE_LISTING)
        .is_some_and(|(call, listings)| {
            call.starts_with("No matching signature for ")
                && call.contains(IN_DIFFERENTIAL_PRIVACY_CONTEXT)
                && listings.split(SIGNATURE_LISTING).all(|listing| {
                    listing
                        .split_once(REASON_LINE)
                        .is_some_and(|(_, reason)| reason == rejected)
                })
        })
}

pub(super) fn no_matching_signature(
    b: BuiltinFunction,
    looked_up: &str,
    args: &[r::Expr],
    reasons: &[String],
    span: Span,
    input: CallInput<'_>,
) -> Error {
    let sql = b.sql();
    let sql_name = sql.sql_name(looked_up);
    let qualifier = sql.qualifier(b.kind());
    let mut message = match sql.no_match {
        NoMatch::DifferentialPrivacy => {
            let suffix = if args.is_empty() {
                " with no arguments".to_string()
            } else {
                format!(
                    " for argument types: {}",
                    argument_types_text(args, input.positional())
                )
            };
            let mut message = format!(
                "No matching signature for {qualifier} {sql_name}{IN_DIFFERENTIAL_PRIVACY_CONTEXT}\
                 {suffix}"
            );
            append_signatures(&mut message, b, reasons, |signature| {
                signature.differential_privacy_text(&sql_name)
            });
            return Error::no_matching_signature(Some(span), message);
        }
        NoMatch::NewLine => match sql.render {
            Render::DateAddOrSub => interval_call(qualifier, &sql_name, args, 1),
            Render::GenerateChronoArray => interval_call(qualifier, &sql_name, args, 2),
            Render::Extract(explicit) if !args.is_empty() => {
                let names: Vec<String> = args.iter().map(argument_user_facing_name).collect();
                format!(
                    "No matching signature for {qualifier} {sql_name} for argument types: {}",
                    extract_argument_text(explicit, &names, false)
                )
            }
            _ => no_matching_call(qualifier, &sql_name, args, "\n  Argument types: ", || {
                argument_types_text(args, input)
            }),
        },
        NoMatch::Inline => {
            let mut message =
                no_matching_call(qualifier, &sql_name, args, " for argument types: ", || {
                    argument_types_text(args, input)
                });
            if args.len() > 1 && string_literal_vs_bytes(&args[0], &args[1]) {
                message.push_str(STRING_LITERAL_TO_BYTES_HINT);
            }
            message
        }
        NoMatch::FirstAgainstTheRest(headline) => {
            first_against_rest(qualifier, headline.unwrap_or(&sql_name), args)
        }
        NoMatch::Subscript => unsupported_subscript(args),
        NoMatch::InlineOverAnArray(headline) => {
            let name = headline.unwrap_or(&sql_name);
            let mut message =
                no_matching_call(qualifier, name, args, " for argument types: ", || {
                    argument_types_text(args, input)
                });
            if let [lhs, rhs] = args
                && string_literal_vs_bytes_elements(lhs, rhs)
            {
                message.push_str(STRING_LITERAL_TO_BYTES_HINT);
            }
            message
        }
    };
    if !sql.hide_signatures {
        let signature_name = sql.signature_sql_name(looked_up);
        let listed = append_signatures(&mut message, b, reasons, |signature| {
            signature.user_facing_text(&sql, &signature_name, input.name_printing_style())
        });
        if listed == 0 {
            message = format!("Function not found: {}", b.name());
        }
    }
    Error::no_matching_signature(Some(span), message)
}

pub(in crate::analyzer) fn no_matching_user_defined_call(
    kind: &str,
    name: &str,
    args: &[r::Expr],
    written: &[Option<WrittenName<'_>>],
) -> String {
    no_matching_call(kind, name, args, "\n  Argument types: ", || {
        argument_types_text(
            args,
            CallInput::WRITTEN.with_named(&NamedCall::as_written(written)),
        )
    })
}

pub(in crate::analyzer) fn no_matching_call(
    qualifier: &str,
    sql_name: &str,
    args: &[r::Expr],
    separator: &str,
    argument_types: impl FnOnce() -> String,
) -> String {
    let mut message = format!("No matching signature for {qualifier} {sql_name}");
    if args.is_empty() {
        message.push_str(" with no arguments");
    } else {
        message.push_str(separator);
        message.push_str(&argument_types());
    }
    message
}

fn interval_call(qualifier: &str, sql_name: &str, args: &[r::Expr], interval_at: usize) -> String {
    let names: Vec<String> = args.iter().map(argument_user_facing_name).collect();
    if names.len() < interval_at + 2 {
        return no_matching_call(qualifier, sql_name, args, " for argument types: ", || {
            names.join(", ")
        });
    }
    let (before, rest) = names.split_at(interval_at);
    let interval = format!("INTERVAL {} {}", rest[0], rest[1]);
    let texts: Vec<&str> = before
        .iter()
        .map(String::as_str)
        .chain([interval.as_str()])
        .chain(rest[2..].iter().map(String::as_str))
        .collect();
    format!(
        "No matching signature for {qualifier} {sql_name} for argument types: {}",
        texts.join(", ")
    )
}

fn unsupported_subscript(args: &[r::Expr]) -> String {
    let position = args.get(1).map(argument_user_facing_name);
    let mut message = format!(
        "Subscript access using [{}] is not supported",
        position.unwrap_or_default()
    );
    if let Some(base) = args.first() {
        message.push_str(" on values of type ");
        message.push_str(&argument_user_facing_name(base));
    }
    message
}

fn first_against_rest(qualifier: &str, name: &str, args: &[r::Expr]) -> String {
    let Some((lhs, rest)) = args.split_first() else {
        return no_matching_call(qualifier, name, args, "", String::new);
    };
    let mut message = format!(
        "No matching signature for {qualifier} {name} for argument types {} and {}",
        argument_debug_string(lhs),
        argument_type_set(&rest.iter().collect::<Vec<_>>()),
    );
    if rest.iter().any(|rhs| string_literal_vs_bytes(lhs, rhs)) {
        message.push_str(STRING_LITERAL_TO_BYTES_HINT);
    }
    message
}

const STRING_LITERAL_TO_BYTES_HINT: &str = ". STRING and BYTES are different types that are not directly comparable. \
     To write a BYTES literal, use a b-prefixed literal such as b'bytes value'";

fn string_literal_vs_bytes(lhs: &r::Expr, rhs: &r::Expr) -> bool {
    let string_literal = |e: &r::Expr| *e.ty() == Type::String && is_literal(e);
    (string_literal(lhs) && *rhs.ty() == Type::Bytes)
        || (*lhs.ty() == Type::Bytes && string_literal(rhs))
}

fn string_literal_vs_bytes_elements(lhs: &r::Expr, array: &r::Expr) -> bool {
    let Type::Array(element) = array.ty() else {
        return false;
    };
    (*lhs.ty() == Type::String && is_literal(lhs) && **element == Type::Bytes)
        || (*lhs.ty() == Type::Bytes && is_literal(array) && **element == Type::String)
}

#[inline(never)]
pub(in crate::analyzer) fn no_matching_signature_for_case(
    operand: Option<&r::Expr>,
    whens: &[r::Expr],
    thens: &[r::Expr],
    otherwise: &r::Expr,
    span: Span,
) -> Error {
    let Some(operand) = operand else {
        return Error::no_matching_signature(
            Some(span),
            case_without_operand(whens, thens, otherwise),
        );
    };
    let arms = whens
        .iter()
        .zip(thens)
        .flat_map(|(when, then)| [when, then]);
    let types: Vec<String> = [operand]
        .into_iter()
        .chain(arms)
        .chain([otherwise])
        .map(argument_user_facing_name)
        .collect();
    Error::no_matching_signature(
        Some(span),
        format!(
            "No matching signature for operator CASE\n  Argument types: {}",
            types.join(", ")
        ),
    )
}

fn case_without_operand(whens: &[r::Expr], thens: &[r::Expr], otherwise: &r::Expr) -> String {
    let caseless_set = |args: &mut dyn Iterator<Item = &r::Expr>| {
        let mut names: Vec<String> = args.map(argument_user_facing_name).collect();
        stable_sort::sort_by_key(&mut names, |name| name.to_lower());
        names.dedup_by(|a, b| a.eq_ignore_case(b));
        names
    };
    let mut message = "No matching signature for operator CASE".to_string();
    let non_bool_whens = caseless_set(&mut whens.iter().filter(|when| *when.ty() != Type::Bool));
    if !non_bool_whens.is_empty() {
        message.push_str("; all WHEN argument types must be BOOL but found: ");
        message.push_str(&non_bool_whens.join(", "));
    }
    let results = caseless_set(
        &mut thens
            .iter()
            .chain([otherwise])
            .filter(|result| !is_untyped_argument(result) && !is_untyped_empty_array(result)),
    );
    if results.len() > 1 {
        message
            .push_str("; all THEN/ELSE arguments must be coercible to a common type but found: ");
        message.push_str(&results.join(", "));
    }
    message.push_str("; actual argument types (WHEN THEN) ELSE:");
    for (when, then) in whens.iter().zip(thens) {
        let _ = write!(
            message,
            " ({} {})",
            argument_user_facing_name(when),
            argument_user_facing_name(then)
        );
    }
    message.push(' ');
    message.push_str(&argument_user_facing_name(otherwise));
    message
}

pub(in crate::analyzer) fn check_bitwise_same_type(
    op: &str,
    lhs: &r::Expr,
    rhs: &r::Expr,
    span: Span,
) -> Result<()> {
    let (lt, rt) = (lhs.ty(), rhs.ty());
    let integer = |t: &Type| matches!(t, Type::Int32 | Type::Int64 | Type::Uint32 | Type::Uint64);
    if *lt == Type::Bytes && *rt == Type::Bytes {
        return Ok(());
    }
    if !integer(lt) || !integer(rt) || (lt != rt && !is_literal(lhs) && !is_literal(rhs)) {
        return Err(Error::type_mismatch(
            Some(span),
            format!(
                "Bitwise operator {op} requires two integer/BYTES arguments of the same type, \
                 but saw {} and {}",
                lt.debug_string(),
                rt.debug_string()
            ),
        ));
    }
    Ok(())
}

pub(in crate::analyzer) fn check_shift_first_argument(
    op: &str,
    lhs: &r::Expr,
    span: Span,
) -> Result<()> {
    let lt = lhs.ty();
    if matches!(
        lt,
        Type::Int32 | Type::Int64 | Type::Uint32 | Type::Uint64 | Type::Bytes
    ) {
        return Ok(());
    }
    Err(Error::type_mismatch(
        Some(span),
        format!(
            "The first argument to bitwise operator {op} must be an integer or BYTES but saw {}",
            lt.debug_string()
        ),
    ))
}

pub(in crate::analyzer) fn safe_error_mode_not_supported(name: &str, span: Span) -> Error {
    Error::feature_not_enabled(
        Some(span),
        format!(
            "Function {} does not support SAFE error mode",
            crate::lexer::keyword::to_identifier_literal(name)
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::DateTimestampPart;

    #[test]
    fn descriptor_backed_enum_literal_has_no_simple_literal_prefix() {
        let expr = r::Expr::Literal {
            value: r::Value::DatePart(DateTimestampPart::Year),
            ty: Type::DatePart,
            has_explicit_type: false,
            float_literal_id: r::FloatLiteralId::default(),
        };

        assert_eq!(argument_debug_string(&expr), Type::DatePart.debug_string());
    }
}

use crate::analyzer::types::{
    Arg, Untyped, ValueSource, is_literal, is_untyped_argument, is_untyped_empty_array,
    is_untyped_null_argument,
};
use crate::ascii::AsciiCase as _;
use crate::ascii::EqIgnoreCase as _;
use crate::error::{Error, Result, Span};
use crate::resolved as r;
use crate::stable_sort;
use crate::types::Type;

use super::signature::{
    CALL, CallInput, NoMatch, Render, Signature, SpecialArgument, extract_argument_text,
};
use crate::function::{BuiltinFunction, UserDefinedFunction};
use std::fmt::Write as _;

fn untyped_argument_name(e: &r::Expr) -> Option<&'static str> {
    if is_untyped_null_argument(e) {
        Some("NULL")
    } else if is_untyped_empty_array(e) {
        Some("[]")
    } else {
        None
    }
}

pub(crate) fn unable_to_coerce(found: &str, expected: &str) -> String {
    format!("Unable to coerce type {found} to expected type {expected}")
}

pub(crate) fn argument_user_facing_name(e: &r::Expr) -> String {
    named_or(e, Type::short_type_name)
}

fn argument_names(args: &[r::Expr]) -> Vec<String> {
    args.iter().map(argument_user_facing_name).collect()
}

fn named_or(e: &r::Expr, name_of: fn(&Type) -> String) -> String {
    match untyped_argument_name(e) {
        Some(name) => name.to_string(),
        None => name_of(e.ty()),
    }
}

pub(crate) fn argument_debug_string(e: &r::Expr) -> String {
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

pub(crate) fn set_member_name(e: &r::Expr) -> String {
    named_or(e, Type::internal_short_type_name)
}

/// `{INT64, STRING}`: the types of `args`, each once for every kind of source, ordered by type kind
/// and then with literals last.
pub(crate) fn argument_type_set<'a>(args: &mut dyn Iterator<Item = Arg<'a>>) -> String {
    let mut distinct: Vec<Arg<'a>> = Vec::new();
    for arg in args {
        let same = |seen: &Arg<'_>| match (seen, &arg) {
            (Arg::Untyped(seen), Arg::Untyped(arg)) => seen == arg,
            (Arg::Typed(seen), Arg::Typed(arg)) => {
                seen.source == arg.source && seen.ty.equals(arg.ty)
            }
            _ => false,
        };
        if !distinct.iter().any(same) {
            distinct.push(arg);
        }
    }
    stable_sort::sort_by_key(&mut distinct, |arg| {
        let ty = arg.type_of();
        let class = match arg {
            Arg::Untyped(_) => 2,
            Arg::Typed(operand) => match operand.source {
                ValueSource::Expression | ValueSource::Parameter => 0,
                ValueSource::Literal => 1,
                ValueSource::LiteralElement => 2,
            },
        };
        let text = match arg {
            Arg::Untyped(Untyped::EmptyArray) => "empty array".to_string(),
            _ if ty.is_simple_type() => String::new(),
            Arg::Typed(operand) if operand.source == ValueSource::LiteralElement => {
                format!("null {}", ty.debug_string())
            }
            _ => ty.debug_string(),
        };
        (ty.kind(), class, text)
    });
    let names: Vec<String> = distinct
        .iter()
        .map(|arg| match arg {
            Arg::Untyped(Untyped::Null) => "NULL".to_string(),
            Arg::Untyped(Untyped::EmptyArray) => "[]".to_string(),
            _ => arg.type_of().internal_short_type_name(),
        })
        .collect();
    format!("{{{}}}", names.join(", "))
}

fn argument_types_text(args: &[r::Expr], input: &CallInput<'_>) -> String {
    let mut text = String::new();
    for (index, arg) in args.iter().enumerate() {
        if index > 0 {
            text.push_str(", ");
        }
        if let Some(name) = input.name(index) {
            text.push_str(name.name);
            text.push_str(" => ");
        }
        text.push_str(&argument_user_facing_name(arg));
        if index == 0 && input.chained {
            text.push_str(" (from chained function call input)");
        }
    }
    text
}

fn append_signatures(
    message: &mut String,
    b: BuiltinFunction,
    reasons: &[String],
    text: impl Fn(&Signature) -> String,
) {
    for (signature, reason) in b.signatures().iter().zip(reasons) {
        push_signature_listing(message, &text(signature), reason);
    }
}

/// Appends one candidate signature to a `No matching signature` message, with the reason the
/// call did not match it indented below.
fn push_signature_listing(message: &mut String, signature: &str, reason: &str) {
    message.push_str("\n  Signature: ");
    message.push_str(signature);
    for line in reason.split('\n') {
        message.push_str("\n    ");
        message.push_str(line);
    }
}

pub(super) fn no_matching_signature(
    b: BuiltinFunction,
    source_name: &str,
    args: &[r::Expr],
    reasons: &[String],
    span: Span,
    input: &CallInput<'_>,
) -> Error {
    let sql = b.sql();
    let sql_name = sql.sql_name(source_name);
    let qualifier = sql.qualifier(b.kind());
    let types = argument_types_text(args, input);
    let mut message = match sql.no_match {
        NoMatch::DifferentialPrivacy => {
            let unnamed = CallInput {
                names: Vec::new(),
                ..*input
            };
            let types = argument_types_text(args, &unnamed);
            let name = format!("{sql_name} in DIFFERENTIAL_PRIVACY context");
            let mut message = no_matching_call(qualifier, &name, ON_THE_LINE, &types);
            append_signatures(&mut message, b, reasons, |signature| {
                signature.differential_privacy_text(&sql_name)
            });
            return invalid!(span, "{message}");
        }
        NoMatch::NewLine => {
            let (separator, types) = match sql.render {
                _ if let Some((at, SpecialArgument::Interval)) = b.special_argument() => {
                    (ON_THE_LINE, interval_types_text(argument_names(args), at))
                }
                Render::Extract(explicit) if !args.is_empty() => (
                    ON_THE_LINE,
                    extract_argument_text(explicit, &argument_names(args), false),
                ),
                _ => (ON_THE_NEXT_LINE, types),
            };
            no_matching_call(qualifier, &sql_name, separator, &types)
        }
        NoMatch::Inline => {
            let mut message = no_matching_call(qualifier, &sql_name, ON_THE_LINE, &types);
            if args.len() > 1 && string_literal_vs_bytes(&args[0], &args[1]) {
                message.push_str(STRING_LITERAL_TO_BYTES_HINT);
            }
            message
        }
        NoMatch::FirstAgainstTheRest(headline) => {
            let message = first_against_rest(qualifier, headline.unwrap_or(&sql_name), args);
            return invalid!(span, "{message}");
        }
        NoMatch::Subscript => {
            return invalid!(span, "{}", unsupported_subscript(args));
        }
        NoMatch::InlineOverAnArray(headline) => {
            let name = headline.unwrap_or(&sql_name);
            let mut message = no_matching_call(qualifier, name, ON_THE_LINE, &types);
            if let [lhs, rhs] = args
                && string_literal_vs_bytes_elements(lhs, rhs)
            {
                message.push_str(STRING_LITERAL_TO_BYTES_HINT);
            }
            return invalid!(span, "{message}");
        }
    };
    let signature_name = sql.signature_sql_name(source_name);
    append_signatures(&mut message, b, reasons, |signature| {
        signature.user_facing_text(
            sql,
            &signature_name,
            input.names.iter().any(Option::is_some),
        )
    });
    invalid!(span, "{message}")
}

/// The error for a call of a user-defined function whose arguments do not match its signature,
/// which `arguments` lists the names and types of.
pub(crate) fn no_matching_user_defined_signature(
    function: &dyn UserDefinedFunction,
    name: &str,
    args: &[r::Expr],
    input: &CallInput<'_>,
    reason: &str,
    span: Span,
) -> Error {
    let qualifier = CALL.qualifier(function.kind());
    let types = argument_types_text(args, input);
    let mut message = no_matching_call(qualifier, name, ON_THE_NEXT_LINE, &types);
    let by_name = input.names.iter().any(Option::is_some);
    let arguments = function.signature().arguments.iter().map(|argument| {
        let ty = (argument.ty.as_ref()).map_or_else(|| "ANY".to_owned(), Type::short_type_name);
        if by_name && !argument.name.is_empty() {
            format!("[{}=>]{ty}", argument.name)
        } else {
            ty
        }
    });
    let arguments: Vec<String> = arguments.collect();
    let signature = format!("{name}({})", arguments.join(", "));
    push_signature_listing(&mut message, &signature, reason);
    invalid!(span, "{message}")
}

const ON_THE_LINE: &str = " for argument types: ";
const ON_THE_NEXT_LINE: &str = "\n  Argument types: ";

/// `types` is empty for a call without arguments.
fn no_matching_call(qualifier: &str, name: &str, separator: &str, types: &str) -> String {
    let (separator, types) = match types {
        "" => (" with no arguments", ""),
        _ => (separator, types),
    };
    format!("No matching signature for {qualifier} {name}{separator}{types}")
}

fn interval_types_text(mut names: Vec<String>, interval_at: usize) -> String {
    if names.len() >= interval_at + 2 {
        let part = names.remove(interval_at + 1);
        names[interval_at] = format!("INTERVAL {} {part}", names[interval_at]);
    }
    names.join(", ")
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
        return no_matching_call(qualifier, name, "", "");
    };
    let mut message = format!(
        "No matching signature for {qualifier} {name} for argument types {} and {}",
        argument_debug_string(lhs),
        argument_type_set(&mut rest.iter().map(Arg::of)),
    );
    if rest.iter().any(|rhs| string_literal_vs_bytes(lhs, rhs)) {
        message.push_str(STRING_LITERAL_TO_BYTES_HINT);
    }
    message
}

const STRING_LITERAL_TO_BYTES_HINT: &str = ". STRING and BYTES are different types that are not directly comparable. To write a BYTES \
     literal, use a b-prefixed literal such as b'bytes value'";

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

/// The error for a `CASE` whose `args`, its operand, if it has one, each `WHEN` and `THEN` in turn
/// and its `ELSE`, have no common types.
pub(crate) fn no_matching_signature_for_case(
    has_operand: bool,
    args: &[r::Expr],
    span: Span,
) -> Error {
    let message = if has_operand {
        format!(
            "No matching signature for operator CASE\n  Argument types: {}",
            argument_names(args).join(", ")
        )
    } else {
        case_without_operand(args)
    };
    invalid!(span, "{message}")
}

fn case_without_operand(args: &[r::Expr]) -> String {
    let (otherwise, arms) = args.split_last().expect("a CASE has an ELSE argument");
    let caseless_set = |args: &mut dyn Iterator<Item = &r::Expr>| {
        let mut names: Vec<String> = args.map(argument_user_facing_name).collect();
        stable_sort::sort_by_key(&mut names, |name| name.to_lower());
        names.dedup_by(|a, b| a.eq_ignore_case(b));
        names
    };
    let mut message = "No matching signature for operator CASE".to_string();
    let whens = arms.iter().step_by(2);
    let non_bool_whens = caseless_set(&mut whens.filter(|when| *when.ty() != Type::Bool));
    if !non_bool_whens.is_empty() {
        message.push_str("; all WHEN argument types must be BOOL but found: ");
        message.push_str(&non_bool_whens.join(", "));
    }
    let results = caseless_set(
        &mut arms
            .iter()
            .skip(1)
            .step_by(2)
            .chain([otherwise])
            .filter(|result| !is_untyped_argument(result) && !is_untyped_empty_array(result)),
    );
    if results.len() > 1 {
        message
            .push_str("; all THEN/ELSE arguments must be coercible to a common type but found: ");
        message.push_str(&results.join(", "));
    }
    message.push_str("; actual argument types (WHEN THEN) ELSE:");
    for [when, then] in arms.as_chunks().0 {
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

pub(crate) fn check_bitwise_same_type(
    op: &str,
    lhs: &r::Expr,
    rhs: &r::Expr,
    span: Span,
) -> Result<()> {
    let (lt, rt) = (lhs.ty(), rhs.ty());
    if lt != rt || !matches!(lt, Type::Int64 | Type::Bytes) {
        return Err(Error::type_mismatch(
            span,
            format!(
                "Bitwise operator {op} requires two integer/BYTES arguments of the same type, but \
                 saw {} and {}",
                lt.debug_string(),
                rt.debug_string()
            ),
        ));
    }
    Ok(())
}

pub(crate) fn check_shift_first_argument(op: &str, lhs: &r::Expr, span: Span) -> Result<()> {
    let lt = lhs.ty();
    if matches!(lt, Type::Int64 | Type::Bytes) {
        return Ok(());
    }
    Err(Error::type_mismatch(
        span,
        format!(
            "The first argument to bitwise operator {op} must be an integer or BYTES but saw {}",
            lt.debug_string()
        ),
    ))
}

pub(crate) fn safe_error_mode_not_supported(name: &str, span: Span) -> Error {
    invalid!(
        span,
        "Function {} does not support SAFE error mode",
        crate::lexer::keyword::to_identifier_literal(name)
    )
}

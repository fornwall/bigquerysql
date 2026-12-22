use super::*;
use crate::analyzer::is_internal_alias;
use crate::catalog::TableValuedFunctionArgumentKind as Kind;

fn relation_argument_types(columns: &[NamedColumn]) -> String {
    let columns: Vec<String> = columns
        .iter()
        .map(|named| {
            if is_internal_alias(&named.name) {
                named.column.ty.to_string()
            } else {
                format!("{} {}", named.name, named.column.ty)
            }
        })
        .collect();
    format!("TABLE<{}>", columns.join(", "))
}

pub(super) fn arity_mismatch(
    declared: &[TableValuedFunctionArgument],
    found: usize,
    input_slot: Option<usize>,
) -> Option<String> {
    let wanted = declared.iter().filter(|argument| !argument.optional);
    let wanted = wanted.count();
    let maximum = declared.len();
    if (wanted..=maximum).contains(&found) {
        return None;
    }
    let counted = if input_slot == Some(0) {
        " (including pipe input table)"
    } else {
        ""
    };
    let bound = if wanted > found {
        format!(
            "Signature requires at least {wanted} argument{}",
            plural(wanted)
        )
    } else {
        format!(
            "Signature accepts at most {maximum} argument{}",
            plural(maximum)
        )
    };
    Some(format!(
        "{bound}, found {found} argument{}{counted}",
        plural(found)
    ))
}

/// Checks each argument against the declared one. Returns how the columns of a table supply those
/// that the function requires.
pub(super) fn check_arguments(
    call: &Call<'_>,
    arguments: &[PassedArgument],
) -> Result<Vec<Option<Vec<RelationColumnMatch>>>> {
    let mut matches = Vec::with_capacity(arguments.len());
    for (index, (argument, expected)) in arguments.iter().zip(call.declared).enumerate() {
        let reason = match (&argument.value, &expected.kind) {
            (PassedValue::Omitted, _)
            | (PassedValue::Expr(_), Kind::AnyScalar)
            | (PassedValue::Relation(..), Kind::AnyRelation) => {
                matches.push(None);
                continue;
            }
            (PassedValue::Expr(expr), Kind::Scalar(ty)) => {
                if types::implicitly_coerces_to(expr, ty) {
                    matches.push(None);
                    continue;
                }
                unable_to_coerce(&argument_user_facing_name(expr), &ty.short_type_name())
            }
            (PassedValue::Relation(_, names), Kind::RelationWithSchema(columns)) => {
                let columns = match_relation_schema(call, names, argument.span, columns, index)?;
                matches.push(Some(columns));
                continue;
            }
            (value, kind) => {
                format!("expected {}, found {}", kind_name(kind), value_name(value))
            }
        };
        let named = r::BuiltinTableValuedFunction::lookup(call.sql_name).is_none()
            && tvf_argument_slots(call.declared, call.names)
                .iter()
                .zip(call.names)
                .any(|(slot, name)| *slot == index && name.is_some());
        let name = named.then_some(expected.name.as_deref()).flatten();
        let reason = at_argument(name, index, &reason);
        return Err(tvf_signature_error(call, &reason, arguments));
    }
    Ok(matches)
}

fn kind_name(kind: &Kind) -> String {
    match kind {
        Kind::Scalar(ty) => ty.short_type_name(),
        Kind::AnyScalar => "ANY".to_owned(),
        Kind::AnyRelation | Kind::RelationWithSchema(_) => "TABLE".to_owned(),
    }
}

fn value_name(value: &PassedValue) -> String {
    match value {
        PassedValue::Omitted => "NULL".to_owned(),
        PassedValue::Expr(expr) => argument_user_facing_name(expr),
        PassedValue::Relation(_, names) => relation_argument_types(names),
        PassedValue::Unfit(name) => (*name).to_owned(),
    }
}

pub(crate) fn signature_text(
    sql_name: &str,
    declared: &[TableValuedFunctionArgument],
    with_argument_names: bool,
) -> String {
    let arguments: Vec<String> = declared
        .iter()
        .map(|argument| {
            let slot = match &argument.kind {
                Kind::RelationWithSchema(columns) => relation_schema_text(columns),
                Kind::AnyScalar if r::BuiltinTableValuedFunction::lookup(sql_name).is_some() => {
                    "T1".to_owned()
                }
                other => kind_name(other),
            };
            let text = match (with_argument_names, argument.name.as_deref()) {
                (true, Some(name)) => format!("{name} => {slot}"),
                _ => slot,
            };
            if argument.optional {
                format!("[{text}]")
            } else {
                text
            }
        })
        .collect();
    format!("{sql_name}({})", arguments.join(", "))
}

/// Renders a relation schema as it appears in signatures and error messages, for
/// example `TABLE<a INT64, b STRING>`.
pub fn relation_schema_text(columns: &[Column]) -> String {
    let listed: Vec<String> = columns
        .iter()
        .map(|column| format!("{} {}", column.name, column.ty))
        .collect();
    format!("TABLE<{}>", listed.join(", "))
}

/// A call being matched to the arguments that its function declares.
pub(super) struct Call<'a> {
    pub(super) tvf: &'a ast::Tvf,
    pub(super) declared: &'a [TableValuedFunctionArgument],
    pub(super) sql_name: &'a str,
    /// The name that each argument is given by, none for the input table of a pipe `CALL`.
    pub(super) names: &'a [Option<ArgumentName<'a>>],
    /// The slot that the input table of a pipe `CALL` fills.
    pub(super) input_slot: Option<usize>,
}

pub(super) fn tvf_signature_error(
    call: &Call<'_>,
    reason: &str,
    arguments: &[PassedArgument],
) -> Error {
    let types: Vec<String> = arguments
        .iter()
        .enumerate()
        .map(|(index, argument)| {
            let from_input = Some(index) == call.input_slot;
            let origin = if from_input { " (from pipe input)" } else { "" };
            value_name(&argument.value) + origin
        })
        .collect();
    let types = if types.is_empty() {
        " with no arguments".to_owned()
    } else {
        format!("\n  Argument types: {}", types.join(", "))
    };
    invalid!(
        call.tvf.span,
        "No matching signature for {}{types}\n  Signature: {}\n    {reason}",
        call.tvf.name.name_strs().join("."),
        signature_text(call.sql_name, call.declared, true)
    )
}

use super::*;
use crate::analyzer::functions::{accepts_at_most, requires_at_least};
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
    let wanted = declared
        .iter()
        .filter(|argument| !argument.optional)
        .count();
    let maximum = declared.len();
    let counted = if input_slot == Some(0) {
        " (including pipe input table)"
    } else {
        ""
    };
    if wanted > found {
        Some(requires_at_least(wanted, found, counted))
    } else if found > maximum {
        Some(accepts_at_most(maximum, found, counted))
    } else {
        None
    }
}

/// Checks each argument against the declared one. Returns how the columns of a table supply those
/// that the function requires.
pub(super) fn check_arguments(
    call: &Call<'_>,
    arguments: &[PassedArgument],
) -> Result<Vec<Option<Vec<RelationColumnMatch>>>> {
    let mut matches = Vec::with_capacity(arguments.len());
    for (index, (argument, expected)) in arguments.iter().zip(call.declared).enumerate() {
        let columns = match (&argument.value, &expected.kind) {
            (PassedValue::Omitted, _)
            | (PassedValue::Expr(_), Kind::AnyScalar)
            | (PassedValue::Model(_), Kind::Model)
            | (PassedValue::Relation(..), Kind::AnyRelation) => Ok(None),
            (PassedValue::Expr(expr), Kind::AnyStruct) => {
                let found = argument_user_facing_name(expr);
                match expr.ty() {
                    Type::Struct(_) => Ok(None),
                    _ if found == "NULL" => {
                        let reason = "Unable to determine type for untyped null for argument kind \
                                      <struct>";
                        return Err(tvf_signature_error(call, reason, arguments));
                    }
                    _ => Err(format!("expected STRUCT but found {found}")),
                }
            }
            (PassedValue::Expr(expr), Kind::Scalar(ty)) => {
                if types::implicitly_coerces_to(expr, ty) {
                    Ok(None)
                } else {
                    let found = argument_user_facing_name(expr);
                    Err(unable_to_coerce(&found, &ty.short_type_name()))
                }
            }
            (PassedValue::Relation(_, names), Kind::RelationWithSchema(columns)) => Ok(Some(
                match_relation_schema(call, names, argument.span, columns, index)?,
            )),
            (value, kind) => Err(format!(
                "expected {}, found {}",
                kind_name(kind),
                value_name(value)
            )),
        };
        matches.push(columns.map_err(|reason| {
            let mut names = call.slots.iter().zip(call.names);
            let named = names.any(|(slot, name)| *slot == index && name.is_some());
            let name = expected.name.as_deref().filter(|_| named);
            tvf_signature_error(call, &at_argument(name, index, &reason), arguments)
        })?);
    }
    Ok(matches)
}

fn kind_name(kind: &Kind) -> String {
    match kind {
        Kind::Scalar(ty) => ty.short_type_name(),
        Kind::AnyScalar => "ANY".to_owned(),
        Kind::AnyStruct => "STRUCT".to_owned(),
        Kind::Model => "MODEL".to_owned(),
        Kind::AnyRelation | Kind::RelationWithSchema(_) => "TABLE".to_owned(),
    }
}

fn value_name(value: &PassedValue) -> String {
    match value {
        PassedValue::Omitted => "NULL".to_owned(),
        PassedValue::Expr(expr) => argument_user_facing_name(expr),
        PassedValue::Model(_) => "MODEL".to_owned(),
        PassedValue::Relation(_, names) => relation_argument_types(names),
        PassedValue::Unfit(name) => (*name).to_owned(),
    }
}

pub(crate) fn signature_text(
    sql_name: &str,
    declared: &[TableValuedFunctionArgument],
    with_argument_names: bool,
) -> String {
    if let Some(signature) = table_function::signature(sql_name) {
        return signature.to_owned();
    }
    let arguments: Vec<String> = declared
        .iter()
        .map(|argument| {
            let slot = match &argument.kind {
                Kind::RelationWithSchema(columns) => relation_schema_text(columns),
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
    /// The parameter index of each argument in source order, including a pipe input.
    pub(super) slots: &'a [usize],
    /// The slot that the input table of a pipe `CALL` fills.
    pub(super) input_slot: Option<usize>,
}

pub(super) fn tvf_signature_error(
    call: &Call<'_>,
    reason: &str,
    arguments: &[PassedArgument],
) -> Error {
    let is_omitted = |argument: &PassedArgument| matches!(argument.value, PassedValue::Omitted);
    let lists_omitted = call.names.iter().any(Option::is_some)
        || matches!(call.sql_name, "GAP_FILL" | "RANGE_SESSIONIZE");
    let last = arguments
        .iter()
        .rposition(|argument| lists_omitted || !is_omitted(argument));
    let types: Vec<String> = arguments[..last.map_or(0, |last| last + 1)]
        .iter()
        .enumerate()
        .map(|(index, argument)| {
            let from_input = Some(index) == call.input_slot;
            let origin = if from_input { " (from pipe input)" } else { "" };
            let ty = match &argument.value {
                PassedValue::Omitted => call.declared[index].kind.scalar_type(),
                _ => None,
            };
            ty.map_or_else(|| value_name(&argument.value), Type::short_type_name) + origin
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
        call.tvf.name.to_sql(),
        signature_text(call.sql_name, call.declared, true)
    )
}

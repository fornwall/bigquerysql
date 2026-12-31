use super::*;
use crate::analyzer::functions::{accepts_at_most, requires_at_least};
use crate::catalog::TableValuedFunctionArgumentKind as Kind;

pub(super) fn arity_mismatch(
    declared: &[TableValuedFunctionArgument],
    found: usize,
    input_slot: Option<usize>,
) -> Option<String> {
    let required = declared.iter().filter(|a| !a.optional).count();
    let counted = match input_slot {
        Some(0) => " (including pipe input table)",
        _ => "",
    };
    match declared.len() {
        _ if found < required => Some(requires_at_least(required, found, counted)),
        maximum if found > maximum => Some(accepts_at_most(maximum, found, counted)),
        _ => None,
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
            (PassedValue::Expr(expr), Kind::AnyStruct) => match expr.ty() {
                Type::Struct(_) => Ok(None),
                _ if types::is_untyped_null_argument(expr) => {
                    let reason =
                        "Unable to determine type for untyped null for argument kind <struct>";
                    return Err(tvf_signature_error(call, reason, arguments));
                }
                _ => {
                    let found = argument_user_facing_name(expr);
                    Err(format!("expected STRUCT but found {found}"))
                }
            },
            (PassedValue::Expr(expr), Kind::Scalar(ty)) => {
                if types::implicitly_coerces_to(expr, ty) {
                    Ok(None)
                } else {
                    let found = argument_user_facing_name(expr);
                    Err(unable_to_coerce(&found, &ty.short_type_name()))
                }
            }
            (PassedValue::Relation(_, names), Kind::RelationWithSchema(columns)) => {
                let columns = match_relation_schema(call, names, argument.span, columns, index)?;
                Ok(Some(columns))
            }
            (value, kind) => {
                let (expected, found) = (kind_name(kind), value_name(value));
                Err(format!("expected {expected}, found {found}"))
            }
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
        PassedValue::Relation(_, names) => table_type(names.iter().map(|named| {
            let ty = &named.column.ty;
            match &*named.name {
                name if is_internal_alias(name) => ty.to_string(),
                name => format!("{name} {ty}"),
            }
        })),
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
    let arguments = declared.iter().map(|argument| {
        let mut text = match &argument.kind {
            Kind::RelationWithSchema(columns) => relation_schema_text(columns),
            other => kind_name(other),
        };
        if let Some(name) = argument.name.as_ref().filter(|_| with_argument_names) {
            text = format!("{name} => {text}");
        }
        if argument.optional {
            format!("[{text}]")
        } else {
            text
        }
    });
    format!("{sql_name}({})", Vec::from_iter(arguments).join(", "))
}

/// Renders a relation schema as it appears in signatures and error messages, for
/// example `TABLE<a INT64, b STRING>`.
pub fn relation_schema_text(columns: &[Column]) -> String {
    let columns = columns.iter();
    table_type(columns.map(|column| format!("{} {}", column.name, column.ty)))
}

fn table_type(columns: impl Iterator<Item = String>) -> String {
    format!("TABLE<{}>", Vec::from_iter(columns).join(", "))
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
    let mut listed = arguments.iter();
    let last = listed.rposition(|argument| lists_omitted || !is_omitted(argument));
    let listed = arguments[..last.map_or(0, |last| last + 1)].iter();
    let types = listed.enumerate().map(|(index, argument)| {
        let from_input = Some(index) == call.input_slot;
        let origin = if from_input { " (from pipe input)" } else { "" };
        let declared = call.declared.get(index).filter(|_| is_omitted(argument));
        let ty = declared.and_then(|declared| declared.kind.scalar_type());
        ty.map_or_else(|| value_name(&argument.value), Type::short_type_name) + origin
    });
    let types = match Vec::from_iter(types).join(", ") {
        none if none.is_empty() => " with no arguments".to_owned(),
        types => format!("\n  Argument types: {types}"),
    };
    let name = call.tvf.name.to_sql();
    let signature = signature_text(call.sql_name, call.declared, true);
    invalid!(
        call.tvf.span,
        "No matching signature for {name}{types}\n  Signature: {signature}\n    {reason}"
    )
}

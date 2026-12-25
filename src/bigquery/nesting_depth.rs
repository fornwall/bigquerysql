//! How deep the types may nest that BigQuery stores, returns or keeps in a variable.

use std::borrow::Cow;

use crate::resolved::ProcedureSignature;
use crate::types::{StructField, Type};

const DEEPEST: usize = 15;

/// The error for a column of type `ty` with a `STRUCT` in the last level that a schema has room
/// for, where the column itself is at the first. `field_name` names a field in its path.
pub(crate) fn schema_error<'c>(
    column: impl FnOnce() -> Cow<'c, str>,
    ty: &Type,
    field_name: fn(&[StructField], usize) -> String,
) -> Option<String> {
    let path = path_to_struct(ty, 1, |level, _| level == DEEPEST, field_name)?;
    Some(format!(
        "Schema nested too deeply for field {}{path}, maximum allowed depth is {DEEPEST}.",
        column()
    ))
}

/// The path from a column of type `ty` at `level` to the first `STRUCT` that is `wanted` by its
/// level and fields.
pub(crate) fn path_to_struct(
    ty: &Type,
    level: usize,
    wanted: impl Fn(usize, &[StructField]) -> bool + Copy,
    field_name: fn(&[StructField], usize) -> String,
) -> Option<String> {
    match ty {
        Type::Array(element) => path_to_struct(element, level, wanted, field_name),
        Type::Struct(fields) if wanted(level, fields) => Some(String::new()),
        Type::Struct(fields) => fields.iter().enumerate().find_map(|(at, field)| {
            let path = path_to_struct(&field.ty, level + 1, wanted, field_name)?;
            Some(format!(".{}{path}", field_name(fields, at)))
        }),
        _ => None,
    }
}

/// The error for a variable whose type `ty` nests too deeply. Analysis reports it for a type that a
/// `DECLARE` names; this is for one that a value determines, or the parameter of a procedure.
pub fn variable_type_error(ty: &Type) -> Option<String> {
    path_to_struct(ty, 1, |level, _| level > DEEPEST, |_, _| String::new()).map(|_| {
        format!("Unsupported variable type: STRUCT exceeds maximum nesting depth of {DEEPEST}")
    })
}

/// The error for a stored procedure with a parameter whose type nests too deeply. BigQuery reports
/// it after the errors in the procedure's body, which it checks in strict mode, and after that for
/// a missing dataset, so analysis leaves it to whoever makes those checks.
pub fn procedure_type_error(signature: &ProcedureSignature) -> Option<String> {
    let parameters = signature.arguments.iter();
    routine_error(
        "argument",
        parameters.filter_map(|parameter| parameter.ty.as_ref()),
    )
}

/// The error for a stored routine whose `part` has one of `types`. Unlike in a schema, an `ARRAY`
/// and a `RANGE` count.
pub(crate) fn routine_error<'c>(
    part: &str,
    types: impl IntoIterator<Item = &'c Type>,
) -> Option<String> {
    fn exceeds(ty: &Type, levels: usize) -> bool {
        match ty {
            _ if levels == 0 => true,
            Type::Array(element) | Type::Range(element) => exceeds(element, levels - 1),
            Type::Struct(fields) => fields.iter().any(|field| exceeds(&field.ty, levels - 1)),
            _ => false,
        }
    }
    let mut types = types.into_iter();
    types
        .any(|ty| exceeds(ty, DEEPEST))
        .then(|| format!("Routine {part} type nested too deeply; max allowed depth: {DEEPEST}"))
}

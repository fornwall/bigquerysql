use super::Arguments;
use crate::catalog::{
    Column, TableValuedFunctionArgument as Argument, TableValuedFunctionArgumentKind as Kind,
};
use crate::error::Result;
use crate::resolved as r;
use crate::types::Type;

pub(super) fn declared() -> Vec<Argument> {
    vec![
        Argument::new(Kind::AnyRelation),
        Argument::positional(Type::Array(Type::String.into())),
    ]
}

pub(super) fn resolve(call: Arguments<'_>) -> Result<Vec<Column>> {
    let types = match call.literal(1) {
        Some(r::Value::Array(types)) if !types.is_empty() => types,
        _ => reject!(
            "Second argument of EXTERNAL_OBJECT_TRANSFORM should be a non-empty string array \
             literal."
        ),
    };
    for (index, ty) in types.iter().enumerate() {
        match ty {
            r::Value::String(ty) if ty != "SIGNED_URL" => reject!(
                "Second argument of EXTERNAL_OBJECT_TRANSFORM contains an unsupported transform \
                 type: {ty}. Supported types are: SIGNED_URL."
            ),
            r::Value::String(_) if index > 0 => reject!(
                "Second argument of EXTERNAL_OBJECT_TRANSFORM contains duplicate transform types: \
                 SIGNED_URL."
            ),
            r::Value::String(_) => {}
            _ => reject!("Second argument of EXTERNAL_OBJECT_TRANSFORM may not contain NULL."),
        }
    }
    let mut columns = call.input().schema.clone();
    columns.push(Column::new("signed_url", Type::String));
    Ok(columns)
}

pub(super) fn check(call: Arguments<'_>) -> Result<()> {
    match &*call.input().scan {
        r::Scan::Table(table) if table.table.is_external_object_table => Ok(()),
        r::Scan::Table(_) => reject!(
            "EXTERNAL_OBJECT_TRANSFORM only supports external object tables as the first argument."
        ),
        _ => reject!(
            "EXTERNAL_OBJECT_TRANSFORM requires an external object table reference as the first \
             argument. For example: EXTERNAL_OBJECT_TABLE_TRANSFORM(TABLE \
             my_dataset.my_object_table, [\"SIGNED_URL\"])."
        ),
    }
}

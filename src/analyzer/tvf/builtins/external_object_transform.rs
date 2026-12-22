use super::Arguments;
use crate::catalog::{
    Column, TableValuedFunctionArgument as Argument, TableValuedFunctionResult,
    TableValuedFunctionSignature,
};
use crate::error::{Error, Result};
use crate::resolved as r;
use crate::types::Type;

pub(super) fn signature() -> TableValuedFunctionSignature {
    TableValuedFunctionSignature {
        arguments: vec![
            Argument::any_relation(),
            Argument::positional(Type::Array(Type::String.into())),
        ],
        result: TableValuedFunctionResult::AnyRelation,
    }
}

pub(super) fn resolve(call: Arguments<'_>) -> std::result::Result<Vec<Column>, String> {
    check_transform_types(call.literal(1))
        .map_err(|reason| format!("Second argument of EXTERNAL_OBJECT_TRANSFORM {reason}"))?;
    let (_, columns) = call.input();
    let mut columns = columns.to_vec();
    columns.push(Column::new("signed_url", Type::String));
    Ok(columns)
}

pub(super) fn check(call: Arguments<'_>) -> Result<()> {
    let (relation, _) = call.input();
    let reason = match &*relation.scan {
        r::Scan::Table(table) => match table.table.is_external_object_table() {
            Some(true) => return Ok(()),
            Some(false) => {
                "EXTERNAL_OBJECT_TRANSFORM only supports external object tables as the first \
                 argument."
            }
            None => {
                return Err(Error::unsupported(
                    "EXTERNAL_OBJECT_TRANSFORM requires catalog metadata identifying external \
                     object tables",
                ));
            }
        },
        _ => {
            "EXTERNAL_OBJECT_TRANSFORM requires an external object table reference as the first \
             argument. For example: EXTERNAL_OBJECT_TABLE_TRANSFORM(TABLE \
             my_dataset.my_object_table, [\"SIGNED_URL\"])."
        }
    };
    Err(Error::bigquery_restriction(None, reason))
}

fn check_transform_types(types: Option<&r::Value>) -> std::result::Result<(), String> {
    let types = match types {
        Some(r::Value::Array(types)) if !types.is_empty() => types,
        _ => return Err("should be a non-empty string array literal.".into()),
    };
    for (index, ty) in types.iter().enumerate() {
        match ty {
            r::Value::String(ty) if ty != "SIGNED_URL" => {
                return Err(format!(
                    "contains an unsupported transform type: {ty}. Supported types are: \
                     SIGNED_URL."
                ));
            }
            r::Value::String(_) if index > 0 => {
                return Err("contains duplicate transform types: SIGNED_URL.".into());
            }
            r::Value::String(_) => {}
            _ => return Err("may not contain NULL.".into()),
        }
    }
    Ok(())
}

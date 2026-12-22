use super::Arguments;
use crate::analyzer::types;
use crate::ascii::EqIgnoreCase as _;
use crate::catalog::{
    Column, TableValuedFunctionArgument as Argument, TableValuedFunctionArgumentKind as Kind,
    TableValuedFunctionResult, TableValuedFunctionSignature,
};
use crate::resolved as r;
use crate::types::{EnumType, Type};

pub(super) fn signature() -> TableValuedFunctionSignature {
    static MODE: EnumType =
        EnumType::new("RANGE_SESSIONIZE_MODE", &[("OVERLAPS", 1), ("MEETS", 2)]);
    TableValuedFunctionSignature {
        arguments: vec![
            Argument::new(Kind::AnyRelation),
            Argument::positional(Type::String),
            Argument::positional(Type::Array(Type::String.into())),
            Argument::positional(Type::Enum(&MODE)).optional(Some(r::Value::Enum(2))),
        ],
        result: TableValuedFunctionResult::AnyRelation,
    }
}

pub(super) fn resolve(call: Arguments<'_>) -> Result<Vec<Column>, String> {
    for index in 1..call.arguments.len() {
        match call.literal(index) {
            None => return Err(format!("Argument {} must be a literal", index + 1)),
            Some(r::Value::Null) => {
                return Err(format!("Argument {} must be non-NULL", index + 1));
            }
            Some(_) => {}
        }
    }
    let (_, input) = call.input();
    let (Some(range_name), Some(r::Value::Array(partitions))) = (call.string(1), call.literal(2))
    else {
        unreachable!("the signature requires a string and an array")
    };
    let mut partition_indices = Vec::with_capacity(partitions.len());
    for partition in partitions {
        let r::Value::String(name) = partition else {
            return Err("Partitioning columns array cannot have NULL values".into());
        };
        let index = column_index(input, name)?;
        let ty = input[index].ty();
        if let Some(description) = types::unpartitionable_description(ty).or_else(|| {
            matches!(ty, Type::Array(_) | Type::Struct(_)).then(|| ty.external_name().into())
        }) {
            return Err(format!(
                "Column {name} ({description}) is not allowed for partitioning"
            ));
        }
        partition_indices.push(index);
    }
    let index = column_index(input, range_name)?;
    let range_type = input[index].ty();
    if !matches!(range_type, Type::Range(_)) {
        return Err(format!("Column {range_name} is not of RANGE type"));
    }
    if partition_indices.contains(&index) {
        return Err(format!(
            "Column {range_name} cannot be used as both a range column and a partitioning column"
        ));
    }
    let mut output: Vec<Column> = input
        .iter()
        .filter(|column| column.name() != "session_range")
        .cloned()
        .collect();
    output.push(Column::new("session_range", range_type.clone()));
    Ok(output)
}

pub(super) fn column_index(columns: &[Column], name: &str) -> Result<usize, String> {
    let mut matches = columns
        .iter()
        .enumerate()
        .filter(|(_, column)| column.name().eq_ignore_case(name));
    match (matches.next(), matches.next()) {
        (Some((index, _)), None) => Ok(index),
        (None, _) => Err(format!("Unrecognized column {name}")),
        (Some(_), Some(_)) => Err(format!("Column name {name} is ambiguous")),
    }
}

use super::Arguments;
use crate::analyzer::types;
use crate::ascii::AsciiCase as _;
use crate::catalog::{
    Column, TableValuedFunctionArgument as Argument, TableValuedFunctionArgumentKind as Kind,
};
use crate::error::Result;
use crate::resolved::{self as r, BuiltinTableValuedFunctionCall as Call};
use crate::types::{EnumType, Type};

const OVERLAPS: i32 = 1;

pub(super) fn declared() -> Vec<Argument> {
    static MODE: EnumType = EnumType {
        name: "RANGE_SESSIONIZE_MODE",
        values: &[("OVERLAPS", OVERLAPS), ("MEETS", 2)],
    };
    vec![
        Argument::new(Kind::AnyRelation),
        Argument::positional(Type::String),
        Argument::positional(Type::Array(Type::String.into())),
        Argument::positional(Type::Enum(&MODE)).optional(Some(r::Value::Enum(2))),
    ]
}

pub(super) fn resolve(call: Arguments<'_>) -> Result<(Call, Vec<Column>)> {
    for index in 1..call.0.len() {
        match call.literal(index) {
            None => reject!("Argument {} must be a literal", index + 1),
            Some(r::Value::Null) => {
                reject!("Argument {} must be non-NULL", index + 1);
            }
            Some(_) => {}
        }
    }
    let input = &call.input().schema;
    let (Some(range_name), Some(r::Value::Array(partitions))) = (call.string(1), call.literal(2))
    else {
        unreachable!("the signature requires a string and an array")
    };
    let mut partition_indices = Vec::with_capacity(partitions.len());
    for partition in partitions {
        let r::Value::String(name) = partition else {
            reject!("Partitioning columns array cannot have NULL values");
        };
        let index = column_index(input, name)?;
        let ty = &input[index].ty;
        if let Some(description) = types::unpartitionable_description(ty).or_else(|| {
            matches!(ty, Type::Array(_) | Type::Struct(_)).then(|| ty.external_name().into())
        }) {
            reject!("Column {name} ({description}) is not allowed for partitioning");
        }
        partition_indices.push(index);
    }
    let index = column_index(input, range_name)?;
    let range_type = &input[index].ty;
    if !matches!(range_type, Type::Range(_)) {
        reject!("Column {range_name} is not of RANGE type");
    }
    if partition_indices.contains(&index) {
        reject!(
            "Column {range_name} cannot be used as both a range column and a partitioning column"
        );
    }
    let kept: Vec<usize> = (0..input.len())
        .filter(|index| &*input[*index].name != "session_range")
        .collect();
    let mut result: Vec<Column> = kept.iter().map(|index| input[*index].clone()).collect();
    result.push(Column::new("session_range", range_type.clone()));
    let call = r::RangeSessionizeCall {
        range: index,
        partitions: partition_indices,
        needs_overlap: call.literal(3) == Some(&r::Value::Enum(OVERLAPS)),
        kept,
    };
    Ok((Call::RangeSessionize(call), result))
}

pub(super) fn column_index(columns: &[Column], name: &str) -> Result<usize> {
    let mut matches = columns
        .iter()
        .enumerate()
        .filter(|(_, column)| column.name.eq_ignore_case(name));
    match (matches.next(), matches.next()) {
        (Some((index, _)), None) => Ok(index),
        (None, _) => reject!("Unrecognized column {name}"),
        (Some(_), Some(_)) => reject!("Column name {name} is ambiguous"),
    }
}

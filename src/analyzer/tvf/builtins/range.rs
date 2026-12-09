use crate::ascii::EqIgnoreCase as _;
use std::sync::LazyLock;

use crate::analyzer::types;
use crate::ast;
use crate::catalog::{
    Column, TableValuedFunctionArgument as Argument, TableValuedFunctionResult,
    TableValuedFunctionSignature,
};
use crate::error::Result;
use crate::resolved as r;
use crate::resolved::BuiltinTableValuedFunction as B;
use crate::types::{EnumType, EnumValue, Type};

pub(super) fn signature() -> TableValuedFunctionSignature {
    static MODE: LazyLock<Type> = LazyLock::new(|| {
        Type::Enum(
            EnumType::opaque(
                "RANGE_SESSIONIZE_MODE",
                vec![EnumValue::new("OVERLAPS", 1), EnumValue::new("MEETS", 2)],
            )
            .into(),
        )
    });
    TableValuedFunctionSignature {
        arguments: vec![
            Argument::any_relation(),
            Argument::positional(Type::String),
            Argument::positional(Type::Array(Type::String.into())),
            Argument::positional(MODE.clone()).optional(Some(r::Value::Enum(2))),
        ],
        result: TableValuedFunctionResult::AnyRelation,
    }
}

pub(super) fn resolve(
    tvf: &ast::Tvf,
    arguments: &[r::TvfArgument],
    concrete: &[r::ConcreteTvfArgument],
) -> Result<Vec<Column>> {
    let invalid = |reason: String| super::invalid(tvf, B::RangeSessionize, &reason);
    for (index, argument) in arguments.iter().enumerate().skip(1) {
        let r::TvfArgument::Expr(r::Expr::Literal { value, .. }) = argument else {
            return Err(invalid(format!("Argument {} must be a literal", index + 1)));
        };
        if *value == r::Value::Null {
            return Err(invalid(format!("Argument {} must be non-NULL", index + 1)));
        }
    }
    let r::ConcreteTvfArgument::Relation(input) = &concrete[0] else {
        unreachable!("the signature requires a relation")
    };
    let r::TvfArgument::Expr(r::Expr::Literal {
        value: r::Value::String(range_name),
        ..
    }) = &arguments[1]
    else {
        unreachable!("the signature requires a string")
    };
    let r::TvfArgument::Expr(r::Expr::Literal {
        value: r::Value::Array(partitions),
        ..
    }) = &arguments[2]
    else {
        unreachable!("the signature requires an array")
    };
    let mut partition_indices = Vec::with_capacity(partitions.len());
    for partition in partitions {
        let r::Value::String(name) = partition else {
            return Err(invalid(
                "Partitioning columns array cannot have NULL values".into(),
            ));
        };
        let index = column_index(input, name).map_err(invalid)?;
        let ty = input[index].ty();
        if let Some(description) = types::unpartitionable_description(ty).or_else(|| {
            matches!(ty, Type::Array(_) | Type::Struct(_)).then(|| ty.external_name().into())
        }) {
            return Err(invalid(format!(
                "Column {name} ({description}) is not allowed for partitioning"
            )));
        }
        partition_indices.push(index);
    }
    let index = column_index(input, range_name).map_err(invalid)?;
    let range_type = input[index].ty();
    if !matches!(range_type, Type::Range(_)) {
        return Err(invalid(format!("Column {range_name} is not of RANGE type")));
    }
    if partition_indices.contains(&index) {
        return Err(invalid(format!(
            "Column {range_name} cannot be used as both a range column and a partitioning column"
        )));
    }
    let mut output: Vec<Column> = input
        .iter()
        .filter(|column| column.name() != "session_range")
        .cloned()
        .collect();
    output.push(Column::new("session_range", range_type.clone()));
    Ok(output)
}

pub(super) fn column_index(columns: &[Column], name: &str) -> std::result::Result<usize, String> {
    let mut matches = columns
        .iter()
        .enumerate()
        .filter(|(_, column)| column.name().eq_ignore_case(name));
    let Some((index, _)) = matches.next() else {
        return Err(format!("Unrecognized column {name}"));
    };
    if matches.next().is_some() {
        return Err(format!("Column name {name} is ambiguous"));
    }
    Ok(index)
}

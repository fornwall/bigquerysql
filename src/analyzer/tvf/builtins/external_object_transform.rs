use crate::analyzer::Analyzer;
use crate::ast;
use crate::bigquery::rejection_priority::RejectionPriority;
use crate::catalog::{
    Column, TableValuedFunctionArgument as Argument, TableValuedFunctionResult,
    TableValuedFunctionSignature,
};
use crate::error::{Error, Result};
use crate::resolved as r;
use crate::resolved::BuiltinTableValuedFunction as B;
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

pub(super) fn resolve(
    analyzer: &mut Analyzer<'_>,
    tvf: &ast::Tvf,
    arguments: &[r::TvfArgument],
    concrete: &[r::ConcreteTvfArgument],
) -> Result<Vec<Column>> {
    let invalid = |reason: String| super::invalid(tvf, B::ExternalObjectTransform, &reason);
    let values = match concrete.get(1) {
        Some(r::ConcreteTvfArgument::Scalar {
            literal_value: Some(r::Value::Array(values)),
            ..
        }) if !values.is_empty() => values,
        _ => {
            return Err(invalid(
                "Second argument of EXTERNAL_OBJECT_TRANSFORM should be a non-empty string array \
                 literal."
                    .into(),
            ));
        }
    };
    let mut seen = false;
    for value in values {
        let r::Value::String(value) = value else {
            return Err(invalid(
                "Second argument of EXTERNAL_OBJECT_TRANSFORM may not contain NULL.".into(),
            ));
        };
        if value != "SIGNED_URL" {
            return Err(invalid(format!(
                "Second argument of EXTERNAL_OBJECT_TRANSFORM contains an unsupported transform \
                 type: {value}. Supported types are: SIGNED_URL."
            )));
        }
        if std::mem::replace(&mut seen, true) {
            return Err(invalid(
                "Second argument of EXTERNAL_OBJECT_TRANSFORM contains duplicate transform types: \
                 SIGNED_URL."
                    .into(),
            ));
        }
    }
    let relation = arguments[0]
        .as_relation()
        .expect("the signature requires a relation");
    let reason = match &*relation.scan {
        r::Scan::Table(table) => match table.table.is_external_object_table() {
            Some(true) => None,
            Some(false) => Some(
                "EXTERNAL_OBJECT_TRANSFORM only supports external object tables as the first \
                 argument.",
            ),
            None => {
                return Err(Error::unsupported(
                    "EXTERNAL_OBJECT_TRANSFORM requires catalog metadata identifying external \
                     object tables",
                ));
            }
        },
        _ => Some(
            "EXTERNAL_OBJECT_TRANSFORM requires an external object table reference as the first \
             argument. For example: EXTERNAL_OBJECT_TABLE_TRANSFORM(TABLE \
             my_dataset.my_object_table, [\"SIGNED_URL\"]).",
        ),
    };
    if let Some(reason) = reason {
        analyzer
            .collected_rejections
            .note(RejectionPriority::BuiltinTvf, reason);
    }
    let r::ConcreteTvfArgument::Relation(columns) = &concrete[0] else {
        unreachable!("the signature requires a relation")
    };
    let mut columns = columns.clone();
    columns.push(Column::new("signed_url", Type::String));
    Ok(columns)
}

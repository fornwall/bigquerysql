use super::{Call, column_named, columns, time_series, unsupported};
use crate::catalog::Column;
use crate::error::Result;
use crate::resolved as r;
use crate::types::Type;

pub(super) fn result(call: Call<'_>) -> Result<Vec<Column>> {
    let text = match call.name {
        "AI.DETECT_ANOMALIES" | "AI.FORECAST" => return time_series::result(call),
        "AI.EVALUATE" if is_tabular(call) => {
            return Err(unsupported("AI.EVALUATE of a predicted label"));
        }
        "AI.EVALUATE" => return time_series::result(call),
        "ML.DESCRIBE_DATA" => {
            call.reject_duplicate_expanded_columns()?;
            "name STRING, num_rows INT64, num_nulls INT64, num_zeros INT64, min STRING, \
             max STRING, mean FLOAT64, stddev FLOAT64, median FLOAT64, quantiles ARRAY<FLOAT64>, \
             unique INT64, avg_string_length FLOAT64, num_values INT64, \
             top_values ARRAY<STRUCT<value STRING, count INT64>>, min_array_length INT64, \
             max_array_length INT64, avg_array_length FLOAT64, total_array_length INT64, \
             array_length_quantiles ARRAY<INT64>, dimension INT64"
        }
        "ML.ENTITY_FEATURES_AT_TIME" | "ML.FEATURES_AT_TIME" => {
            return features_at_time(call);
        }
        "ML.TFDV_DESCRIBE" => {
            call.reject_duplicate_expanded_columns()?;
            "dataset_feature_statistics_list JSON"
        }
        "ML.VALIDATE_DATA_DRIFT" => {
            call.reject_duplicate_expanded_columns()?;
            super::VALIDATION
        }
        "OBJ.LIST" => {
            for (index, argument) in call.arguments.iter().enumerate() {
                if argument
                    .as_expr()
                    .is_some_and(|value| value.as_literal().is_none())
                {
                    reject!(
                        "{} expects argument {} to be a literal string.",
                        call.name,
                        index + 1
                    );
                }
            }
            "uri STRING, generation INT64, content_type STRING, size INT64, md5_hash STRING, \
             updated TIMESTAMP, metadata ARRAY<STRUCT<name STRING, value STRING>>, \
             ref STRUCT<uri STRING, version STRING, authorizer STRING, details JSON>"
        }
        "VECTOR_INDEX.STATISTICS" => "tfdv_drift FLOAT64",
        name => return Err(unsupported(name)),
    };
    Ok(columns(text))
}

/// Whether an `AI.EVALUATE` predicts a label, not a time series.
fn is_tabular(call: Call<'_>) -> bool {
    call.argument("label_col").is_some()
        && call.argument("timestamp_col").is_none()
        && call.argument("data_col").is_none()
}

fn features_at_time(call: Call<'_>) -> Result<Vec<Column>> {
    for (index, table) in call.tables().enumerate() {
        let (table_name, time) = match index {
            0 => ("feature_table", "feature_timestamp"),
            _ => ("entity_time_table", "time"),
        };
        for (name, ty, described) in [
            ("entity_id", Type::String, "String"),
            (time, Type::Timestamp, "Timestamp"),
        ] {
            let Some(column) = column_named(table, name) else {
                reject!("{table_name} must include a '{name}' column.");
            };
            if column.ty != ty {
                reject!(
                    "{table_name} column '{name}' can only be {described} type but found {}.",
                    column.ty.short_type_name()
                );
            }
        }
    }
    Ok(call.table().to_vec())
}

pub(super) fn check_planned(call: Call<'_>) -> Result<()> {
    match call.name {
        "AI.DETECT_ANOMALIES" | "AI.EVALUATE" | "AI.FORECAST" => time_series::check_planned(call),
        "ML.DESCRIBE_DATA" => check_described(call),
        "ML.VALIDATE_DATA_SKEW" => {
            let r::TvfArgument::Model(model) = &call.arguments[0] else {
                unreachable!("the signature starts with a model");
            };
            let input = call.table();
            // Unlike elsewhere, a name in another case is that of another column.
            let mut names = model.feature_columns.iter().map(|feature| &feature.name);
            if names.any(|name| input.iter().any(|column| column.name == *name)) {
                return Ok(());
            }
            reject!(
                "The 2nd argument should contain at least 1 feature column that the model is \
                 trained on."
            )
        }
        "VECTOR_INDEX.STATISTICS" => match call.arguments[0].as_relation() {
            Some(table) if matches!(&*table.scan, r::Scan::Table(_)) => Ok(()),
            _ => reject!("The 1st argument for {} must be a table.", call.name),
        },
        _ => Ok(()),
    }
}

fn check_described(call: Call<'_>) -> Result<()> {
    for column in call.table() {
        let element = column.ty.array_element();
        if matches!(element, Some(Type::Struct(_)))
            || matches!(
                element.unwrap_or(&column.ty),
                Type::Json | Type::Geography | Type::Interval | Type::Range(_)
            )
        {
            reject!(
                "Input data column {} of {} has the unsupported type {}",
                column.name,
                call.name,
                column.ty.short_type_name()
            );
        }
    }
    Ok(())
}

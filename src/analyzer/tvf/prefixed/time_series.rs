use super::{Call, FORECAST_METRICS, column_named, columns, unsupported};
use crate::catalog::Column;
use crate::error::Result;
use crate::resolved as r;
use crate::types::Type;

const MODELS: [&str; 3] = ["TimesFM 2.0", "TimesFM 2.5", "TimesFM 3.0"];

pub(super) fn result(call: Call<'_>) -> Result<Vec<Column>> {
    let name = call.name;
    if let Some(model) = call.string("model")
        && !MODELS.contains(&model)
    {
        reject!(
            "model of {name} is expected to be a STRING literal with value in {{{}}}, but value \
             {model} was passed.",
            MODELS.join(", ")
        );
    }
    if let Some(r::Value::Int64(horizon)) = call.argument("horizon").and_then(r::Expr::as_literal)
        && !(1..=10_000).contains(horizon)
    {
        reject!("`horizon` must be within [1, 10000], but was {horizon} for {name}.");
    }
    if name == "AI.FORECAST" {
        check_target(call)?;
    }
    for argument in ["timestamp_col", "data_col"] {
        check_name(call, argument)?;
    }
    if name == "AI.DETECT_ANOMALIES" {
        let has_target = call.argument("target_start_timestamp").is_some();
        let has_target_points = call.argument("target_last_n_points").is_some();
        if call.tables().count() == 2 {
            if has_target || has_target_points {
                reject!(
                    "{name} does not accept the arguments target_start_timestamp or \
                     target_last_n_points when two tables are provided."
                );
            }
        } else if has_target == has_target_points {
            reject!(
                "{name} expects one and only one of the target_start_timestamp or \
                 target_last_n_points is provided."
            );
        }
    }
    call.reject_duplicate_columns()?;
    let mut result = id_columns(call)?;
    let own = match name {
        "AI.EVALUATE" => &format!(
            "{FORECAST_METRICS}, mean_absolute_scaled_error FLOAT64, ai_evaluate_status STRING"
        ),
        "AI.DETECT_ANOMALIES" => {
            "time_series_timestamp TIMESTAMP, time_series_data FLOAT64, is_anomaly BOOL, \
             lower_bound FLOAT64, upper_bound FLOAT64, anomaly_probability FLOAT64, \
             ai_detect_anomalies_status STRING"
        }
        _ => {
            let argument = "output_historical_time_series";
            let has_history = call.argument(argument).map(r::Expr::as_literal);
            let start = match has_history {
                Some(None) => reject!(
                    "{argument} of {name} is expected to be a Bool literal, but BOOL was passed."
                ),
                Some(Some(r::Value::Bool(true))) => {
                    "time_series_type STRING, time_series_timestamp TIMESTAMP, \
                     time_series_data FLOAT64"
                }
                _ => "forecast_timestamp TIMESTAMP, forecast_value FLOAT64",
            };
            &format!(
                "{start}, confidence_level FLOAT64, prediction_interval_lower_bound FLOAT64, \
                 prediction_interval_upper_bound FLOAT64, ai_forecast_status STRING"
            )
        }
    };
    result.extend(columns(own));
    Ok(result)
}

/// Checks which of the arguments for data and for several targets an `AI.FORECAST` has.
fn check_target(call: Call<'_>) -> Result<()> {
    let name = call.name;
    if call.argument("timestamp_col").is_none() {
        reject!("{name} expects the Named Argument `timestamp_col` to be specified.");
    }
    match (call.argument("data_col"), call.argument("target_cols")) {
        (None, None) => {
            reject!("{name} expects either `data_col` or `target_cols` to be specified.")
        }
        (Some(_), Some(_)) => reject!(
            "{name} expects either `data_col` or `target_cols` to be specified, but both were \
             passed."
        ),
        _ => {}
    }
    let multivariate = [
        "target_cols",
        "past_covariate_cols",
        "future_covariate_cols",
    ];
    let written = multivariate
        .into_iter()
        .find(|name| call.argument(name).is_some());
    match written {
        Some(written) if call.string("model") != Some("TimesFM 3.0") => {
            reject!("{written} can only be used when `model` is 'TimesFM 3.0'.")
        }
        Some(_) => Err(unsupported(
            "AI.FORECAST with more than one target or covariate",
        )),
        None => Ok(()),
    }
}

/// Checks that an argument that names a column is a literal other than NULL.
fn check_name(call: Call<'_>, name: &str) -> Result<()> {
    let function = call.name;
    match (call.argument(name), function) {
        (None, "AI.DETECT_ANOMALIES") => reject!("{name} of {function} must be specified."),
        (None, _) => reject!(
            "{function} expects either timestamp_col and data_col to be provided for TimesFM \
             forecasting tasks, or label_col for tabular classification/regression tasks."
        ),
        (Some(value), _) if value.as_literal().is_some() => Ok(()),
        // Refused once the statement is planned.
        (Some(_), "AI.FORECAST") => Ok(()),
        (Some(_), "AI.DETECT_ANOMALIES") => {
            reject!("{function} expects the {name} to be a string value but STRING was passed.")
        }
        (Some(_), _) => reject!(
            "{function} expects the {name} to be a STRING literal value but STRING was passed."
        ),
    }
}

/// The columns that tell the time series apart, as `id_cols` spells their names.
fn id_columns(call: Call<'_>) -> Result<Vec<Column>> {
    let function = call.name;
    let Some(argument) = call.argument("id_cols") else {
        return Ok(Vec::new());
    };
    let expected = |what: &str| {
        invalid!(
            "id_cols of {function} is expected to be a ARRAY<STRING> literal{what} was passed."
        )
    };
    let Some(r::Value::Array(names)) = argument.as_literal() else {
        return Err(expected(", but ARRAY<STRING>"));
    };
    if names.is_empty() {
        return Err(expected(" with at least one element, but empty array"));
    }
    let mut ids: Vec<Column> = Vec::with_capacity(names.len());
    for name in names {
        let r::Value::String(name) = name else {
            return Err(expected(" with no null elements, but null element"));
        };
        if column_named(&ids, name).is_some() {
            reject!(
                "Found duplicated item '{name}' in id_cols of {function}. Duplicate values are not \
                 allowed."
            );
        }
        let mut found: Option<&Type> = None;
        for table in call.tables() {
            let Some(column) = column_named(table, name) else {
                let tables = match call.tables().count() {
                    1 => "the input table",
                    _ => "both the input tables",
                };
                reject!("{function} expects {tables} to contain a column named {name}.");
            };
            let ty = &column.ty;
            match found {
                Some(first) if first != ty => reject!(
                    "The '{name}' column in the two input tables must have the same type, but got \
                     {} and {}.",
                    first.short_type_name(),
                    ty.short_type_name()
                ),
                _ => found = Some(ty),
            }
        }
        let ty = found.expect("the signature requires a table");
        if function == "AI.EVALUATE" && !matches!(ty, Type::String | Type::Int64) {
            reject!(
                "{function} expects the column {name} specified in id_cols to be INT64 or STRING \
                 type, but {} was passed.",
                ty.internal_type_name()
            );
        }
        ids.push(Column::new(&**name, ty.clone()));
    }
    Ok(ids)
}

pub(super) fn check_planned(call: Call<'_>) -> Result<()> {
    let function = call.name;
    for name in ["confidence_level", "anomaly_prob_threshold"] {
        if let Some(r::Value::Float64(value)) = call.argument(name).and_then(r::Expr::as_literal)
            && !(0.0..1.0).contains(value)
        {
            reject!("`{name}` must be within [0, 1), but was {value} for {function}.");
        }
    }
    let mut names = Vec::with_capacity(2);
    for argument in ["timestamp_col", "data_col"] {
        match call.string(argument) {
            None => reject!("Invalid {argument} argument of {function}, should be a literal value"),
            Some("") => reject!("{argument} argument of {function} cannot be empty."),
            Some(name) => names.push(name),
        }
    }
    let check_type = |name: &str, ty: &Type, fits: bool, expected: &str| {
        if fits {
            return Ok(());
        }
        Err(invalid!(
            "The '{name}' column needs to be {expected}, but the type is {}",
            ty.short_type_name()
        ))
    };
    for table in call.tables() {
        for (index, name) in names.iter().enumerate() {
            let Some(Column { ty, .. }) = column_named(table, name) else {
                reject!("column {name} is not found in the input of {function}");
            };
            let (fits, expected) = match index {
                0 => (
                    matches!(ty, Type::Timestamp | Type::Datetime | Type::Date),
                    "timestamp, datetime or date type",
                ),
                _ => (ty.is_numeric(), "INT64, FLOAT64, NUMERIC or BIGNUMERIC"),
            };
            check_type(name, ty, fits, expected)?;
        }
    }
    for Column { name, ty, .. } in id_columns(call)? {
        let element = ty.array_element().unwrap_or(&ty);
        let fits = matches!(element, Type::String | Type::Int64);
        let expected = "STRING, INT64, ARRAY<STRING>, or ARRAY<INT64> type";
        check_type(&name, &ty, fits, expected)?;
    }
    Ok(())
}

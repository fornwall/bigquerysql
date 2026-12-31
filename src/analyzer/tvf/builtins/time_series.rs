use super::*;

const MODELS: [&str; 3] = ["TimesFM 2.0", "TimesFM 2.5", TIMES_FM_3];
/// The model that takes several series at once, whose numbers are checked once the statement is
/// planned.
const TIMES_FM_3: &str = "TimesFM 3.0";

/// The arguments of an `AI.FORECAST` that name the series it forecasts, and those it only reads.
const SERIES: [&str; 3] = [
    "target_cols",
    "past_covariate_cols",
    "future_covariate_cols",
];

pub(super) fn result(call: Call<'_>) -> Result<Vec<Column>> {
    let name = call.name;
    check_arguments(call)?;
    let ids = column_names(call, "id_cols")?;
    let history = "output_historical_time_series";
    let has_history = call.argument(history).map(r::Expr::as_literal);
    if has_history == Some(None) {
        reject!("{history} of {name} is expected to be a Bool literal, but BOOL was passed.");
    }
    call.reject_duplicate_columns(name)?;
    let ids = id_columns(call, &ids)?;
    let [targets, past, future] = series_names(call)?;
    let has_history = has_history == Some(Some(&r::Value::Bool(true)));
    let covariates = past.len() + future.len();
    // A single target without covariates also has the columns that a `data_col` gives.
    let key = match (targets.len(), covariates, has_history) {
        (0, _, false) => "",
        (0, _, true) => "history",
        (1, 0, false) => "target",
        (1, 0, true) => "target+history",
        _ => "targets",
    };
    let named = |part: &str| match part {
        "$targets" => {
            let time = call.string("timestamp_col").expect("a checked literal");
            let mut columns = vec![Column::new(time, Type::Timestamp)];
            columns.extend(targets.iter().map(|name| Column::new(*name, forecast())));
            columns
        }
        _ => ids.clone(),
    };
    call.result(key, named).ok_or_else(|| unsupported(name))
}

/// The type of the column that a result has for each of the `target_cols`.
fn forecast() -> Type {
    let fields = [
        "value",
        "prediction_interval_lower_bound",
        "prediction_interval_upper_bound",
    ];
    let fields = fields.map(|name| StructField::named(name, Type::Float64));
    Type::Struct(fields.to_vec().into())
}

/// Checks the arguments that are not about the columns of the tables, in BigQuery's order.
fn check_arguments(call: Call<'_>) -> Result<()> {
    let name = call.name;
    let is_literal = |argument: &str| {
        let value = call.argument(argument);
        value.is_none_or(|value| value.as_literal().is_some())
    };
    let is_set = |argument: &str| call.argument(argument).is_some();
    match name {
        "AI.FORECAST" => check_target(call)?,
        "AI.EVALUATE" => {
            if is_set("label_col") || !is_set("timestamp_col") || !is_set("data_col") {
                reject!(
                    "{name} expects either timestamp_col and data_col to be provided for TimesFM \
                     forecasting tasks, or label_col for tabular classification/regression tasks."
                );
            }
            if is_set("n_ensembles") {
                reject!("{name} doesn't support n_ensembles as an argument for TimesFM.");
            }
            for argument in ["timestamp_col", "data_col"] {
                if !is_literal(argument) {
                    reject!(
                        "{name} expects the {argument} to be a STRING literal value but STRING \
                         was passed."
                    );
                }
            }
        }
        _ => {
            for argument in [
                "continuous_query_window_size",
                "continuous_query_detection_interval",
            ] {
                if is_set(argument) {
                    reject!(
                        "{argument} is not supported in batch queries. Please remove this \
                         argument or run the query in continuous mode."
                    );
                }
            }
            for argument in ["timestamp_col", "data_col"] {
                if !is_set(argument) {
                    reject!("{argument} of {name} must be specified.");
                }
                if !is_literal(argument) {
                    reject!(
                        "{name} expects the {argument} to be a string value but STRING was passed."
                    );
                }
            }
        }
    }
    if !is_literal("model") {
        if name == "AI.FORECAST" {
            reject!("{name} expects the Named Argument `model` to be a literal value.");
        }
        reject!("model of {name} is expected to be a STRING literal, but STRING was passed.");
    }
    if let Some(model) = call.string("model")
        && !MODELS.contains(&model)
    {
        reject!(
            "model of {name} is expected to be a STRING literal with value in {{{}}}, but value \
             {model} was passed.",
            MODELS.join(", ")
        );
    }
    check_series(call)?;
    let has_one_table = call.tables().count() == 1;
    let has_target = is_set("target_start_timestamp");
    let has_target_points = is_set("target_last_n_points");
    if name == "AI.DETECT_ANOMALIES" {
        for argument in [
            "anomaly_prob_threshold",
            "target_last_n_points",
            "full_table_detection_mode",
        ] {
            if !is_literal(argument) {
                reject!(
                    "{name} expects the Named Argument `{argument}` to be a literal value if \
                     provided."
                );
            }
        }
        if !has_one_table && (has_target || has_target_points) {
            reject!(
                "{name} does not accept the arguments target_start_timestamp or \
                 target_last_n_points when two tables are provided."
            );
        }
    }
    check_context_window(call)?;
    if name == "AI.FORECAST" {
        if !["horizon", "confidence_level", "forecast_end_timestamp"]
            .into_iter()
            .all(is_literal)
        {
            reject!(
                "{name} expects the Named Argument `horizon`, `confidence_level`, \
                 `forecast_end_timestamp` to be a literal value."
            );
        }
        if model(call) == TIMES_FM_3 {
            for argument in ["timestamp_col", "data_col"] {
                if !is_literal(argument) {
                    reject!(
                        "{name} expects the Named Argument `{argument}` to be a literal value."
                    );
                }
            }
        }
    } else if !is_literal("horizon") {
        reject!("{name} expects the Named Argument `horizon` to be a literal value.");
    }
    if model(call) != TIMES_FM_3
        && let Some(horizon) = call.integer("horizon")
        && !(1..=10_000).contains(&horizon)
    {
        reject!("`horizon` must be within [1, 10000], but was {horizon} for {name}.");
    }
    if is_set("horizon") && is_set("forecast_end_timestamp") {
        reject!(
            "{name} expects either `horizon` or `forecast_end_timestamp` to be set, but both were \
             passed."
        );
    }
    if name == "AI.DETECT_ANOMALIES" {
        let mode = call.argument("full_table_detection_mode");
        if mode.and_then(r::Expr::as_literal) == Some(&r::Value::Bool(true)) {
            reject!("full_table_detection_mode is only supported for ARIMA_PLUS model.");
        }
        if has_one_table && has_target == has_target_points {
            reject!(
                "{name} expects one and only one of the target_start_timestamp or \
                 target_last_n_points is provided."
            );
        }
        if let Some(points) = call.integer("target_last_n_points")
            && !(1..=10_000).contains(&points)
        {
            reject!(
                "{name} expects the target_last_n_points to be in range (0, 10000] but {points} \
                 was passed."
            );
        }
    }
    Ok(())
}

/// The model that answers the call.
fn model(call: Call<'_>) -> &str {
    call.string("model").unwrap_or("TimesFM 2.5")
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
        _ => Ok(()),
    }
}

/// Checks the arguments of [`SERIES`], in which a column may stand only once.
fn check_series(call: Call<'_>) -> Result<()> {
    if let Some(written) = SERIES.iter().find(|name| call.argument(name).is_some()) {
        if model(call) != TIMES_FM_3 {
            reject!("{written} can only be used when `model` is '{TIMES_FM_3}'.");
        }
        if call.argument("target_cols").is_none() {
            reject!("{written} can only be specified when `target_cols` is specified.");
        }
    }
    let series = series_names(call)?;
    for (index, names) in series.iter().enumerate() {
        for name in names {
            let has_name = |names: &Vec<&str>| names.iter().any(|known| known.eq_ignore_case(name));
            if let Some(first) = series[..index].iter().position(has_name) {
                let (first, second) = (SERIES[first], SERIES[index]);
                reject!("Column '{name}' is specified in both {first} and {second}.");
            }
        }
    }
    Ok(())
}

fn check_context_window(call: Call<'_>) -> Result<()> {
    let name = call.name;
    let Some(size) = call.argument("context_window") else {
        return Ok(());
    };
    let Some(r::Value::Int64(size)) = size.as_literal() else {
        reject!(
            "context_window of {name} is expected to be a Int64 literal, but INT64 was passed."
        );
    };
    let model = model(call);
    let sizes = match model {
        "TimesFM 2.0" => "64, 128, 256, 512, 1024, 2048",
        "TimesFM 2.5" => "64, 128, 256, 512, 1024, 2048, 4096, 8192, 15360",
        _ => return Ok(()),
    };
    if !sizes.split(", ").any(|known| known == size.to_string()) {
        reject!(
            "context_window of {name} is expected to be a Int64 literal with value in {{{sizes}}} \
             for model {model}, but number {size} was passed."
        );
    }
    Ok(())
}

/// The names in each of the arguments of [`SERIES`].
fn series_names(call: Call<'_>) -> Result<[Vec<&str>; 3]> {
    let mut series = [const { Vec::new() }; 3];
    for (names, argument) in series.iter_mut().zip(SERIES) {
        *names = column_names(call, argument)?;
    }
    Ok(series)
}

/// The names of columns that `argument` lists, or none if the call leaves it out.
fn column_names<'a>(call: Call<'a>, argument: &str) -> Result<Vec<&'a str>> {
    let function = call.name;
    let Some(value) = call.argument(argument) else {
        return Ok(Vec::new());
    };
    let expected = |what: &str| {
        invalid!(
            "{argument} of {function} is expected to be a ARRAY<STRING> literal{what} was passed."
        )
    };
    let Some(r::Value::Array(names)) = value.as_literal() else {
        return Err(expected(", but ARRAY<STRING>"));
    };
    if names.is_empty() {
        return Err(expected(" with at least one element, but empty array"));
    }
    let mut columns: Vec<&str> = Vec::with_capacity(names.len());
    for name in names {
        let r::Value::String(name) = name else {
            return Err(expected(" with no null elements, but null element"));
        };
        if columns.iter().any(|known| known.eq_ignore_case(name)) {
            reject!(
                "Found duplicated item '{name}' in {argument} of {function}. Duplicate values are \
                 not allowed."
            );
        }
        columns.push(name);
    }
    Ok(columns)
}

/// The columns called `names`, which each table of the call has.
fn id_columns(call: Call<'_>, names: &[&str]) -> Result<Vec<Column>> {
    let function = call.name;
    let mut ids = Vec::with_capacity(names.len());
    for name in names {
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
                ty.debug_string()
            );
        }
        ids.push(Column::new(*name, ty.clone()));
    }
    Ok(ids)
}

pub(super) fn check_planned(call: Call<'_>) -> Result<()> {
    let function = call.name;
    let mut names = Vec::with_capacity(2);
    for argument in ["timestamp_col", "data_col"] {
        // An `AI.FORECAST` has `target_cols` instead.
        if call.argument(argument).is_none() {
            continue;
        }
        match call.string(argument) {
            None => reject!("Invalid {argument} argument of {function}, should be a literal value"),
            Some("") => reject!("{argument} argument of {function} cannot be empty."),
            Some(name) => names.push(name),
        }
    }
    for name in ["confidence_level", "anomaly_prob_threshold"] {
        if let Some(r::Value::Float64(value)) = call.argument(name).and_then(r::Expr::as_literal)
            && !(0.0..1.0).contains(value)
        {
            reject!("`{name}` must be within [0, 1), but was {value} for {function}.");
        }
    }
    if model(call) == TIMES_FM_3 {
        for (argument, least, most) in [("context_window", 64, 14_336), ("horizon", 1, 10_000)] {
            if let Some(number) = call.integer(argument)
                && !(least..=most).contains(&number)
            {
                reject!(
                    "{argument} of {function} is expected to be an Int64 literal between {least} \
                     and {most} for model {TIMES_FM_3}, but number {number} was passed."
                );
            }
        }
    }
    for series in series_names(call)? {
        names.extend(series);
    }
    let wrong_type = |name: &str, expected: &str, ty: String| {
        invalid!("The '{name}' column needs to be {expected}, but the type is {ty}")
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
            if !fits {
                return Err(wrong_type(name, expected, ty.debug_string()));
            }
        }
    }
    for Column { name, ty, .. } in id_columns(call, &column_names(call, "id_cols")?)? {
        let element = ty.array_element().unwrap_or(&ty);
        if !matches!(element, Type::String | Type::Int64) {
            let expected = "STRING, INT64, ARRAY<STRING>, or ARRAY<INT64> type";
            return Err(wrong_type(&name, expected, ty.short_type_name()));
        }
    }
    Ok(())
}

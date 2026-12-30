use super::{Call, FORECAST_METRICS, VALIDATION, column_named, columns, unsupported};
use crate::analyzer::types;
use crate::catalog::{Column, Model};
use crate::error::{Error, Result};
use crate::resolved as r;
use crate::types::{StructField, Type};

const REGRESSION_METRICS: &str = "mean_absolute_error FLOAT64, mean_squared_error FLOAT64, \
                                  mean_squared_log_error FLOAT64, median_absolute_error FLOAT64, \
                                  r2_score FLOAT64, explained_variance FLOAT64";
const CLASSIFICATION_METRICS: &str = "precision FLOAT64, recall FLOAT64, accuracy FLOAT64, \
                                      f1_score FLOAT64";
const ARIMA_ORDER: &str = "non_seasonal_p INT64, non_seasonal_d INT64, non_seasonal_q INT64, \
                           has_drift BOOL, log_likelihood FLOAT64, AIC FLOAT64, variance FLOAT64, \
                           seasonal_periods ARRAY<STRING>, has_holiday_effect BOOL, \
                           has_spikes_and_dips BOOL, has_step_changes BOOL";
const WEIGHTS: &str = "processed_input STRING, weight FLOAT64, \
                       category_weights ARRAY<STRUCT<category STRING, weight FLOAT64>>";
const PREDICTION_INTERVAL: &str = "standard_error FLOAT64, confidence_level FLOAT64, \
                                   prediction_interval_lower_bound FLOAT64, \
                                   prediction_interval_upper_bound FLOAT64";

/// What tells apart the results of the functions over a model.
#[derive(Clone, Copy, PartialEq)]
enum Family {
    Regression,
    Classification,
    Kmeans,
    Pca,
    TimeSeries,
    /// It is known to do none of what the others do.
    Other,
}

fn family(model: &Model) -> Option<Family> {
    Some(match &*model.model_type {
        "LINEAR_REGRESSION" => Family::Regression,
        "LOGISTIC_REGRESSION" => Family::Classification,
        "KMEANS" => Family::Kmeans,
        "PCA" => Family::Pca,
        "ARIMA_PLUS" | "ARIMA_PLUS_XREG" => Family::TimeSeries,
        "CONTRIBUTION_ANALYSIS" | "TRANSFORM_ONLY" => Family::Other,
        _ => return None,
    })
}

/// The type of a model as errors, unlike the API, spell it.
fn type_name(model: &Model) -> &str {
    match &*model.model_type {
        "LINEAR_REGRESSION" => "LINEAR_REG",
        "LOGISTIC_REGRESSION" => "LOGISTIC_REG",
        name => name,
    }
}

pub(super) fn result(call: Call<'_>, model: &Model) -> Result<Vec<Column>> {
    use Family as F;
    let unknown = || {
        let model_type = &model.model_type;
        Error::unsupported(format!(
            "table function {} over a {model_type} model",
            call.name
        ))
    };
    let family = family(model).ok_or_else(unknown)?;
    let input = call.tables().next();
    let has_regressors = model.model_type == "ARIMA_PLUS_XREG";
    let mut result = match family {
        F::TimeSeries => model.time_series_id_columns.clone(),
        _ => Vec::new(),
    };
    let own = match (call.name, family) {
        ("ML.EVALUATE", _) => return evaluate(call, model, family),
        ("ML.PREDICT" | "ML.EXPLAIN_PREDICT", F::Regression | F::Classification)
        | ("ML.PREDICT", F::Kmeans | F::Pca) => {
            return predict(call, model, family);
        }
        ("ML.TRANSFORM", F::Regression | F::Classification | F::Kmeans | F::Pca)
            if model.transform_columns.is_empty() =>
        {
            reject!(
                "The model was trained without a TRANSFORM clause and thus is unsupported in \
                 ML.TRANSFORM."
            )
        }
        ("ML.TRANSFORM", _) if !model.transform_columns.is_empty() => {
            let input = input.expect("the signature requires a table");
            check_features(call, model, input)?;
            let is_label = |column: &Column| {
                let predicted = format!("predicted_{}", column.name);
                column_named(&model.label_columns, &predicted).is_some()
            };
            let computed = model.transform_columns.iter();
            let mut result = computed
                .filter(|column| !is_label(column))
                .cloned()
                .collect();
            add_input(&mut result, input);
            return Ok(result);
        }
        ("ML.TRAINING_INFO", F::Regression | F::Classification) => {
            "training_run INT64, iteration INT64, loss FLOAT64, eval_loss FLOAT64, \
             learning_rate FLOAT64, duration_ms INT64"
        }
        ("ML.TRAINING_INFO", F::Kmeans) => {
            "training_run INT64, iteration INT64, loss FLOAT64, \
             cluster_info ARRAY<STRUCT<centroid_id INT64, cluster_radius FLOAT64, \
             cluster_size INT64>>, duration_ms INT64"
        }
        ("ML.TRAINING_INFO", F::Pca | F::TimeSeries) => {
            result.clear();
            "training_run INT64, iteration INT64, duration_ms INT64"
        }
        ("ML.WEIGHTS", F::Regression) => WEIGHTS,
        ("ML.WEIGHTS", F::Classification) => {
            result.extend(class_label(call, model)?);
            WEIGHTS
        }
        ("ML.FEATURE_INFO", _) => {
            result.clear();
            let entropy = if family == F::Kmeans {
                ", entropy FLOAT64"
            } else {
                ""
            };
            &format!(
                "input STRING, min FLOAT64, max FLOAT64, mean FLOAT64, median FLOAT64, \
                 stddev FLOAT64, category_count INT64, null_count INT64, dimension INT64{entropy}"
            )
        }
        ("ML.FORECAST" | "ML.EXPLAIN_FORECAST", F::TimeSeries)
            if has_regressors && input.is_none() =>
        {
            reject!(
                "Model type ARIMA_PLUS_XREG requires three parameters in {}.",
                call.name
            )
        }
        ("ML.FORECAST" | "ML.EXPLAIN_FORECAST", F::TimeSeries)
            if !has_regressors && input.is_some() =>
        {
            reject!(
                "Model type ARIMA_PLUS does not support a third parameter in {}.",
                call.name
            )
        }
        ("ML.FORECAST", F::TimeSeries) => {
            let confidence = if let Some(input) = input {
                let time = &*model.time_series_timestamp_column;
                let Some(column) = column_named(input, time) else {
                    reject!(
                        "Column `{time}` is not found in the input data to the {} function.",
                        call.name
                    );
                };
                check_features(call, model, input)?;
                check_time(time, &column.ty)?;
                ""
            } else {
                ", confidence_interval_lower_bound FLOAT64, confidence_interval_upper_bound FLOAT64"
            };
            &format!(
                "forecast_timestamp TIMESTAMP, forecast_value FLOAT64, \
                 {PREDICTION_INTERVAL}{confidence}"
            )
        }
        ("ML.EXPLAIN_FORECAST", F::TimeSeries) if !has_regressors => &format!(
            "time_series_timestamp TIMESTAMP, time_series_type STRING, time_series_data FLOAT64, \
             time_series_adjusted_data FLOAT64, {PREDICTION_INTERVAL}, trend FLOAT64, \
             seasonal_period_yearly FLOAT64, seasonal_period_quarterly FLOAT64, \
             seasonal_period_monthly FLOAT64, seasonal_period_weekly FLOAT64, \
             seasonal_period_daily FLOAT64, holiday_effect FLOAT64, spikes_and_dips FLOAT64, \
             step_changes FLOAT64, residual FLOAT64"
        ),
        ("ML.ARIMA_EVALUATE", F::TimeSeries) => &format!("{ARIMA_ORDER}, error_message STRING"),
        ("ML.ARIMA_COEFFICIENTS", F::TimeSeries) => {
            let weights = if has_regressors {
                &format!(", {WEIGHTS}")
            } else {
                ""
            };
            &format!(
                "ar_coefficients ARRAY<FLOAT64>, ma_coefficients ARRAY<FLOAT64>, \
                 intercept_or_drift FLOAT64{weights}"
            )
        }
        ("ML.DETECT_ANOMALIES", F::Kmeans | F::Pca | F::TimeSeries) => {
            return detect_anomalies(call, model, family);
        }
        ("ML.CENTROIDS", F::Kmeans) => {
            "centroid_id INT64, feature STRING, numerical_value FLOAT64, \
             categorical_value ARRAY<STRUCT<category STRING, value FLOAT64>>"
        }
        ("ML.PRINCIPAL_COMPONENTS", F::Pca) => {
            "principal_component_id INT64, feature STRING, numerical_value FLOAT64, \
             categorical_value ARRAY<STRUCT<category STRING, value FLOAT64>>"
        }
        ("ML.PRINCIPAL_COMPONENT_INFO", F::Pca) => {
            "principal_component_id INT64, eigenvalue FLOAT64, explained_variance_ratio FLOAT64, \
             cumulative_explained_variance_ratio FLOAT64"
        }
        ("ML.GENERATE_EMBEDDING", _) => {
            let Some(input) = input else {
                reject!(
                    "Function {} expects more than 1 argument but 1 were passed.",
                    call.name
                );
            };
            if family != F::Pca {
                reject!("Unsupported model is found in {}.", call.name);
            }
            check_input(call, model, input)?;
            result = columns("ml_generate_embedding_result ARRAY<FLOAT64>");
            add_input(&mut result, input);
            return Ok(result);
        }
        ("ML.ROC_CURVE", _) => {
            let labels = model.class_labels.len();
            let is_binary = family == F::Classification && labels <= 2;
            if !is_binary && input.is_none() {
                reject!(
                    "The ROC curve metrics of the model was not calculated during training. \
                     Please provide the data to calculate the ROC curve of the model with."
                );
            }
            if family != F::Classification {
                reject!("function only accepts Binary Classification models.");
            }
            if let Some(input) = input {
                check_input(call, model, input)?;
            }
            if !is_binary {
                reject!(
                    "function only accepts Binary Classification models, and specified model has \
                     {labels} unique labels instead of 2."
                );
            }
            "threshold FLOAT64, recall FLOAT64, false_positive_rate FLOAT64, \
             true_positives INT64, false_positives INT64, true_negatives INT64, \
             false_negatives INT64"
        }
        ("ML.VALIDATE_DATA_SKEW", _) => {
            if model.feature_columns.is_empty() {
                reject!(
                    "{} does not support model type: {}. Please provide a BQML trained model \
                     supporting feature columns.",
                    call.name,
                    type_name(model)
                );
            }
            call.reject_duplicate_expanded_columns()?;
            result.clear();
            VALIDATION
        }
        _ => return Err(refusal(call.name, model)),
    };
    result.extend(columns(own));
    Ok(result)
}

/// What a function says of a type of model that it is not for.
fn refusal(function: &str, model: &Model) -> Error {
    let ty = type_name(model);
    match function {
        "ML.PREDICT" => match ty {
            "TRANSFORM_ONLY" => invalid!(
                "transform_only model is unsupported in ml.predict. Please use ml.transform \
                 instead."
            ),
            "ARIMA_PLUS" | "ARIMA_PLUS_XREG" => invalid!(
                "ARIMA model is unsupported in ml.predict. Please use ml.forecast instead."
            ),
            _ => unsupported(function),
        },
        "ML.EXPLAIN_PREDICT" => invalid!("{ty} model is unsupported in ml.explain_predict."),
        "ML.TRANSFORM" => invalid!("{ty} model is unsupported in ML.TRANSFORM."),
        "ML.TRAINING_INFO" => invalid!("Unsupported model type {ty} is pass to TRAINING_INFO"),
        "ML.WEIGHTS" => invalid!("Model type {ty} is not supported in ml.weights."),
        "ML.PRINCIPAL_COMPONENTS" => invalid!("Model type {ty} is not supported in {function}"),
        "ML.FORECAST"
        | "ML.ARIMA_COEFFICIENTS"
        | "ML.GET_INSIGHTS"
        | "ML.PRINCIPAL_COMPONENT_INFO"
            if ty != "CONTRIBUTION_ANALYSIS" || function != "ML.GET_INSIGHTS" =>
        {
            invalid!("Model type {ty} is not supported in {function}.")
        }
        "ML.EXPLAIN_FORECAST" if !ty.starts_with("ARIMA") => {
            invalid!("Model type {ty} is not supported in EXPLAIN_FORECAST.")
        }
        "ML.DETECT_ANOMALIES" => {
            invalid!("Model type {ty} is not supported in DETECT_ANOMALIES.")
        }
        "ML.CENTROIDS" => invalid!("Model type {ty} is not expected to pass to CENTROIDS."),
        "ML.ARIMA_EVALUATE" => invalid!(
            "Only model type ARIMA_PLUS and ARIMA_PLUS_XREG are supported in ARIMA_EVALUATE, but \
             found {ty}."
        ),
        "ML.GENERATE_TABLE" | "ML.GENERATE_TEXT" => {
            invalid!("{function} expects the 1st argument to be a valid remote model.")
        }
        _ => unsupported(function),
    }
}

fn evaluate(call: Call<'_>, model: &Model, family: Family) -> Result<Vec<Column>> {
    let input = call.tables().next();
    let has_each_time = family == Family::TimeSeries
        && call.setting("perform_aggregation") == Some(&r::Value::Bool(false));
    let mut result = Vec::new();
    let metrics = match family {
        Family::Regression => REGRESSION_METRICS,
        Family::Classification => {
            &format!("{CLASSIFICATION_METRICS}, log_loss FLOAT64, roc_auc FLOAT64")
        }
        Family::Kmeans => "davies_bouldin_index FLOAT64, mean_squared_distance FLOAT64",
        Family::Pca if input.is_some() => reject!(
            "ML.EVALUATE for PCA model requires only one input argument (the model), but got {}.",
            call.arguments
                .iter()
                .filter(|argument| !argument.is_omitted())
                .count()
        ),
        Family::Pca => "total_explained_variance_ratio FLOAT64",
        Family::TimeSeries => {
            result.clone_from(&model.time_series_id_columns);
            if input.is_none() {
                ARIMA_ORDER
            } else if has_each_time {
                let data = &*model.time_series_data_column;
                result.extend(time_and_data(model));
                result.push(Column::new(format!("forecasted_{data}"), Type::Float64));
                "lower_bound FLOAT64, upper_bound FLOAT64, absolute_error FLOAT64, \
                 absolute_percentage_error FLOAT64"
            } else if model.model_type == "ARIMA_PLUS" {
                &format!("{FORECAST_METRICS}, mean_absolute_scaled_error FLOAT64")
            } else {
                FORECAST_METRICS
            }
        }
        Family::Other => return Err(unsupported(call.name)),
    };
    result.extend(columns(metrics));
    if let Some(input) = input {
        check_input(call, model, input)?;
        if has_each_time {
            add_input(&mut result, input);
        }
    }
    Ok(result)
}

fn predict(call: Call<'_>, model: &Model, family: Family) -> Result<Vec<Column>> {
    let input = call.table();
    check_features(call, model, input)?;
    let is_explained = call.name == "ML.EXPLAIN_PREDICT";
    let mut result = Vec::new();
    for label in &model.label_columns {
        result.push(label.clone());
        if family == Family::Classification && !is_explained {
            result.push(probabilities(&label.name, &label.ty));
        }
    }
    match family {
        Family::Kmeans => result.extend(columns(
            "CENTROID_ID INT64, NEAREST_CENTROIDS_DISTANCE ARRAY<STRUCT<CENTROID_ID INT64, \
             DISTANCE FLOAT64>>",
        )),
        Family::Pca => {
            for number in 1..=model.num_principal_components {
                let name = format!("principal_component_{number}");
                result.push(Column::new(name, Type::Float64));
            }
            if call.setting("keep_original_columns") != Some(&r::Value::Bool(true)) {
                let is_feature =
                    |column: &Column| column_named(&model.feature_columns, &column.name).is_some();
                let others = input.iter().filter(|column| !is_feature(column));
                result.extend(others.cloned());
                return Ok(result);
            }
        }
        Family::Classification if is_explained => {
            result.push(Column::new("probability", Type::Float64));
        }
        _ => {}
    }
    if is_explained {
        result.extend(columns(
            "top_feature_attributions ARRAY<STRUCT<feature STRING, attribution FLOAT64>>, \
             baseline_prediction_value FLOAT64, prediction_value FLOAT64, \
             approximation_error FLOAT64",
        ));
    }
    add_input(&mut result, input);
    Ok(result)
}

fn detect_anomalies(call: Call<'_>, model: &Model, family: Family) -> Result<Vec<Column>> {
    let input = call.tables().next();
    let mut result = match family {
        Family::TimeSeries => {
            let mut result = model.time_series_id_columns.clone();
            result.extend(time_and_data(model));
            result.extend(columns(
                "is_anomaly BOOL, lower_bound FLOAT64, upper_bound FLOAT64, \
                 anomaly_probability FLOAT64",
            ));
            result
        }
        _ if input.is_none() => reject!(
            "DETECT_ANOMALIES expects 3 arguments for {} models but {} were passed.",
            type_name(model),
            call.arguments
                .iter()
                .filter(|argument| !argument.is_omitted())
                .count()
        ),
        Family::Kmeans => {
            columns("is_anomaly BOOL, normalized_distance FLOAT64, CENTROID_ID INT64")
        }
        _ => columns("is_anomaly BOOL, mean_squared_error FLOAT64"),
    };
    if let Some(input) = input {
        check_input(call, model, input)?;
        add_input(&mut result, input);
    }
    Ok(result)
}

fn time_and_data(model: &Model) -> [Column; 2] {
    [
        Column::new(&*model.time_series_timestamp_column, Type::Timestamp),
        Column::new(&*model.time_series_data_column, Type::Float64),
    ]
}

/// The column by which the weights of more than two classes are told apart.
fn class_label(call: Call<'_>, model: &Model) -> Result<Option<Column>> {
    let [label] = &model.label_columns[..] else {
        return Err(unsupported(call.name));
    };
    match model.class_labels.len() {
        _ if label.ty == Type::Bool => Ok(None),
        0 => Err(Error::unsupported(format!(
            "table function {} over a model whose class labels the catalog does not tell",
            call.name
        ))),
        1 | 2 => Ok(None),
        _ => Ok(Some(Column::new("class_label", label.ty.clone()))),
    }
}

/// The name of the function as errors about its input spell it.
fn short_name(call: Call<'_>) -> &'static str {
    call.name.trim_start_matches("ML.")
}

/// Checks that `input` has what the model was trained on, and what it predicts.
fn check_input(call: Call<'_>, model: &Model, input: &[Column]) -> Result<()> {
    let function = short_name(call);
    let column = |name: &str| {
        column_named(input, name)
            .ok_or_else(|| invalid!("Data input to {function} must include a '{name}' column."))
    };
    if !model.time_series_timestamp_column.is_empty() {
        let (time, data) = (
            &model.time_series_timestamp_column,
            &model.time_series_data_column,
        );
        check_time(time, &column(time)?.ty)?;
        let ty = &column(data)?.ty;
        if !ty.is_numeric() {
            reject!(
                "Column {data} can only be numerical type but found {}.",
                ty.short_type_name()
            );
        }
        let mut missing = Vec::new();
        for id in &model.time_series_id_columns {
            match column_named(input, &id.name) {
                None => missing.push(&*id.name),
                Some(column) if column.ty != id.ty => reject!(
                    "Column {} with type {} in the data input does not match the one with type {} \
                     in the model input.",
                    id.name,
                    column.ty.short_type_name(),
                    id.ty.short_type_name()
                ),
                Some(_) => {}
            }
        }
        if !missing.is_empty() {
            let missing = missing.join(", ");
            reject!("Data input to {function} must include '{missing}' columns.");
        }
    }
    for label in &model.label_columns {
        let Some(name) = label.name.strip_prefix("predicted_") else {
            continue;
        };
        let (found, expected) = (&column(name)?.ty, &label.ty);
        let is_comparable = types::coerces_implicitly(found, expected)
            || found.is_numeric() && expected.is_numeric();
        if !is_comparable {
            reject!(
                "{function} expects that column '{name}' is a {}, but type was {}.",
                expected.short_type_name(),
                found.short_type_name()
            );
        }
    }
    check_features(call, model, input)
}

fn check_time(name: &str, ty: &Type) -> Result<()> {
    if matches!(ty, Type::Timestamp | Type::Date | Type::Datetime) {
        return Ok(());
    }
    Err(invalid!(
        "Column {name} can only be Timestamp, Date or DateTime type but found {}.",
        ty.short_type_name()
    ))
}

/// Checks that `input` has what the model was trained on, if that is more than a time series.
fn check_features(call: Call<'_>, model: &Model, input: &[Column]) -> Result<()> {
    if !model.feature_columns.is_empty() {
        call.reject_duplicate_columns(short_name(call))?;
    }
    for feature in &model.feature_columns {
        let name = &feature.name;
        let Some(column) = column_named(input, name) else {
            let end = if call.name == "ML.TRANSFORM" { "" } else { "." };
            reject!(
                "Column {name} is not found in the input data to the {} function{end}",
                short_name(call)
            );
        };
        if types::coerces_implicitly(&column.ty, &feature.ty) {
            continue;
        }
        let found = column.ty.short_type_name();
        if column.ty.is_numeric() && feature.ty.is_numeric() {
            reject!(
                "Column {name} with type {found} cannot be converted to type {} from training \
                 implicitly according to the coercion rule: \
                 https://cloud.google.com/bigquery/docs/reference/standard-sql/conversion_rules",
                feature.ty.short_type_name()
            );
        }
        let expected = if feature.ty.is_numeric() {
            &Type::Float64
        } else {
            &feature.ty
        };
        reject!(
            "Model {} cannot accept column {} due to type mismatch. Data type {found} does not \
             match what model expects: {}.",
            model.full_name,
            column.name,
            expected.short_type_name()
        );
    }
    Ok(())
}

/// Adds the columns of `input` that no column of `result` hides.
fn add_input(result: &mut Vec<Column>, input: &[Column]) {
    let own = result.len();
    for column in input {
        if column_named(&result[..own], &column.name).is_none() {
            result.push(column.clone());
        }
    }
}

fn probabilities(name: &str, label: &Type) -> Column {
    let fields = vec![
        StructField::named("label", label.clone()),
        StructField::named("prob", Type::Float64),
    ];
    let probability = Type::Struct(fields.into());
    Column::new(format!("{name}_probs"), Type::Array(probability.into()))
}

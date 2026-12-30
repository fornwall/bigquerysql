use super::{Call, column_named, unsupported};
use crate::analyzer::types;
use crate::bigquery::table_function;
use crate::catalog::{Column, Model};
use crate::error::{Error, Result};
use crate::resolved as r;
use crate::types::{StructField, Type};

/// The types of a model whose functions are known, as errors spell them.
const TYPES: [&str; 9] = [
    "ARIMA_PLUS",
    "ARIMA_PLUS_XREG",
    "CONTRIBUTION_ANALYSIS",
    "KMEANS",
    "LINEAR_REG",
    "LOGISTIC_REG",
    "MATRIX_FACTORIZATION",
    "PCA",
    "TRANSFORM_ONLY",
];

/// The type of a model as errors, unlike the API, spell it.
fn type_name(model: &Model) -> &str {
    match &*model.model_type {
        "LINEAR_REGRESSION" => "LINEAR_REG",
        "LOGISTIC_REGRESSION" => "LOGISTIC_REG",
        name => name,
    }
}

pub(super) fn result(call: Call<'_>, model: &Model) -> Result<Vec<Column>> {
    let (name, ty) = (call.name, type_name(model));
    let unsupported = |why: String| Error::unsupported(format!("table function {name} over {why}"));
    if !TYPES.contains(&ty) {
        return Err(unsupported(format!("a model of the type {ty:?}")));
    }
    let input = call.tables().next();
    let classes = model.class_labels.len();
    let is_set = |setting: &str, value| call.setting(setting) == Some(&r::Value::Bool(value));
    let evaluates_series = name == "ML.EVALUATE" && ty.starts_with("ARIMA");
    let key = match name {
        "ML.EVALUATE" if evaluates_series && input.is_some() => match ty {
            _ if is_set("perform_aggregation", false) => "each_time",
            "ARIMA_PLUS" => "ARIMA_PLUS+table",
            _ => "ARIMA_PLUS_XREG+table",
        },
        "ML.GLOBAL_EXPLAIN" if is_set("class_level_explain", true) => "each_class",
        _ => ty,
    };
    let text = table_function::result(name, key);
    let known_settings = if evaluates_series {
        "series_settings"
    } else {
        "settings"
    };
    let check_settings = || call.check_settings(known_settings, ty, classes);
    let reads_input_first = evaluates_series || name == "ML.DETECT_ANOMALIES";

    check_arguments(call, model, ty)?;
    if text.is_some() && !reads_input_first
        || matches!(
            name,
            "ML.CENTROIDS" | "ML.GENERATE_EMBEDDING" | "ML.PREDICT" | "ML.RECOMMEND"
        )
    {
        check_settings()?;
    }
    let text = text.ok_or_else(|| refusal(name, ty))?;
    match (name, ty, input) {
        ("ML.FORECAST" | "ML.EXPLAIN_FORECAST", "ARIMA_PLUS_XREG", None) => {
            reject!("Model type {ty} requires three parameters in {name}.")
        }
        ("ML.FORECAST" | "ML.EXPLAIN_FORECAST", "ARIMA_PLUS", Some(_)) => {
            reject!("Model type {ty} does not support a third parameter in {name}.")
        }
        ("ML.VALIDATE_DATA_SKEW", ..) => {}
        (_, _, Some(input)) => check_input(call, model, ty, input)?,
        _ => {}
    }
    if reads_input_first {
        check_settings()?;
    }
    if name == "ML.ROC_CURVE" && classes > 2 {
        reject!(
            "function only accepts Binary Classification models, and specified model has \
             {classes} unique labels instead of 2."
        );
    }
    let is_told = match &model.label_columns[..] {
        [label] => classes > 0 || label.ty == Type::Bool || !text.contains("$class"),
        _ => !["$class", "$estimate", "$predicted"]
            .iter()
            .any(|part| text.contains(part)),
    };
    if !is_told {
        return Err(unsupported(
            "a model whose labels the catalog does not tell".to_owned(),
        ));
    }
    let result = call.result(key, |part| part_columns(part, model, input));
    let mut result = result.expect("the key has a text");
    if ty == "PCA" && name == "ML.PREDICT" && !is_set("keep_original_columns", true) {
        result.retain(|column| column_named(&model.feature_columns, &column.name).is_none());
    }
    Ok(result)
}

/// Checks what the number of arguments and the clauses of the model decide.
fn check_arguments(call: Call<'_>, model: &Model, ty: &str) -> Result<()> {
    let (name, passed) = (call.name, call.passed());
    let has_input = call.tables().next().is_some();
    match (name, ty) {
        ("ML.DETECT_ANOMALIES", "KMEANS" | "PCA") if !has_input => reject!(
            "DETECT_ANOMALIES expects 3 arguments for {ty} models but {passed} were passed."
        ),
        ("ML.EVALUATE", "PCA") if has_input => reject!(
            "ML.EVALUATE for PCA model requires only one input argument (the model), but got \
             {passed}."
        ),
        ("ML.GENERATE_EMBEDDING", "MATRIX_FACTORIZATION") if has_input => reject!(
            "Function {name} for {ty} models only expects 1 argument but {passed} were passed."
        ),
        ("ML.GENERATE_EMBEDDING", _) if !has_input && ty != "MATRIX_FACTORIZATION" => {
            reject!("Function {name} expects more than 1 argument but 1 were passed.")
        }
        ("ML.GLOBAL_EXPLAIN", "LINEAR_REG" | "LOGISTIC_REG") if !model.enable_global_explain => {
            reject!(
                "In function GLOBAL_EXPLAIN, the input model was not explained when it was created."
            )
        }
        ("ML.ROC_CURVE", _)
            if !has_input && (ty != "LOGISTIC_REG" || model.class_labels.len() > 2) =>
        {
            reject!(
                "The ROC curve metrics of the model was not calculated during training. Please \
                 provide the data to calculate the ROC curve of the model with."
            )
        }
        ("ML.ROC_CURVE", _) => match call.expr(2).map(r::Expr::ty) {
            None | Some(Type::Struct(_)) => Ok(()),
            Some(Type::Array(element)) if **element == Type::Float64 => Ok(()),
            Some(Type::Array(element)) => reject!(
                "Threshold Array expected to contain Doubles but had {}.",
                element.short_type_name()
            ),
            Some(_) => reject!(
                "The third input of {name} is invalid. Supported types are array and struct."
            ),
        },
        ("ML.TRANSFORM", "KMEANS" | "LINEAR_REG" | "LOGISTIC_REG" | "PCA")
            if model.transform_columns.is_empty() =>
        {
            reject!(
                "The model was trained without a TRANSFORM clause and thus is unsupported in \
                 ML.TRANSFORM."
            )
        }
        ("ML.TRANSFORM", _) if model.transform_columns.is_empty() => Err(refusal(name, ty)),
        ("ML.VALIDATE_DATA_SKEW", _)
            if model.feature_columns.is_empty() || ty == "MATRIX_FACTORIZATION" =>
        {
            reject!(
                "{name} does not support model type: {ty}. Please provide a BQML trained model \
                 supporting feature columns."
            )
        }
        ("ML.VALIDATE_DATA_SKEW", _) => call.reject_duplicate_expanded_columns(),
        ("ML.WEIGHTS", "MATRIX_FACTORIZATION") if passed > 1 => reject!(
            "ML.WEIGHTS for matrix factorization models only expects 1 argument but {passed} were \
             passed."
        ),
        _ => Ok(()),
    }
}

/// What a function says of a type of model that it is not for.
fn refusal(function: &str, ty: &str) -> Error {
    let is_series = ty.starts_with("ARIMA");
    let short_name = function.split_once('.').map_or(function, |(_, name)| name);
    match function {
        "ML.PREDICT" if ty == "TRANSFORM_ONLY" => invalid!(
            "transform_only model is unsupported in ml.predict. Please use ml.transform instead."
        ),
        "ML.PREDICT" if is_series => {
            invalid!("ARIMA model is unsupported in ml.predict. Please use ml.forecast instead.")
        }
        "ML.EXPLAIN_PREDICT" => invalid!("{ty} model is unsupported in ml.explain_predict."),
        "ML.TRANSFORM" => invalid!("{ty} model is unsupported in ML.TRANSFORM."),
        "ML.TRAINING_INFO" => invalid!("Unsupported model type {ty} is pass to TRAINING_INFO"),
        "ML.WEIGHTS" => invalid!("Model type {ty} is not supported in ml.weights."),
        "ML.PRINCIPAL_COMPONENTS" => invalid!("Model type {ty} is not supported in {function}"),
        "ML.GET_INSIGHTS" if ty == "CONTRIBUTION_ANALYSIS" => unsupported(function),
        "ML.ARIMA_COEFFICIENTS"
        | "ML.FORECAST"
        | "ML.GET_INSIGHTS"
        | "ML.PRINCIPAL_COMPONENT_INFO" => {
            invalid!("Model type {ty} is not supported in {function}.")
        }
        "ML.DETECT_ANOMALIES" | "ML.EXPLAIN_FORECAST" => {
            invalid!("Model type {ty} is not supported in {short_name}.")
        }
        "ML.EVALUATE" | "ML.FEATURE_IMPORTANCE" | "ML.GLOBAL_EXPLAIN" => {
            invalid!("Model type {ty} is not supported by {short_name}.")
        }
        "ML.RECOMMEND" => invalid!("Model type {ty} is not supported in recommendations."),
        "ML.CENTROIDS" => invalid!("Model type {ty} is not expected to pass to CENTROIDS."),
        "ML.CONFUSION_MATRIX" => invalid!("CONFUSION_MATRIX only accepts classification models."),
        "ML.ADVANCED_WEIGHTS" if !matches!(ty, "LINEAR_REG" | "LOGISTIC_REG") => {
            invalid!("{function} does not support model type {ty}.")
        }
        "ML.RECONSTRUCTION_LOSS" => invalid!("Unsupported model {ty} for ML.RECONSTRUCTION()."),
        "ML.ROC_CURVE" => invalid!("function only accepts Binary Classification models."),
        "ML.ARIMA_EVALUATE" | "ML.HOLIDAY_INFO" if !is_series => invalid!(
            "Only model type ARIMA_PLUS and ARIMA_PLUS_XREG are supported in {short_name}, but \
             found {ty}."
        ),
        "ML.GENERATE_EMBEDDING" => invalid!("Unsupported model is found in {function}."),
        "ML.GENERATE_TABLE" | "ML.GENERATE_TEXT" => {
            invalid!("{function} expects the 1st argument to be a valid remote model.")
        }
        _ => unsupported(function),
    }
}

/// The columns that a named part of a result stands for.
fn part_columns(part: &str, model: &Model, input: Option<&[Column]>) -> Vec<Column> {
    let float = |name: String| Column::new(name, Type::Float64);
    let labels = &model.label_columns;
    let is_boolean = labels.iter().any(|label| label.ty == Type::Bool);
    match part {
        "$attributions" => {
            let features = model.feature_columns.iter();
            let attribution = |feature: &Column| float(format!("attribution_{}", feature.name));
            features.map(attribution).collect()
        }
        "$class_label" => {
            // The weights of two classes are those of one of them.
            let class = labels.first().filter(|_| model.class_labels.len() > 2);
            let class = class.map(|label| Column::new("class_label", label.ty.clone()));
            class.into_iter().collect()
        }
        "$classes" => {
            let count = |label: &str| {
                let is_number = label.starts_with(|first: char| first.is_ascii_digit());
                let prefix = if is_number { "_" } else { "" };
                Column::new(format!("{prefix}{label}"), Type::Int64)
            };
            match input {
                Some(_) if is_boolean => ["FALSE", "TRUE"].map(count).into(),
                None if is_boolean => ["false", "true"].map(count).into(),
                _ => model
                    .class_labels
                    .iter()
                    .map(|label| count(label))
                    .collect(),
            }
        }
        "$components" => (1..=model.num_principal_components)
            .map(|number| float(format!("principal_component_{number}")))
            .collect(),
        "$estimate" => labels
            .iter()
            .map(|label| float(label.name.to_string()))
            .collect(),
        "$expected_label" => {
            let label = labels
                .first()
                .and_then(|label| label.name.strip_prefix("predicted_"));
            let given = input
                .zip(label)
                .and_then(|(input, name)| column_named(input, name));
            let ty = given.map_or(Type::String, |column| column.ty.clone());
            vec![Column::new("expected_label", ty)]
        }
        "$features" => model.feature_columns.clone(),
        "$forecasted" => vec![float(format!(
            "forecasted_{}",
            model.time_series_data_column
        ))],
        "$ids" => model.time_series_id_columns.clone(),
        "$predicted" => labels.clone(),
        "$probabilities" => labels.iter().map(probabilities).collect(),
        "$time_and_data" => vec![
            Column::new(&*model.time_series_timestamp_column, Type::Timestamp),
            float(model.time_series_data_column.clone()),
        ],
        "$transformed" => {
            let is_label = |column: &Column| {
                column_named(labels, &format!("predicted_{}", column.name)).is_some()
            };
            let computed = model.transform_columns.iter();
            computed
                .filter(|column| !is_label(column))
                .cloned()
                .collect()
        }
        _ => unreachable!("no part of a result is called {part}"),
    }
}

/// Checks that `input` has what the model was trained on, and what it predicts if the function
/// compares with that.
fn check_input(call: Call<'_>, model: &Model, ty: &str, input: &[Column]) -> Result<()> {
    let (name, function) = (call.name, call.short_name());
    let is_series = ty.starts_with("ARIMA");
    match name {
        "ML.DETECT_ANOMALIES" | "ML.EVALUATE" | "ML.EXPLAIN_FORECAST" if is_series => {
            check_series(call, model, input)?;
        }
        "ML.CONFUSION_MATRIX" | "ML.EVALUATE" | "ML.ROC_CURVE" => {
            for label in &model.label_columns {
                let Some(name) = label.name.strip_prefix("predicted_") else {
                    continue;
                };
                let (found, expected) = (&required_column(function, input, name)?.ty, &label.ty);
                let is_comparable = function == "CONFUSION_MATRIX"
                    || types::coerces_implicitly(found, expected)
                    || found.is_numeric() && expected.is_numeric();
                if !is_comparable {
                    reject!(
                        "{function} expects that column '{name}' is a {}, but type was {}.",
                        expected.short_type_name(),
                        found.short_type_name()
                    );
                }
            }
        }
        _ => {}
    }
    let time = &*model.time_series_timestamp_column;
    let forecast_time = match name {
        "ML.FORECAST" => match column_named(input, time) {
            None => {
                reject!("Column `{time}` is not found in the input data to the {name} function.")
            }
            column => column,
        },
        _ => None,
    };
    if ty == "MATRIX_FACTORIZATION" {
        check_user_and_item(call, model, input)?;
    } else {
        check_features(call, model, input)?;
    }
    forecast_time.map_or(Ok(()), |column| check_time(time, &column.ty))
}

fn required_column<'a>(function: &str, input: &'a [Column], name: &str) -> Result<&'a Column> {
    column_named(input, name)
        .ok_or_else(|| invalid!("Data input to {function} must include a '{name}' column."))
}

/// Checks that `input` has the columns of the time series that the model was trained on.
fn check_series(call: Call<'_>, model: &Model, input: &[Column]) -> Result<()> {
    let function = call.short_name();
    let time = &model.time_series_timestamp_column;
    check_time(time, &required_column(function, input, time)?.ty)?;
    if call.name == "ML.EXPLAIN_FORECAST" {
        return Ok(());
    }
    let data = &model.time_series_data_column;
    let ty = &required_column(function, input, data)?.ty;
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
                "Column {} with type {} in the data input does not match the one with type {} in \
                 the model input.",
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
    Ok(())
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

/// Checks the columns by which a matrix factorization tells apart who rates and what.
fn check_user_and_item(call: Call<'_>, model: &Model, input: &[Column]) -> Result<()> {
    call.reject_duplicate_columns(call.short_name())?;
    let features = &model.feature_columns;
    let given = features.iter().filter_map(|feature| {
        let column = column_named(input, &feature.name)?;
        Some((feature, column))
    });
    let names = || {
        features
            .iter()
            .map(|feature| &*feature.name)
            .collect::<Vec<_>>()
    };
    match given.clone().count() {
        0 if call.name == "ML.RECOMMEND" => reject!(
            "Missing both user and item columns, {} in input data.",
            names().join(" and ")
        ),
        count if count < features.len() && call.name != "ML.RECOMMEND" => reject!(
            "Missing user and/or item column, {} in input data.",
            names().join(" or ")
        ),
        _ => {}
    }
    for (feature, column) in given {
        if !types::coerces_implicitly(&column.ty, &feature.ty) {
            reject!(
                "Column {} with type {} cannot be implicitly converted to type {} expected by the \
                 model according to the coercion rule: \
                 https://cloud.google.com/bigquery/docs/reference/standard-sql/conversion_rules.",
                feature.name,
                column.ty.short_type_name(),
                feature.ty.short_type_name()
            );
        }
    }
    Ok(())
}

/// Checks that `input` has what the model was trained on, if that is more than a time series.
fn check_features(call: Call<'_>, model: &Model, input: &[Column]) -> Result<()> {
    if !model.feature_columns.is_empty() {
        call.reject_duplicate_columns(call.short_name())?;
    }
    for feature in &model.feature_columns {
        let name = &feature.name;
        let Some(column) = column_named(input, name) else {
            let end = if call.name == "ML.TRANSFORM" { "" } else { "." };
            reject!(
                "Column {name} is not found in the input data to the {} function{end}",
                call.short_name()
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

fn probabilities(label: &Column) -> Column {
    let fields = vec![
        StructField::named("label", label.ty.clone()),
        StructField::named("prob", Type::Float64),
    ];
    let probability = Type::Struct(fields.into());
    Column::new(
        format!("{}_probs", label.name),
        Type::Array(probability.into()),
    )
}

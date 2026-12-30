//! What BigQuery requires of the options and of the columns that it trains a model with, from dry
//! runs of each option with each type of model.

use super::model::Hyperparameter;
use crate::ascii::AsciiCase as _;
use crate::ast;
use crate::error::Result;
use crate::resolved as r;
use crate::types::Type;

/// Types of models, separated by spaces. A `*` at the end stands for any end.
type ModelTypes = &'static str;

const IMPORTED: ModelTypes = "TENSORFLOW* ONNX XGBOOST";
const LINEAR: ModelTypes = "LINEAR_REG LOGISTIC_REG";
const SUPERVISED: ModelTypes = "LINEAR_REG LOGISTIC_REG BOOSTED_TREE* RANDOM_FOREST* DNN* AUTOML*";
const TIME_SERIES: ModelTypes = "ARIMA*";

/// The options that not every type of model takes, before the types that do, in the order in which
/// BigQuery lists those that a model does not take. Remote models take those without a type.
const OPTIONS: &str = "\
learn_rate: LINEAR_REG LOGISTIC_REG BOOSTED_TREE* DNN* AUTOENCODER
l1_reg: LINEAR_REG LOGISTIC_REG BOOSTED_TREE* RANDOM_FOREST* DNN*
l2_reg: LINEAR_REG LOGISTIC_REG BOOSTED_TREE* RANDOM_FOREST* DNN* MATRIX_FACTORIZATION ARIMA_PLUS_XREG
min_rel_progress early_stop: LINEAR_REG LOGISTIC_REG BOOSTED_TREE* RANDOM_FOREST* DNN* KMEANS AUTOENCODER MATRIX_FACTORIZATION
learn_rate_strategy ls_init_learn_rate: LINEAR_REG LOGISTIC_REG
data_split_method data_split_eval_fraction: LINEAR_REG LOGISTIC_REG BOOSTED_TREE* RANDOM_FOREST* DNN* MATRIX_FACTORIZATION
data_split_col: LINEAR_REG LOGISTIC_REG BOOSTED_TREE* RANDOM_FOREST* DNN* AUTOML* MATRIX_FACTORIZATION
max_iterations: LINEAR_REG LOGISTIC_REG BOOSTED_TREE* DNN* KMEANS AUTOENCODER MATRIX_FACTORIZATION
input_label_cols: LINEAR_REG LOGISTIC_REG BOOSTED_TREE* RANDOM_FOREST* DNN* AUTOML*
class_weights auto_class_weights: LOGISTIC_REG BOOSTED_TREE_CLASSIFIER RANDOM_FOREST_CLASSIFIER DNN_CLASSIFIER DNN_LINEAR_COMBINED_CLASSIFIER
num_clusters distance_type: KMEANS
item_col user_col rating_col num_factors: MATRIX_FACTORIZATION
optimize_strategy: LINEAR_REG LOGISTIC_REG
standardize_features: LINEAR_REG LOGISTIC_REG KMEANS
hidden_units: DNN* AUTOENCODER
model_path: TENSORFLOW* ONNX XGBOOST
batch_size: DNN* AUTOENCODER
dropout: BOOSTED_TREE* DNN* AUTOENCODER
max_tree_depth: BOOSTED_TREE* RANDOM_FOREST*
subsample: BOOSTED_TREE* RANDOM_FOREST* KMEANS PCA
min_split_loss: BOOSTED_TREE* RANDOM_FOREST*
feedback_type wals_alpha: MATRIX_FACTORIZATION
time_series_timestamp_col: ARIMA*
kmeans_init_method kmeans_init_col: KMEANS
time_series_data_col auto_arima data_frequency: ARIMA*
booster_type: BOOSTED_TREE*
num_parallel_tree: BOOSTED_TREE* RANDOM_FOREST*
dart_normalize_type: BOOSTED_TREE*
tree_method min_tree_child_weight colsample_bytree colsample_bylevel colsample_bynode: BOOSTED_TREE* RANDOM_FOREST*
non_seasonal_order: ARIMA*
calculate_p_values: LINEAR_REG LOGISTIC_REG
num_principal_components: PCA
activation_fn optimizer: DNN* AUTOENCODER
budget_hours: AUTOML*
include_drift holiday_region time_series_id_col: ARIMA*
pca_explained_variance_ratio scale_features: PCA
horizon: ARIMA*
optimization_objective: AUTOML*
pca_solver: PCA
auto_arima_max_order: ARIMA*
num_trials max_parallel_trials: LINEAR_REG LOGISTIC_REG BOOSTED_TREE* RANDOM_FOREST* DNN* KMEANS AUTOENCODER MATRIX_FACTORIZATION
fit_intercept: LINEAR_REG LOGISTIC_REG
l1_reg_activation: AUTOENCODER
learn_rate_array optimizer_array: DNN_LINEAR*
clean_spikes_and_dips: ARIMA*
data_split_test_fraction: LINEAR_REG LOGISTIC_REG BOOSTED_TREE* RANDOM_FOREST* DNN* MATRIX_FACTORIZATION
adjust_step_changes: ARIMA*
hparam_tuning_objectives: LINEAR_REG LOGISTIC_REG BOOSTED_TREE* RANDOM_FOREST* DNN* KMEANS AUTOENCODER MATRIX_FACTORIZATION
decompose_time_series: ARIMA_PLUS
hparam_tuning_algorithm: LINEAR_REG LOGISTIC_REG BOOSTED_TREE* RANDOM_FOREST* DNN* KMEANS AUTOENCODER MATRIX_FACTORIZATION
time_series_id_cols: ARIMA*
enable_global_explain: LINEAR_REG LOGISTIC_REG BOOSTED_TREE* RANDOM_FOREST*
trend_smoothing_window_size: ARIMA_PLUS*
category_encoding_method: LINEAR_REG LOGISTIC_REG BOOSTED_TREE* RANDOM_FOREST*
time_series_length_fraction min_time_series_length max_time_series_length: ARIMA_PLUS*
tf_version: DNN* AUTOENCODER
holiday_regions: ARIMA_PLUS*
instance_weight_col xgboost_version: BOOSTED_TREE* RANDOM_FOREST*
optimization_objective_struct: AUTOML*
dimension_id_cols: CONTRIBUTION_ANALYSIS
seasonalities: ARIMA_PLUS*
max_batching_rows:
auto_arima_min_order: ARIMA*
approx_global_feature_contrib: BOOSTED_TREE* RANDOM_FOREST*
forecast_limit_lower_bound forecast_limit_upper_bound: ARIMA ARIMA_PLUS
document_processor speech_recognizer:
hierarchical_time_series_cols: ARIMA_PLUS
is_test_col: CONTRIBUTION_ANALYSIS
metric_col accelerator_type learning_rate_multiplier evaluation_task prompt_col:
contribution_metric min_apriori_support top_k_insights_by_apriori_support pruning_method: CONTRIBUTION_ANALYSIS
hugging_face_token endpoint_idle_ttl deploy_model machine_type min_replica_count max_replica_count reservation_affinity_type reservation_affinity_key reservation_affinity_values:
objective tweedie_variance_power: BOOSTED_TREE_REGRESSOR RANDOM_FOREST_REGRESSOR";

/// What a model is trained with.
pub(crate) struct Training<'a> {
    /// The type of the model in upper case, or nothing if no literal tells it.
    model_type: String,
    /// The options that are set, under the names that BigQuery knows them by.
    options: Vec<(String, &'a r::Expr)>,
}

impl<'a> Training<'a> {
    pub(crate) fn of(options: &'a [r::ResolvedOption]) -> Self {
        let set = options.iter().filter(|it| !it.value.is_null_literal());
        let mut training = Self {
            model_type: String::new(),
            options: set.map(|it| (known_name(it), &it.value)).collect(),
        };
        training.model_type =
            (training.text("model_type").unwrap_or_default()).to_ascii_uppercase();
        training
    }

    fn is(&self, types: ModelTypes) -> bool {
        types.split(' ').any(|ty| match ty.strip_suffix('*') {
            Some(begin) => self.model_type.starts_with(begin),
            None => self.model_type == ty,
        })
    }

    #[inline(never)]
    fn option(&self, name: &str) -> Option<&(String, &'a r::Expr)> {
        self.options.iter().rfind(|(set, _)| set == name)
    }

    fn sets(&self, option: &str) -> bool {
        self.option(option).is_some()
    }

    /// The value of an option that is set to a literal string.
    fn text(&self, option: &str) -> Option<&'a str> {
        match self.option(option)?.1.as_literal()? {
            r::Value::String(text) => Some(text),
            _ => None,
        }
    }

    /// The elements of an option that is set to a literal array.
    fn array(&self, option: &str) -> Option<&'a [r::Value]> {
        match self.option(option)?.1.as_literal()? {
            r::Value::Array(elements) => Some(elements),
            _ => None,
        }
    }

    /// Checks the options, as BigQuery does once the tables are found and before it reads the
    /// query.
    pub(crate) fn check_options(&self, stmt: &ast::CreateModelStatement) -> Result<()> {
        let model_type = &self.model_type;
        let checks_its_connection_first = stmt.is_remote && stmt.with_connection.is_some();
        if checks_its_connection_first {
            return Ok(());
        }
        if stmt
            .options
            .as_ref()
            .is_none_or(|list| list.items.is_empty())
        {
            reject!("training options cannot be empty");
        }
        if stmt.transform.is_some() && stmt.queries.is_some() {
            reject!("TRANSFORM clause cannot be used with aliased query list.");
        }
        let mut endpoint = ENDPOINT_OPTIONS.iter().filter(|name| self.sets(name));
        match endpoint.next() {
            None if !self.sets("model_type") => {
                reject!("Option MODEL_TYPE must be specified in the model training.");
            }
            Some(name) if self.sets("model_type") => {
                reject!("MODEL_TYPE must not be set when specifying {name} training option.");
            }
            Some(_) if stmt.with_connection.is_none() => {
                reject!("REMOTE WITH CONNECTION clause is required for vertex models.");
            }
            _ if model_type.is_empty() => return Ok(()),
            _ => {}
        }
        if let Some(queries) = &stmt.queries {
            check_aliases(queries)?;
        }
        let has_query = stmt.query.is_some() || stmt.queries.is_some();
        if self.is(IMPORTED) == has_query {
            let verb = if has_query {
                "can not have"
            } else {
                "should be followed by"
            };
            reject!(
                "CREATE MODEL statements with model type {model_type} {verb} an AS SELECT \
                 statement."
            );
        }
        let mut searched = None;
        let mut refused = Vec::new();
        for (names, types) in OPTIONS.split('\n').filter_map(|line| line.split_once(':')) {
            if !self.is(types) {
                for option in names.split(' ').filter_map(|name| self.option(name)) {
                    if is_search_space(option) {
                        searched = searched.or(Some(&option.0));
                    } else {
                        refused.push(option.0.to_ascii_uppercase());
                    }
                }
            }
        }
        if !refused.is_empty() {
            reject!(
                "Option(s) {} are not supported for {model_type} model training.",
                refused.join(", ")
            );
        }
        if self
            .array("input_label_cols")
            .is_some_and(|labels| labels.len() > 1)
        {
            reject!("Multiple labels are not supported.");
        }
        if self.options.iter().any(is_search_space) && !self.sets("num_trials") {
            reject!(
                "Hyperparameter search space functions (hparam_range and hparam_candidates) are \
                 not allowed in non-hyperparameter tuning training"
            );
        }
        if let Some(name) = searched {
            reject!("Unsupported hyperparameter {name} for model_type {model_type}");
        }
        let required = if self.is(TIME_SERIES) {
            "time_series_data_col time_series_timestamp_col"
        } else if self.is("CONTRIBUTION_ANALYSIS") {
            "is_test_col contribution_metric"
        } else {
            "model_type"
        };
        if let Some(name) = required.split(' ').find(|name| !self.sets(name)) {
            reject!(
                "Model option {} must be specified for {model_type} models.",
                name.to_ascii_uppercase()
            );
        }
        let has_components = self.sets("num_principal_components");
        if self.is("PCA") && has_components == self.sets("pca_explained_variance_ratio") {
            let state = if has_components { "present" } else { "missing" };
            reject!(
                "Model options num_principal_components and pca_explained_variance_ratio are both \
                 {state} in the query. Please specify one of them."
            );
        }
        if self.is("TRANSFORM_ONLY") && stmt.transform.is_none() {
            reject!("TRANSFORM_ONLY model query must contain a TRANSFORM clause.");
        }
        if self.is(IMPORTED) && !self.sets("model_path") {
            reject!(
                "'model_path' option must be specified with the Google Cloud Storage uri of the \
                 model to load."
            );
        }
        Ok(())
    }

    /// Checks the columns that the query, or the TRANSFORM clause, gives the model.
    pub(crate) fn check_columns(
        &self,
        columns: &[r::OutputColumn],
        transform: Option<&ast::TransformClause>,
    ) -> Result<()> {
        let clause = match transform {
            Some(_) => "TRANSFORM clause",
            None => "query statement",
        };
        if self.is(TIME_SERIES) {
            return self.check_time_series(columns, clause);
        }
        let has_label = self.is(SUPERVISED);
        if !has_label && !self.is("KMEANS AUTOENCODER PCA TRANSFORM_ONLY") {
            return Ok(());
        }
        let label = match self.array("input_label_cols") {
            Some([r::Value::String(label)]) => label,
            None if !self.sets("input_label_cols") => "label",
            _ => return Ok(()),
        };
        let is_named = |option: &str, name: &str| {
            let column = self.text(option);
            column.is_some_and(|column| column.eq_ignore_case(name))
        };
        let mut found_label = None;
        let mut features = 0;
        for column in columns {
            let (name, ty) = (&*column.name, &column.column.ty);
            if let Type::Struct(fields) = ty {
                if fields.iter().any(|field| field.name.is_none()) {
                    reject!("Unnamed field in STRUCT input column '{name}' is not allowed.");
                }
                for field in &**fields {
                    let names = [name, field.name.as_deref().unwrap_or_default()];
                    self.check_feature(&names, &field.ty, clause)?;
                }
                features += fields.len();
            } else if has_label && name.eq_ignore_case(label) {
                self.check_label(ty, clause)?;
                found_label = Some(name);
            } else if self.is(LINEAR) && name.eq_ignore_case("label") {
                reject!(
                    "Column '{name}' is a reserved column name for the model type {}. Please \
                     rename the column in {clause}.",
                    self.model_type
                );
            } else if !is_named("instance_weight_col", name) && !is_named("data_split_col", name) {
                self.check_feature(&[name], ty, clause)?;
                features += 1;
            }
        }
        if let (Some(name), Some(transform)) = (found_label, transform)
            && computes(transform, name)
        {
            reject!(
                "'label' column should be directly listed in TRANSFORM clause by either using * \
                 or its name '{name}'"
            );
        }
        if features == 0 {
            reject!(
                "No feature column was found in the query. Please make sure there are more columns \
                 passed in other than label, instance_weight and data_split columns in {clause}."
            );
        }
        if !has_label || found_label.is_some() {
            return Ok(());
        }
        if columns.len() == 1 {
            reject!(
                "The input dataset must include at least one non-label/feature column in {clause} \
                 to train the model."
            );
        }
        reject!(
            "Missing '{label}' column in {clause}. Update \
             OPTIONS(input_label_cols=['your_label_col']) to indicate the correct label column \
             name."
        );
    }

    fn check_label(&self, ty: &Type, clause: &str) -> Result<()> {
        let model_type = &self.model_type;
        if model_type == "LINEAR_REG" || model_type.ends_with("_REGRESSOR") {
            if !ty.is_numeric() {
                reject!("'label' column should be numerical for model type {model_type}.");
            }
        } else if matches!(ty, Type::Array(_)) {
            reject!("'label' column cannot be a STRUCT or ARRAY in {clause}");
        } else if !is_trainable(ty) {
            reject!("'label' column is of unsupported type {ty} in {clause}");
        }
        Ok(())
    }

    /// Checks a column that the model learns from, or a field of one, by the names that lead to it.
    fn check_feature(&self, names: &[&str], ty: &Type, clause: &str) -> Result<()> {
        match ty {
            Type::Array(element) => {
                let is_sparse_vector = matches!(&**element, Type::Struct(fields)
                    if matches!(&fields[..], [index, value]
                        if index.ty == Type::Int64 && value.ty.is_numeric()));
                if !is_sparse_vector && !is_trainable(element) {
                    reject!(
                        "Array of type {element} is not supported in column {} in {clause}.",
                        names.join("_")
                    );
                }
            }
            Type::Geography => reject!(
                "Column {} in {clause} is a GEOGRAPHY column, which is currently not supported for \
                 {} models.",
                names.join("_"),
                self.model_type
            ),
            _ if !is_trainable(ty) => reject!(
                "Training is not supported for datatype {ty} for column '{}' in {clause}.",
                names.join(".")
            ),
            _ => {}
        }
        Ok(())
    }

    fn check_time_series(&self, columns: &[r::OutputColumn], clause: &str) -> Result<()> {
        const ROLES: [&str; 2] = ["time_series_data", "time_series_timestamp"];
        let model_type = &self.model_type;
        let [Some(data), Some(timestamp)] = ROLES.map(|role| self.text(&format!("{role}_col")))
        else {
            return Ok(());
        };
        let mut ids = Vec::from_iter(self.text("time_series_id_col"));
        let more = self.array("time_series_id_cols").unwrap_or_default();
        ids.extend(more.iter().filter_map(|id| match id {
            r::Value::String(id) => Some(id.as_str()),
            _ => None,
        }));
        let mut missing = vec![(ROLES[0], data), (ROLES[1], timestamp)];
        for column in columns {
            let (name, ty) = (&*column.name, &column.column.ty);
            missing.retain(|(_, column)| !column.eq_ignore_case(name));
            if name.eq_ignore_case(data) {
                if !ty.is_numeric() {
                    reject!(
                        "'time_series_data_col' must have a numerical data type, but instead has \
                         {ty} type in {clause}."
                    );
                }
            } else if name.eq_ignore_case(timestamp) {
                if !matches!(ty, Type::Timestamp | Type::Date | Type::Datetime) {
                    reject!(
                        "'time_series_timestamp_col' must have a type of Timestamp, Date or \
                         DateTime, but instead has {ty} type in {clause}."
                    );
                }
            } else if ids.iter().any(|id| id.eq_ignore_case(name)) {
                if !matches!(ty, Type::String | Type::Int64) {
                    reject!(
                        "As a time series id column, '{name}' column type must be STRING or INT64, \
                         but instead has {ty} type. Please CAST the column to STRING or INT64 in \
                         {clause}."
                    );
                }
            } else if model_type != "ARIMA_PLUS_XREG" {
                reject!(
                    "Only 'time_series_{{data, timestamp, id}}_col' are allowed as input columns \
                     for {model_type} models, but found a column named '{name}' in {clause}."
                );
            }
        }
        if let Some((role, name)) = missing.first() {
            reject!(
                "Missing '{name}' column in {clause}. Update OPTIONS({role}_col='your_{role}_col') \
                 to indicate the correct {role} column name."
            );
        }
        Ok(())
    }
}

/// The options that make a model a remote one, in the order in which BigQuery looks for them.
const ENDPOINT_OPTIONS: [&str; 3] = [
    "endpoint",
    "hugging_face_model_id",
    "model_garden_model_name",
];

/// The name under which BigQuery knows an option, which depends on the type of its value.
fn known_name(option: &r::ResolvedOption) -> String {
    let name = option.name.to_ascii_lowercase();
    let suffix = match (name.as_str(), option.value.ty()) {
        ("labels", _) => return "input_label_cols".into(),
        ("remote_service_type", _) => return "endpoint".into(),
        ("max_iteration", _) | ("holiday_region" | "time_series_id_col", Type::Array(_)) => "s",
        ("learn_rate" | "optimizer", Type::Array(element))
            if matches!(**element, Type::Struct(_)) =>
        {
            "_array"
        }
        ("optimization_objective", Type::Struct(_)) => "_struct",
        _ => "",
    };
    name + suffix
}

/// Whether an option that takes no such type has it, as `HPARAM_RANGE` or `HPARAM_CANDIDATES`
/// gives it the values that hyperparameter tuning tries.
fn is_search_space((name, value): &(String, &r::Expr)) -> bool {
    match (Hyperparameter::of_option(name), value.ty()) {
        (Some(Hyperparameter::Layers), Type::Array(element)) => {
            matches!(**element, Type::Struct(_))
        }
        (Some(_), Type::Array(_) | Type::Struct(_)) => true,
        _ => false,
    }
}

fn is_trainable(ty: &Type) -> bool {
    !matches!(
        ty,
        Type::Geography | Type::Interval | Type::Json | Type::Range(_) | Type::Struct(_)
    )
}

fn check_aliases(queries: &ast::AliasedQueryList) -> Result<()> {
    let mut names = queries.iter().map(|query| &*query.name.name);
    let known = ["training_data", "custom_holiday"];
    if let Some(name) = names.clone().find(|name| !known.contains(name)) {
        reject!("Invalid query alias: {name}.");
    }
    if !names.any(|name| name == "training_data") {
        reject!(
            "Main training data table with alias training_data is missing in aliased query list."
        );
    }
    Ok(())
}

/// Whether the clause gives the name to an expression, be it the column of that name.
fn computes(transform: &ast::TransformClause, name: &str) -> bool {
    let mut columns = transform.list.0.select_list.iter();
    columns.any(|column| {
        matches!(column, ast::SelectColumn::Expr { alias: Some(alias), .. }
            if alias.name.as_str().eq_ignore_case(name))
    })
}

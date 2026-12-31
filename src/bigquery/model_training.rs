//! What BigQuery requires of the options and of the columns that it trains a model with.

use super::model::{Hyperparameter, unknown_syntax};
use super::option_setting::is_unset;
use crate::ascii::AsciiCase as _;
use crate::ast;
use crate::encoding::double;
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

/// What BigQuery requires of the values of options, in its order. A line has the types of models, the
/// options that it is about, what holds if one of those is set, and the error.
///
/// `name` says that an option is set, `name=A|B` that it has one of these values, and `!` that it is
/// not so. Bounds are for the value itself, and for each element of an array; they say the error if
/// the line has none. In an error, `{}` is the value of the option, `{upper}` that in upper case, and
/// `{split}` the method that splits the data.
const REQUIREMENTS: &str = "\
* ; vertex_ai_model_id vertex_ai_model_version_aliases ; model_registry=VERTEX_AI ; vertex_ai_model_id or vertex_ai_model_version_aliases can only be set when model_registry is set to 'vertex_ai'.
* ; max_iterations ; > 0 ;
* ; min_rel_progress ; < 1 >= 0 ;
* ; min_rel_progress ; !early_stop=FALSE ; Training option MIN_REL_PROGRESS can be used only when EARLY_STOP is true.
LINEAR_REG LOGISTIC_REG BOOSTED_TREE* RANDOM_FOREST* DNN* MATRIX_FACTORIZATION ; data_split_col ; data_split_method=CUSTOM|SEQ ; Training option 'DATA_SPLIT_COL' is not allowed for '{split}' SPLIT_METHOD.
* ; data_split_method=CUSTOM|SEQ ; data_split_col ; Training option 'DATA_SPLIT_COL' is required for '{split}' SPLIT_METHOD.
* ; data_split_eval_fraction ; data_split_method=RANDOM|SEQ ; Training option 'DATA_SPLIT_EVAL_FRACTION' is not allowed for '{split}' DATA_SPLIT_METHOD. Please use 'RANDOM' or 'SEQ' for 'DATA_SPLIT_EVAL_FRACTION'.
* ; data_split_test_fraction ; data_split_method=RANDOM|SEQ ; Training option 'DATA_SPLIT_TEST_FRACTION' is not allowed for '{split}' DATA_SPLIT_METHOD. Please use 'RANDOM' or 'SEQ' for 'DATA_SPLIT_TEST_FRACTION'.
* ; data_split_test_fraction ; num_trials ; 'DATA_SPLIT_TEST_FRACTION' is only allowed in hyperparameter tuning jobs.
* ; data_split_eval_fraction data_split_test_fraction ; < 1 >= 0 ;
* ; hidden_units ; > 0 ;
* ; l1_reg l2_reg l1_reg_activation ; >= 0 ;
LINEAR_REG LOGISTIC_REG ; l1_reg ; !optimize_strategy=NORMAL_EQUATION ; Can not use NORMAL_EQUATION optimize strategy when L1_REG is present. Please use BATCH_GRADIENT_DESCENT or AUTO_STRATEGY instead.
LINEAR_REG LOGISTIC_REG ; learn_rate ; learn_rate_strategy=CONSTANT ; learn_rate can only be set if learn_rate_strategy='constant'. Try using ls_init_learn_rate instead.
* ; ls_init_learn_rate ; !learn_rate_strategy=CONSTANT ; ls_init_learn_rate can only be used when learn_rate_strategy='line_search'.
BOOSTED_TREE* ; learn_rate ; >= 0 ;
LINEAR_REG LOGISTIC_REG DNN* AUTOENCODER ; learn_rate ; > 0 ;
* ; ls_init_learn_rate ; > 0 ;
* ; class_weights ; !auto_class_weights=TRUE ; class_weights can't be set at the same time as auto_class_weights.
* ; calculate_p_values=TRUE ; category_encoding_method=DUMMY_ENCODING ; Please specify `CATEGORY_ENCODING_METHOD=DUMMY_ENCODING` to enable p_values calculation.
* ; num_clusters ; > 0 ;
* ; num_clusters ; <= 100 ; num_clusters must be no larger than 100. If you need more clusters, please contact support at https://cloud.google.com/bigquery/support.
* ; kmeans_init_col ; kmeans_init_method=CUSTOM ; Training option KMEANS_INIT_COL can be used only when KMEANS_INIT_METHOD is set to 'CUSTOM'.
* ; kmeans_init_method=CUSTOM ; kmeans_init_col ; Training option KMEANS_INIT_COL is required for 'CUSTOM' KMEANS_INIT_METHOD.
* ; kmeans_init_method=CUSTOM ; num_clusters ; Training option NUM_CLUSTERS is required for 'CUSTOM' KMEANS_INIT_METHOD.
* ; num_factors ; <= 200 > 0 ;
* ; activation_fn ; activation_fn=CRELU|ELU|RELU|RELU6|SELU|SIGMOID|TANH ; Invalid activation_fn '{}'. Valid options are: crelu, elu, relu, relu6, selu, sigmoid, tanh.
* ; optimizer ; optimizer=ADAGRAD|ADAM|FTRL|RMSPROP|SGD ; Invalid OPTIMIZER '{}'. Valid options are: Adagrad, Adam, Ftrl, RMSProp and SGD.
* ; batch_size ; <= 8192 >= 0 ;
BOOSTED_TREE* ; dropout ; booster_type=DART ; Option(s) DROPOUT are found. It can only be set for boosted tree models using dart booster.
BOOSTED_TREE* ; dart_normalize_type ; booster_type=DART ; Option(s) DART_NORMALIZE_TYPE are found. It can only be set for boosted tree models using dart booster.
DNN* AUTOENCODER ; dropout ; < 1 >= 0 ;
* ; colsample_bytree colsample_bylevel colsample_bynode ; <= 1 > 0 ;
BOOSTED_TREE* ; num_parallel_tree ; > 0 ;
RANDOM_FOREST* ; num_parallel_tree ; >= 2 ;
* ; min_split_loss min_tree_child_weight ; >= 0 ;
* ; max_tree_depth ; <= 20 > 0 ;
BOOSTED_TREE* ; subsample ; <= 1 > 0 ;
RANDOM_FOREST* ; subsample ; < 1 > 0 ;
* ; xgboost_version ; xgboost_version=0.9|2.1 ; XGBoost version {} is not supported. Here is the supported XGBoost version list: 0.9, 2.1.
* ; objective ; objective=REG:SQUARED_ERROR|REG:SQUAREDERROR|COUNT:POISSON|REG:GAMMA|REG:TWEEDIE ; Invalid objective {}. Valid choices are: reg:squared_error, count:poisson, reg:gamma, reg:tweedie.
* ; tweedie_variance_power ; objective=REG:TWEEDIE ; Option tweedie_variance_power can only be set when objective is TWEEDIE.
* ; tweedie_variance_power ; < 2 > 1 ;
* ; num_principal_components ; > 0 ;
* ; pca_explained_variance_ratio ; < 1 > 0 ;
* ; budget_hours ; <= 72 >= 1 ; Invalid budget_hours {}. Must be between 1 and 72, inclusive.
* ; optimization_objective=MAXIMIZE_PRECISION_AT_RECALL|MAXIMIZE_RECALL_AT_PRECISION ; optimization_objective_struct ; While OPTIMIZATION_OBJECTIVE is MAXIMIZE_RECALL_AT_PRECISION or MAXIMIZE_PRECISION_AT_RECALL, it should be supplied via a struct along with a double value.\x20
AUTOML_REGRESSOR ; optimization_objective ; optimization_objective=MINIMIZE_RMSE|MINIMIZE_MAE|MINIMIZE_RMSLE ; Invalid OPTIMIZATION_OBJECTIVE {upper}. For AUTOML_REGRESSOR, valid options are: MINIMIZE_RMSE (default), MINIMIZE_MAE, and MINIMIZE_RMSLE.
AUTOML_CLASSIFIER ; optimization_objective ; optimization_objective=MAXIMIZE_AU_ROC|MINIMIZE_LOG_LOSS|MAXIMIZE_AU_PRC ; Invalid OPTIMIZATION_OBJECTIVE {upper}. For binary AUTOML_CLASSIFIER, valid options are: MAXIMIZE_AU_ROC (default), MINIMIZE_LOG_LOSS, MAXIMIZE_AU_PRC, MAXIMIZE_PRECISION_AT_RECALL and MAXIMIZE_RECALL_AT_PRECISION. For multiclass AUTOML_CLASSIFIER, only MINIMIZE_LOG_LOSS is supported.
* ; non_seasonal_order ; auto_arima=FALSE ; Auto-ARIMA is enabled (by default), in this case non_seasonal_order option is not allowed. To use non_seasonal_order option, please specify auto_arima=false in the query.
* ; include_drift ; auto_arima=FALSE ; Auto-ARIMA is enabled (by default), in this case the include_drift option is not allowed, so please remove this option from the query. Model with drift is always considered in finding the best model via Auto-ARIMA.
* ; time_series_id_col time_series_id_cols ; !non_seasonal_order ; Training option 'TIME_SERIES_ID_COL' presents in the query, which indicates you want to forecast multiple time series. In this case, the auto-ARIMA algorithm must be performed for each time series, hence the non_seasonal_order option is disabled.
* ; time_series_id_col time_series_id_cols ; !auto_arima=FALSE ; Training option 'TIME_SERIES_ID_COL' presents in the query, which indicates you want to forecast multiple time series. In this case, the auto-ARIMA algorithm must be performed for each time series, hence the auto_arima option (default to true) cannot be set to false.
* ; auto_arima=FALSE ; non_seasonal_order ; Auto-ARIMA is disabled, please specify non_seasonal_order in the query.
* ; auto_arima_max_order ; !auto_arima=FALSE ; Auto-ARIMA is disabled, in this case auto_arima_max_order is not allowed.
* ; auto_arima_min_order ; !auto_arima=FALSE ; Auto-ARIMA is disabled, in this case auto_arima_min_order is not allowed.
* ; auto_arima_max_order ; <= 5 >= 1 ;
* ; auto_arima_min_order ; <= 2 >= 0 ;
* ; horizon ; <= 10000 ;
* ; trend_smoothing_window_size ; > 0 ;
* ; min_time_series_length ; time_series_length_fraction ; Missing TIME_SERIES_LENGTH_FRACTION, which must be present when MIN_TIME_SERIES_LENGTH is specified for fast time series training.
* ; max_time_series_length ; !time_series_length_fraction ; Can't use both time series length fraction and max time series length in fast time series training.
* ; time_series_length_fraction ; <= 1 > 0 ;
* ; max_time_series_length ; > 3 ;
* ; min_apriori_support ; !top_k_insights_by_apriori_support ; Model options MIN_APRIORI_SUPPORT and TOP_K_INSIGHTS_BY_APRIORI_SUPPORT are both present in the query. Please specify only one of the MIN_APRIORI_SUPPORT or TOP_K_INSIGHTS_BY_APRIORI_SUPPORT options.
* ; min_apriori_support ; <= 1 >= 0 ;
* ; top_k_insights_by_apriori_support ; <= 1000000 > 0 ;
* ; num_trials ; <= 100 >= 1 ; NUM_TRIALS option {} should be in the range of [1, 100]. If you need to run more trials, please contact support at https://cloud.google.com/bigquery/support";

/// As [`REQUIREMENTS`], for what BigQuery checks after the columns of the query.
const REQUIREMENTS_TO_TRAIN: &str = "\
* ; max_iterations ; <= 1000 ; The current model has run 0 iterations overall. Trying to run {} iterations will exceed the maximum number of iterations that a model can be trained, which is 1000. Please set max_iterations to 1000 or less.
LINEAR_REG LOGISTIC_REG ; max_iterations ; <= 50 ; max_iterations must be less than 50 in one training run. Use warm_start if additional iterations are desired.
* ; horizon ; > 0 ; HORIZON must be positive. Was passed {}.";

/// What a model is trained with.
pub(crate) struct Training<'a> {
    /// The type of the model in upper case, or nothing if no literal tells it.
    model_type: String,
    /// The options that are set, under the names that BigQuery knows them by.
    options: Vec<(String, &'a r::Expr)>,
}

impl<'a> Training<'a> {
    pub(crate) fn of(options: &'a [r::ResolvedOption]) -> Self {
        let set = (options.iter()).filter(|it| !it.value.as_literal().is_some_and(is_unset));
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

    /// Whether the options are as a [requirement](REQUIREMENTS) says, or `None` if that depends on a
    /// value that is no literal.
    fn meets(&self, requirement: &str) -> Option<bool> {
        if let Some(refused) = requirement.strip_prefix('!') {
            return self.meets(refused).map(|is_met| !is_met);
        }
        let Some((name, values)) = requirement.split_once('=') else {
            return Some(self.sets(requirement));
        };
        let Some((_, value)) = self.option(name) else {
            return Some(false);
        };
        let value = match value.as_literal()? {
            r::Value::String(text) => text,
            r::Value::Bool(true) => "TRUE",
            r::Value::Bool(false) => "FALSE",
            _ => return None,
        };
        Some(
            values
                .split('|')
                .any(|allowed| allowed.eq_ignore_case(value)),
        )
    }

    fn check_requirements(&self, requirements: &'static str) -> Result<()> {
        for requirement in requirements.split('\n') {
            let parts = Vec::from_iter(requirement.splitn(4, " ;").map(str::trim_start));
            let [types, options, requirement, error] = parts[..] else {
                unreachable!("a requirement has four parts: {requirement}");
            };
            let is_set = |option: &&str| self.is(types) && self.meets(option) == Some(true);
            for option in options.split(' ').filter(is_set) {
                let name = option.split('=').next().unwrap_or_default();
                let value = self.option(name).and_then(|(_, value)| value.as_literal());
                let (value, bounds) = if requirement.starts_with(['<', '>']) {
                    let elements = match value {
                        Some(r::Value::Array(elements)) => &elements[..],
                        Some(value) => std::slice::from_ref(value),
                        None => &[],
                    };
                    let mut elements = elements.iter();
                    let missed =
                        elements.find_map(|it| Some((it, bounds_missed(it, requirement)?)));
                    let Some((value, bounds)) = missed else {
                        continue;
                    };
                    (Some(value), bounds)
                } else if self.meets(requirement) == Some(false) {
                    (value, String::new())
                } else {
                    continue;
                };
                let value = value.map_or_default(text_of);
                if error.is_empty() {
                    reject!("Option `{name}` should be {bounds}, but was {value}.");
                }
                let split = match self.text("data_split_method") {
                    Some(method) => method,
                    None if self.is("MATRIX_FACTORIZATION") => "NO_SPLIT",
                    None => "AUTO_SPLIT",
                };
                let error = error
                    .replace("{split}", &split.to_upper())
                    .replace("{upper}", &value.to_upper());
                reject!("{}", error.replace("{}", &value));
            }
        }
        Ok(())
    }

    /// Checks the options that hold what BigQuery reads when it trains the model.
    pub(crate) fn check_training(&self) -> Result<()> {
        self.check_requirements(REQUIREMENTS_TO_TRAIN)
    }

    fn check_empty_names(&self) -> Result<()> {
        for (name, value) in &self.options {
            match value.as_literal() {
                Some(r::Value::String(text)) if text.is_empty() => {
                    reject!("Option {name} is empty. Please update its value")
                }
                Some(r::Value::Array(elements))
                    if elements.iter().any(|it| it.as_string() == Some("")) =>
                {
                    reject!("Invalid option {name}: one of the elements is empty")
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Checks the options, as BigQuery does once the tables and the connection are found and before
    /// it reads the query.
    pub(crate) fn check_options(&self, stmt: &ast::CreateModelStatement) -> Result<()> {
        let model_type = &self.model_type;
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
        if let Some(error) = unknown_syntax(stmt) {
            return Err(error);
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
        if self.meets("warm_start=TRUE") == Some(true) && !stmt.head.is_or_replace {
            reject!(
                "warm_start model option can only be used with a CREATE OR REPLACE model query."
            );
        }
        self.check_empty_names()?;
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
        self.check_requirements(REQUIREMENTS)?;
        if stmt.transform.is_some()
            && self.is("AUTOML* ARIMA* MATRIX_FACTORIZATION CONTRIBUTION_ANALYSIS")
        {
            reject!("Transform clause is not supported for the model type {model_type}");
        }
        let units = self.array("hidden_units").unwrap_or_default();
        if self.is("AUTOENCODER") && !units.is_empty() && units.len().is_multiple_of(2) {
            reject!(
                "Autoencoder model requires hidden_units to be odd length. Current length is {}.",
                units.len()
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
        if self.is(TIME_SERIES) {
            return self.check_time_series(columns);
        }
        if self.is("MATRIX_FACTORIZATION") {
            return self.check_ratings(columns);
        }
        let clause = match transform {
            Some(_) => "TRANSFORM clause",
            None => "query statement",
        };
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
            } else if is_named("instance_weight_col", name) {
                if !ty.is_numeric() {
                    reject!("'instance_weight_column' must be numerical.");
                }
            } else if is_named("data_split_col", name) {
                let is_custom = self.meets("data_split_method=CUSTOM") == Some(true);
                if is_custom && *ty != Type::Bool && !self.sets("num_trials") {
                    reject!("'DATA_SPLIT_COL' column should be of type BOOL.");
                }
            } else {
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
            let missing = |option: &str| {
                let is_given =
                    |name: &str| (columns.iter()).any(|column| column.name.eq_ignore_case(name));
                self.text(option).filter(|name| !is_given(name))
            };
            if let Some(name) = missing("data_split_col") {
                reject!(
                    "Missing '{name}' column in {clause}, which is specified as DATA_SPLIT_COL in \
                     input options."
                );
            }
            if let Some(name) = missing("instance_weight_col") {
                reject!(
                    "Missing column '{name}', which is specified as INSTANCE_WEIGHT_COL in input \
                     options."
                );
            }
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

    fn check_ratings(&self, columns: &[r::OutputColumn]) -> Result<()> {
        let expected = 3 + usize::from(self.sets("data_split_col"));
        if columns.len() != expected {
            reject!(
                "Input data in query statement for matrix factorization is missing columns. Expected \
                 {expected} received {}.",
                columns.len()
            );
        }
        for role in ["rating", "user", "item"] {
            let name = self.text(&format!("{role}_col")).unwrap_or(role);
            let mut columns = columns.iter();
            let Some(column) = columns.find(|column| column.name.eq_ignore_case(name)) else {
                reject!(
                    "Missing '{name}' column in query statement. Update \
                     OPTIONS({role}_col='your_{role}_col') to indicate the correct {role} column \
                     name."
                );
            };
            if role == "rating" && !column.column.ty.is_numeric() {
                reject!("'rating' column should be numerical in query statement.");
            }
        }
        Ok(())
    }

    fn check_time_series(&self, columns: &[r::OutputColumn]) -> Result<()> {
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
        let (mut found_ids, mut features) = (0, 0);
        for column in columns {
            let (name, ty) = (&*column.name, &column.column.ty);
            missing.retain(|(_, column)| !column.eq_ignore_case(name));
            if name.eq_ignore_case(data) {
                if !ty.is_numeric() {
                    reject!(
                        "'time_series_data_col' must have a numerical data type, but instead has \
                         {ty} type in query statement."
                    );
                }
            } else if name.eq_ignore_case(timestamp) {
                if !matches!(ty, Type::Timestamp | Type::Date | Type::Datetime) {
                    reject!(
                        "'time_series_timestamp_col' must have a type of Timestamp, Date or \
                         DateTime, but instead has {ty} type in query statement."
                    );
                }
            } else if ids.iter().any(|id| id.eq_ignore_case(name)) {
                if !matches!(ty, Type::String | Type::Int64) {
                    reject!(
                        "As a time series id column, '{name}' column type must be STRING or INT64, \
                         but instead has {ty} type. Please CAST the column to STRING or INT64 in \
                         query statement."
                    );
                }
                found_ids += 1;
            } else if model_type == "ARIMA_PLUS_XREG" {
                features += 1;
            } else {
                reject!(
                    "Only 'time_series_{{data, timestamp, id}}_col' are allowed as input columns \
                     for {model_type} models, but found a column named '{name}' in query statement."
                );
            }
        }
        if let Some((role, name)) = missing.first() {
            reject!(
                "Missing '{name}' column in query statement. Update OPTIONS({role}_col='your_{role}_col') \
                 to indicate the correct {role} column name."
            );
        }
        if found_ids == 0 && !ids.is_empty() {
            reject!(
                "Unable to identify some of the [time_series_id_cols] columns in query statement. \
                 Either specify the [time_series_id_cols] columns using \
                 OPTIONS(time_series_id_cols=['your_time_series_id_cols']) or name the \
                 time_series_id_cols columns in the data as 'time_series_id_cols'."
            );
        }
        if found_ids < ids.len() {
            reject!(
                "Missing some of '{}' columns in query statement. Update \
                 OPTIONS(time_series_id_cols=['your_time_series_id_cols']) to indicate the \
                 correct time_series_id_cols columns' names.",
                ids.join(", ")
            );
        }
        if model_type == "ARIMA_PLUS_XREG" && features == 0 {
            reject!(
                "No feature column was found in the query. Please make sure there are more columns \
                 passed in other than time_series_timestamp and time_series_data columns in query \
                 statement."
            );
        }
        Ok(())
    }
}

/// The bounds, such as `<= 200 > 0`, that a number is not within, as an error names them.
fn bounds_missed(value: &r::Value, bounds: &str) -> Option<String> {
    let value = number_of(value)?;
    let bounds = Vec::from_iter(bounds.split(' '));
    let (bounds, _) = bounds.as_chunks::<2>();
    let is_missed = |[comparison, bound]: &[&str; 2]| {
        let bound = bound.parse().unwrap_or(f64::NAN);
        !match *comparison {
            "<" => value < bound,
            "<=" => value <= bound,
            ">" => value > bound,
            _ => value >= bound,
        }
    };
    let missed = bounds.iter().position(is_missed)?;
    // BigQuery checks a lower bound by itself ahead of an upper one that is not a value.
    let named = if bounds[0][0] == "<" {
        &bounds[missed..]
    } else {
        bounds
    };
    let named = named.iter().map(|[comparison, bound]| {
        let (side, or_equal) = (&comparison[..1], &comparison[1..]);
        let side = if side == "<" { "less" } else { "greater" };
        let or_equal = if or_equal.is_empty() {
            ""
        } else {
            " or equal to"
        };
        format!("{side} than{or_equal} {bound}")
    });
    Some(named.collect::<Vec<_>>().join(" and "))
}

fn number_of(value: &r::Value) -> Option<f64> {
    match value {
        #[expect(
            clippy::cast_precision_loss,
            reason = "BigQuery compares it as a FLOAT64"
        )]
        r::Value::Int64(value) => Some(*value as f64),
        r::Value::Float64(value) => Some(*value),
        r::Value::Decimal(text) => text.parse().ok(),
        _ => None,
    }
}

/// The value of an option as an error shows it.
fn text_of(value: &r::Value) -> String {
    match value {
        r::Value::String(text) => text.to_lower(),
        r::Value::Int64(value) => value.to_string(),
        value => number_of(value).map_or_default(double::six_digits),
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

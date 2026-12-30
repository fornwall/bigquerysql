use crate::ascii::AsciiCase as _;
use crate::ast::{self, OptionsEntry};
use crate::bigquery::routine_language::{JAVASCRIPT, PYTHON};
use crate::resolved::Value;
use crate::types::{StructField, Type};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OptionTarget {
    Table,
    SnapshotTable,
    ExternalTable,
    /// A column of `CREATE EXTERNAL TABLE`, whose `OPTIONS` names are the table's.
    ExternalTableColumn,
    Column,
    TableConstraint,
    AlterTableSetOptions,
    View,
    AlterView,
    ViewColumn,
    MaterializedView,
    AlterMaterializedView,
    AlterModel,
    CreateModel,
    Schema,
    /// A replica of a schema.
    Replica,
    /// A replica of any other object, which BigQuery refuses after its options.
    UnsupportedReplica,
    Function,
    /// A stored function in JavaScript or Python, or a remote one.
    CodeFunction,
    TemporaryFunction,
    TableFunction,
    Procedure,
    MatchRecognize,
    SearchIndex,
    SearchIndexColumn,
    /// SHORTCUT: any name is accepted, as BigQuery refuses the statement for its lack of a
    /// BACKGROUND reservation; its answers with one are not known.
    AlterSearchIndex,
    VectorIndex,
    VectorIndexColumn,
    AiIndex,
    AiIndexColumn,
    ExportData,
    ExportModel,
    LoadDataFromFiles,
    LoadDataTable,
    LoadDataColumn,
    Connection,
    AlterConnection,
    ExternalSchema,
    AlterExternalSchema,
    UndropSchema,
    PropertyGraph,
    GraphLabel,
    GraphProperty,
    CreateReservation,
    AlterReservation,
    CreateReservationGroup,
    AlterReservationGroup,
    CreateCapacity,
    AlterCapacity,
    CreateAssignment,
    AlterAssignment,
    CreateDataPolicy,
    AlterDataPolicy,
    BiCapacity,
    /// Defaults such as `region-us.default_time_zone`, which
    /// `post_resolver::region_defaults` checks after the statement is resolved.
    Project,
    /// As for [`Project`](Self::Project).
    Organization,
}

impl OptionTarget {
    pub(crate) fn of_function(create: &ast::CreateFunctionStatement) -> Self {
        match create.language.as_ref().map(ast::Identifier::as_str) {
            _ if create.scope == ast::CreateScope::Temporary => OptionTarget::TemporaryFunction,
            Some(JAVASCRIPT | PYTHON) => OptionTarget::CodeFunction,
            None if create.is_remote => OptionTarget::CodeFunction,
            _ => OptionTarget::Function,
        }
    }

    /// The options that `ALTER ... SET OPTIONS` sets on an `object`.
    pub(crate) fn altered(object: ast::AlterObject) -> Self {
        match object {
            ast::AlterObject::Table => OptionTarget::AlterTableSetOptions,
            ast::AlterObject::View => OptionTarget::AlterView,
            ast::AlterObject::MaterializedView => OptionTarget::AlterMaterializedView,
            ast::AlterObject::Schema => OptionTarget::Schema,
            ast::AlterObject::ExternalSchema => OptionTarget::AlterExternalSchema,
            ast::AlterObject::Connection => OptionTarget::AlterConnection,
            ast::AlterObject::Model => OptionTarget::AlterModel,
        }
    }

    /// What errors about its values call the list, the options it declares, and those of them that
    /// BigQuery sets before it analyzes the statement.
    const fn definition(self) -> (&'static str, &'static [Options], &'static str) {
        use OptionTarget as O;
        const STORED: &str = "file_format kms_key_name managed_table_type storage_uri table_format";
        match self {
            O::Table => ("table OPTIONS", &[RESOURCE, TABLE, CREATE_TABLE], STORED),
            O::AlterTableSetOptions => (
                "table OPTIONS",
                &[RESOURCE, TABLE],
                "expiration_timestamp file_format kms_key_name partition_expiration_days \
                 storage_uri table_format",
            ),
            O::LoadDataTable => (
                "table OPTIONS",
                &[RESOURCE, TABLE, CREATE_TABLE, FILES],
                STORED,
            ),
            O::LoadDataColumn => ("table OPTIONS", &[RESOURCE, TABLE, FILES], ""),
            O::TableConstraint => ("table OPTIONS", &[RESOURCE, TABLE], ""),
            O::Column => ("ALTER COLUMN options", &[RESOURCE, TABLE], ""),
            O::SnapshotTable => (
                "snapshot table OPTIONS",
                &[RESOURCE, SNAPSHOT_TABLE],
                "expiration_timestamp",
            ),
            O::ExternalTable => ("external table OPTIONS", &[FILES, EXTERNAL_TABLE], ""),
            O::ExternalTableColumn => ("table OPTIONS", &[FILES, EXTERNAL_TABLE], ""),
            O::View => ("table OPTIONS", &[RESOURCE, VIEW], ""),
            O::AlterView => ("table OPTIONS", &[RESOURCE, VIEW], "expiration_timestamp"),
            O::ViewColumn => ("ALTER COLUMN options", &[RESOURCE, VIEW], ""),
            O::MaterializedView => (
                "materialized view OPTIONS",
                &[RESOURCE, MATERIALIZED_VIEW, CREATE_MATERIALIZED_VIEW],
                "kms_key_name",
            ),
            O::AlterMaterializedView => (
                "materialized view OPTIONS",
                &[RESOURCE, MATERIALIZED_VIEW],
                "expiration_timestamp kms_key_name",
            ),
            O::AlterModel => (
                "model OPTIONS",
                &[MODEL],
                "expiration_timestamp kms_key_name",
            ),
            O::CreateModel => ("OPTIONS()", &[CREATE_MODEL], ""),
            O::Schema => (
                "schema OPTIONS",
                &[RESOURCE, SCHEMA],
                "default_kms_key_name location",
            ),
            O::Replica => ("replica OPTIONS", &[RESOURCE, SCHEMA], ""),
            O::UnsupportedReplica => ("replica OPTIONS", &[], ""),
            O::ExternalSchema => ("schema OPTIONS", &[RESOURCE, EXTERNAL_SCHEMA], "location"),
            O::AlterExternalSchema => ("external schema OPTIONS", &[RESOURCE], ""),
            O::UndropSchema => ("UNDROP OPTIONS", &[UNDROP_SCHEMA], "location"),
            O::Function => ("function OPTIONS", STORED_FUNCTION, ""),
            O::CodeFunction => ("function OPTIONS", STORED_FUNCTION, "endpoint library"),
            O::TemporaryFunction => ("function OPTIONS", &[ROUTINE, FUNCTION], ""),
            O::TableFunction => (
                "table valued function OPTIONS",
                &[ROUTINE, STORED_ROUTINE],
                "",
            ),
            O::Procedure => ("procedure OPTIONS", &[PROCEDURE], "strict_mode"),
            O::MatchRecognize => ("table OPTIONS", &[MATCH_RECOGNIZE], ""),
            O::SearchIndex => ("SEARCH INDEX OPTIONS", &[SEARCH_INDEX], ""),
            O::SearchIndexColumn => ("SEARCH INDEX COLLUMN OPTIONS", &[SEARCH_INDEX], ""),
            O::AlterSearchIndex => ("SEARCH INDEX OPTIONS", &[], ""),
            O::VectorIndex => ("VECTOR INDEX OPTIONS", &[VECTOR_INDEX], ""),
            O::VectorIndexColumn => ("VECTOR INDEX COLUMN OPTIONS", &[INDEX_COLUMN], ""),
            O::AiIndex | O::AiIndexColumn => ("AI INDEX OPTIONS", &[INDEX_COLUMN], ""),
            O::ExportData => ("EXPORT DATA OPTIONS", &[EXPORT_DATA], "uri"),
            O::ExportModel => ("table OPTIONS", &[EXPORT_MODEL], ""),
            O::LoadDataFromFiles => ("OPTIONS()", &[FILES], ""),
            O::Connection => (
                "Create Connection OPTIONS",
                &[CONNECTION, CREATE_CONNECTION],
                "",
            ),
            O::AlterConnection => ("Alter Connection OPTIONS", &[CONNECTION], ""),
            O::PropertyGraph => ("property graph OPTIONS", &[PROPERTY_GRAPH], ""),
            O::GraphLabel => ("label OPTIONS", &[PROPERTY_GRAPH], ""),
            O::GraphProperty => ("property OPTIONS", &[PROPERTY_GRAPH], ""),
            O::CreateReservation => (
                "Create Reservation OPTIONS",
                &[RESERVATION, CREATE_RESERVATION],
                "",
            ),
            O::AlterReservation => ("Alter Reservation OPTIONS", &[RESERVATION], ""),
            O::CreateReservationGroup => {
                ("CREATE RESERVATION_GROUP OPTIONS", &[RESERVATION_GROUP], "")
            }
            O::AlterReservationGroup => {
                ("ALTER RESERVATION_GROUP OPTIONS", &[RESERVATION_GROUP], "")
            }
            O::CreateCapacity => ("Create Capacity OPTIONS", &[CAPACITY, CREATE_CAPACITY], ""),
            O::AlterCapacity => ("Alter Capacity OPTIONS", &[CAPACITY], ""),
            O::CreateAssignment => (
                "Create Assignment OPTIONS",
                &[ASSIGNMENT, CREATE_ASSIGNMENT],
                "",
            ),
            O::AlterAssignment => ("Alter Assignment OPTIONS", &[ASSIGNMENT], ""),
            O::CreateDataPolicy => ("CREATE DATA_POLICY OPTIONS", &[DATA_POLICY], ""),
            O::AlterDataPolicy => ("ALTER DATA_POLICY OPTIONS", &[DATA_POLICY], ""),
            O::BiCapacity => ("BI_CAPACITY OPTIONS", &[BI_CAPACITY], ""),
            O::Project => ("project OPTIONS", &[], ""),
            O::Organization => ("organization OPTIONS", &[], ""),
        }
    }

    /// What errors about the values in the list call it.
    pub(crate) const fn list_name(self) -> &'static str {
        self.definition().0
    }

    pub(crate) const fn takes_any_name(self) -> bool {
        matches!(
            self,
            OptionTarget::AlterSearchIndex | OptionTarget::Project | OptionTarget::Organization
        )
    }

    /// Whether BigQuery sets every option of the list before it analyzes the statement, and so
    /// reports an unknown name without its position.
    pub(crate) const fn is_set_before_analysis(self) -> bool {
        matches!(
            self,
            OptionTarget::CreateModel
                | OptionTarget::VectorIndex
                | OptionTarget::ExportModel
                | OptionTarget::LoadDataFromFiles
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OptionType {
    Bool,
    Int64,
    Float64,
    Timestamp,
    Interval,
    String,
    /// A string that is one of these names, in any case.
    Name(Names),
    StringArray,
    NameArray(Names),
    StringOrStringArray,
    StringPairArray,
    Int64Array,
    Json,
    /// `ARRAY<STRUCT<key STRING, value FLOAT64>>`.
    ClassWeights,
    /// `STRUCT<p INT64, d INT64, q INT64>`.
    ArimaOrder,
    /// A value of one of these types.
    AnyOf(&'static [Alternative]),
}

/// One of the types that an option takes: a value of the kind, or an array of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Alternative {
    One(Kind),
    Array(Kind),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Number,
    String,
    /// A string that is one of these names, in any case.
    Name(Names),
    /// `STRUCT<STRING, FLOAT64>`, or that without its last field.
    NameAndNumber,
    /// `STRUCT<STRING, STRING>`, or that without its last field.
    TwoNames,
}

impl Alternative {
    fn takes(self, ty: &Type, value: Option<&Value>) -> bool {
        match (self, ty) {
            (Alternative::Array(kind), Type::Array(element)) => {
                let elements = match value {
                    Some(Value::Array(elements)) => &elements[..],
                    _ => &[],
                };
                kind.takes(element, elements)
            }
            (Alternative::Array(_), _) => false,
            (Alternative::One(kind), _) => kind.takes(ty, value.as_slice()),
        }
    }
}

impl Kind {
    fn takes<V: std::borrow::Borrow<Value>>(self, ty: &Type, values: &[V]) -> bool {
        let begins = |types: [Type; 2]| {
            matches!(ty, Type::Struct(fields) if (1..=2).contains(&fields.len())
                && fields.iter().zip(&types).all(|(field, ty)| field.ty == *ty))
        };
        let is_named = |names, value: &Value| match value {
            Value::String(name) => is_one_of(names, name),
            _ => true,
        };
        match self {
            Kind::Number => ty.is_numeric(),
            Kind::String => *ty == Type::String,
            Kind::Name(names) => {
                *ty == Type::String && values.iter().all(|value| is_named(names, value.borrow()))
            }
            Kind::NameAndNumber => begins([Type::String, Type::Float64]),
            Kind::TwoNames => begins([Type::String, Type::String]),
        }
    }
}

impl OptionType {
    pub(crate) fn coercion_target(self) -> Option<Type> {
        Some(match self {
            OptionType::Bool => Type::Bool,
            OptionType::Int64 => Type::Int64,
            OptionType::Float64 => Type::Float64,
            OptionType::Timestamp => Type::Timestamp,
            OptionType::Interval => Type::Interval,
            OptionType::String | OptionType::Name(_) => Type::String,
            OptionType::StringArray | OptionType::NameArray(_) => {
                Type::Array(Arc::new(Type::String))
            }
            OptionType::StringOrStringArray | OptionType::AnyOf(_) => return None,
            OptionType::Int64Array => Type::Array(Arc::new(Type::Int64)),
            OptionType::Json => Type::Json,
            OptionType::ClassWeights => Type::Array(Arc::new(Type::Struct(Arc::new(vec![
                StructField::named("key", Type::String),
                StructField::named("value", Type::Float64),
            ])))),
            OptionType::ArimaOrder => Type::Struct(Arc::new(
                ["p", "d", "q"]
                    .map(|name| StructField::named(name, Type::Int64))
                    .into(),
            )),
            OptionType::StringPairArray => Type::Array(Arc::new(Type::Struct(Arc::new(vec![
                StructField::unnamed(Type::String),
                StructField::unnamed(Type::String),
            ])))),
        })
    }
}

/// An option that an [`OptionTarget`] declares.
#[derive(Clone, Copy)]
pub(crate) struct DdlOption {
    pub(crate) target: OptionTarget,
    pub(crate) name: &'static str,
    pub(crate) ty: OptionType,
    /// Whether BigQuery sets it before it analyzes the statement, with no name in scope, and
    /// reports a failure as `failed to set '<name>' in OPTIONS()`.
    pub(crate) is_set_before_analysis: bool,
}

impl DdlOption {
    /// What is wrong with `value`, whatever the other options are. The error calls the option
    /// `written` and the options it is set in `list`.
    pub(crate) fn value_error(&self, value: &Value, written: &str, list: &str) -> Option<String> {
        let elements = match value {
            Value::Array(elements) => &elements[..],
            _ => std::slice::from_ref(value),
        };
        if let OptionType::Name(names) | OptionType::NameArray(names) = self.ty {
            return elements.iter().find_map(|element| match element {
                Value::String(name) if !is_one_of(names, name) => Some(format!(
                    "'{name}' is not a valid value; failed to set '{written}' in {list}"
                )),
                _ => None,
            });
        }
        let holds_null = matches!(value, Value::Array(_)) && elements.contains(&Value::Null);
        let takes_null = self.name == "labels" || self.ty == OptionType::StringOrStringArray;
        (holds_null && !takes_null)
            .then(|| format!("NULL elements are not allowed; failed to set '{written}' in {list}"))
    }

    /// Why the option takes no value of type `ty` or not `value`, if it takes several types.
    /// `value` is `None` if it is not evaluated.
    pub(crate) fn type_error(&self, ty: &Type, value: Option<&Value>) -> Option<String> {
        let alternatives = match self.ty {
            OptionType::AnyOf(alternatives) => alternatives,
            OptionType::StringOrStringArray => {
                let element = match ty {
                    Type::Array(element) => element,
                    _ => ty,
                };
                let is_taken = *element == Type::String || value == Some(&Value::Null);
                return (!is_taken).then(|| format!("Expected STRING or ARRAY<STRING>; got {ty}"));
            }
            _ => return None,
        };
        let takes_arrays = (alternatives.iter()).any(|it| matches!(it, Alternative::Array(_)));
        match value {
            Some(Value::Null) => None,
            Some(Value::Array(elements)) if elements.is_empty() && takes_arrays => {
                Some(format!("Empty array is not allowed for {}", self.name))
            }
            _ => (!alternatives.iter().any(|it| it.takes(ty, value)))
                .then(|| format!("Unsupported polymorphic type {ty}")),
        }
    }
}

pub(crate) fn is_one_of(names: Names, name: &str) -> bool {
    let mut names = names.split_ascii_whitespace();
    names.any(|known| known.eq_ignore_case(name))
}

pub(crate) fn lookup(target: OptionTarget, name: &str) -> Option<DdlOption> {
    let (_, options, set_before_analysis) = target.definition();
    let (ty, name) = declared(options).find(|(_, declared)| declared.eq_ignore_case(name))?;
    Some(DdlOption {
        target,
        name,
        ty,
        is_set_before_analysis: target.is_set_before_analysis()
            || set_before_analysis.split(' ').any(|early| early == name),
    })
}

/// The option that `entry` sets before analysis, if `target` declares it as one that BigQuery
/// sets then.
pub(crate) fn set_before_analysis(target: OptionTarget, entry: &OptionsEntry) -> Option<DdlOption> {
    lookup(target, &entry.name.name).filter(|option| option.is_set_before_analysis)
}

fn declared(options: &[Options]) -> impl Iterator<Item = (OptionType, &'static str)> {
    let types = options.iter().copied().flatten();
    types.flat_map(|&(ty, names)| names.split(' ').map(move |name| (ty, name)))
}

/// The names of options, separated by spaces, under the type of their values.
type Options = &'static [(OptionType, &'static str)];

/// What an option may name, separated by spaces.
type Names = &'static str;

use OptionType as T;

const ROUNDING_MODES: Names = "ROUND_HALF_AWAY_FROM_ZERO ROUND_HALF_EVEN";

/// What most resources take.
const RESOURCE: Options = &[
    (T::Bool, "use_longest_match"),
    (T::String, "description friendly_name"),
    (T::StringPairArray, "labels tags"),
];

const TABLE: Options = &[
    (
        T::Bool,
        "asynchronous enable_change_history enable_fine_grained_mutations require_partition_filter",
    ),
    (T::Float64, "partition_expiration_days"),
    (T::Timestamp, "expiration_timestamp"),
    (T::Interval, "max_staleness"),
    (
        T::Name(ROUNDING_MODES),
        "default_rounding_mode rounding_mode",
    ),
    (T::Name("PARQUET"), "file_format"),
    (T::Name("ICEBERG"), "table_format"),
    (T::String, "kms_key_name storage_uri"),
    (T::StringArray, "data_policies"),
    (T::StringPairArray, "data_governance_tags"),
];

const CREATE_TABLE: Options = &[(T::Name("BIGLAKE NATIVE"), "managed_table_type")];

const SNAPSHOT_TABLE: Options = &[(T::Timestamp, "expiration_timestamp")];

const VIEW: Options = &[
    (T::Timestamp, "expiration_timestamp"),
    (T::String, "privacy_policy"),
];

const MODEL: Options = &[
    (T::Bool, "use_longest_match"),
    (T::Timestamp, "expiration_timestamp"),
    (
        T::String,
        "description friendly_name kms_key_name vertex_ai_model_id",
    ),
    (T::StringPairArray, "labels"),
];

const DISTANCE_TYPES: Names = "COSINE DOT_PRODUCT EUCLIDEAN";

const MODEL_TYPES: Names = "ARIMA ARIMA_PLUS ARIMA_PLUS_XREG AUTOENCODER AUTOML_CLASSIFIER \
     AUTOML_REGRESSOR BOOSTED_TREE_CLASSIFIER BOOSTED_TREE_REGRESSOR CONTRIBUTION_ANALYSIS \
     DNN_CLASSIFIER DNN_LINEAR_COMBINED_CLASSIFIER DNN_LINEAR_COMBINED_REGRESSOR DNN_REGRESSOR \
     KMEANS LINEAR_REG LOGISTIC_REG MATRIX_FACTORIZATION ONNX PCA RANDOM_FOREST_CLASSIFIER \
     RANDOM_FOREST_REGRESSOR TENSORFLOW TENSORFLOW_LITE TRANSFORM_ONLY XGBOOST";

const REMOTE_SERVICE_TYPES: Names = "CLOUD_AI_DOCUMENT_V1 CLOUD_AI_NATURAL_LANGUAGE_V1 \
     CLOUD_AI_SPEECH_TO_TEXT_V2 CLOUD_AI_TRANSLATE_V3 CLOUD_AI_VISION_V1";

const TUNING_OBJECTIVES: Names = "ACCURACY AVERAGE_RANK DAVIES_BOULDIN_INDEX EXPLAINED_VARIANCE \
     F1_SCORE LOG_LOSS MEAN_ABSOLUTE_ERROR MEAN_AVERAGE_PRECISION MEAN_SQUARED_ERROR \
     MEAN_SQUARED_LOG_ERROR MEDIAN_ABSOLUTE_ERROR NORMALIZED_DISCOUNTED_CUMULATIVE_GAIN PRECISION \
     R2_SCORE RECALL ROC_AUC";

const HOLIDAY_REGIONS: Names = "GLOBAL NA JAPAC EMEA LAC AE AR AT AU BE BR CA CH CL CN CO CZ DE DK \
     DZ EC EE EG ES FI FR GB GR HK HU ID IE IL IN IR IT JP KR LV MA MX MY NG NL NO NZ PE PH PK PL \
     PT RO RS RU SA SE SG SI SK TH TR TW UA US VE VN ZA";

/// What `CREATE MODEL` takes, whatever the type of the model.
const CREATE_MODEL: Options = &[
    (
        T::Bool,
        "adjust_step_changes approx_global_feature_contrib auto_arima auto_class_weights \
         calculate_p_values clean_spikes_and_dips decompose_time_series deploy_model \
         early_stop enable_global_explain fit_intercept include_drift scale_features \
         standardize_features warm_start",
    ),
    (
        T::Int64,
        "auto_arima_max_order auto_arima_min_order batch_size horizon max_batching_rows \
         max_iteration max_iterations max_parallel_trials \
         max_replica_count max_time_series_length max_tree_depth min_replica_count \
         min_time_series_length min_tree_child_weight num_clusters num_factors \
         num_parallel_tree num_principal_components num_trials \
         top_k_insights_by_apriori_support trend_smoothing_window_size",
    ),
    (
        T::Float64,
        "budget_hours colsample_bylevel colsample_bynode colsample_bytree \
         data_split_eval_fraction data_split_test_fraction dropout forecast_limit_lower_bound \
         forecast_limit_upper_bound l1_reg l1_reg_activation l2_reg learning_rate_multiplier \
         ls_init_learn_rate min_apriori_support min_rel_progress min_split_loss \
         pca_explained_variance_ratio subsample time_series_length_fraction \
         tweedie_variance_power wals_alpha",
    ),
    (T::Interval, "endpoint_idle_ttl"),
    (
        T::String,
        "accelerator_type activation_fn contribution_metric data_split_col document_processor \
         endpoint evaluation_task hugging_face_model_id hugging_face_token instance_weight_col \
         is_test_col item_col kmeans_init_col kms_key_name machine_type metric_col \
         model_garden_model_name model_path objective prompt_col rating_col \
         reservation_affinity_key speech_recognizer tf_version time_series_data_col \
         time_series_timestamp_col user_col vertex_ai_model_id xgboost_version",
    ),
    (T::Name("DART GBTREE"), "booster_type"),
    (
        T::Name("DUMMY_ENCODING LABEL_ENCODING ONE_HOT_ENCODING TARGET_ENCODING"),
        "category_encoding_method",
    ),
    (T::Name("FOREST TREE"), "dart_normalize_type"),
    (
        T::Name("AUTO_FREQUENCY DAILY HOURLY MONTHLY PER_MINUTE QUARTERLY WEEKLY YEARLY"),
        "data_frequency",
    ),
    (
        T::Name("AUTO_SPLIT CUSTOM NO_SPLIT RANDOM SEQ"),
        "data_split_method",
    ),
    (T::Name("EXPLICIT IMPLICIT"), "feedback_type"),
    (
        T::Name("GRID_SEARCH RANDOM_SEARCH VIZIER_DEFAULT"),
        "hparam_tuning_algorithm",
    ),
    (
        T::Name("CUSTOM KMEANS++ KMEANS_PLUS_PLUS RANDOM"),
        "kmeans_init_method",
    ),
    (T::Name("CONSTANT LINE_SEARCH"), "learn_rate_strategy"),
    (T::Name("VERTEX_AI"), "model_registry"),
    (
        T::Name("AUTO_STRATEGY BATCH_GRADIENT_DESCENT NORMAL_EQUATION"),
        "optimize_strategy",
    ),
    (T::Name("AUTO FULL RANDOMIZED"), "pca_solver"),
    (
        T::Name("NO_PRUNING PRUNE_REDUNDANT_INSIGHTS"),
        "pruning_method",
    ),
    (
        T::Name("ANY_RESERVATION NO_RESERVATION SPECIFIC_RESERVATION"),
        "reservation_affinity_type",
    ),
    (T::Name("APPROX AUTO EXACT HIST"), "tree_method"),
    (T::Name(REMOTE_SERVICE_TYPES), "remote_service_type"),
    (T::Name(DISTANCE_TYPES), "distance_type"),
    (T::Name(MODEL_TYPES), "model_type"),
    (T::Int64Array, "hidden_units"),
    (
        T::StringArray,
        "dimension_id_cols hierarchical_time_series_cols input_label_cols labels \
         reservation_affinity_values vertex_ai_model_version_aliases",
    ),
    (T::NameArray(TUNING_OBJECTIVES), "hparam_tuning_objectives"),
    (
        T::NameArray("AUTO DAILY HOURLY MONTHLY NO_SEASONALITY QUARTERLY WEEKLY YEARLY"),
        "seasonalities",
    ),
    (T::ClassWeights, "class_weights"),
    (T::ArimaOrder, "non_seasonal_order"),
    (
        T::AnyOf(&[
            Alternative::One(Kind::Name(HOLIDAY_REGIONS)),
            Alternative::Array(Kind::Name(HOLIDAY_REGIONS)),
        ]),
        "holiday_region",
    ),
    (
        T::AnyOf(&[
            Alternative::One(Kind::Number),
            Alternative::Array(Kind::NameAndNumber),
        ]),
        "learn_rate",
    ),
    (
        T::AnyOf(&[
            Alternative::One(Kind::String),
            Alternative::One(Kind::NameAndNumber),
        ]),
        "optimization_objective",
    ),
    (
        T::AnyOf(&[
            Alternative::One(Kind::String),
            Alternative::Array(Kind::TwoNames),
        ]),
        "optimizer",
    ),
    (
        T::AnyOf(&[
            Alternative::One(Kind::String),
            Alternative::Array(Kind::String),
        ]),
        "time_series_id_col",
    ),
];

const MATERIALIZED_VIEW: Options = &[
    (T::Bool, "enable_refresh"),
    (T::Float64, "refresh_interval_minutes"),
    (T::Timestamp, "expiration_timestamp"),
    (T::Interval, "max_staleness"),
    (T::String, "kms_key_name"),
];

const CREATE_MATERIALIZED_VIEW: Options = &[
    (T::Bool, "allow_non_incremental_definition"),
    (T::Int64, "replication_interval_seconds"),
];

const SCHEMA: Options = &[
    (T::Bool, "is_case_insensitive"),
    (T::Int64, "max_time_travel_hours"),
    (
        T::Float64,
        "default_partition_expiration_days default_table_expiration_days",
    ),
    (
        T::String,
        "default_kms_key_name failover_reservation location primary_replica replica_kms_key",
    ),
    (T::Name(ROUNDING_MODES), "default_rounding_mode"),
    (T::Name("LOGICAL PHYSICAL"), "storage_billing_model"),
];

const EXTERNAL_SCHEMA: Options = &[(T::String, "external_source location")];

const UNDROP_SCHEMA: Options = &[(T::Bool, "use_longest_match"), (T::String, "location")];

/// What a function and a table function take, most of it for a function in Python.
const ROUTINE: Options = &[
    (T::Float64, "container_cpu"),
    (T::String, "container_memory entry_point runtime_version"),
    (T::StringArray, "packages"),
    (T::StringOrStringArray, "library"),
];

const STORED_ROUTINE: Options = &[(T::String, "description")];

const FUNCTION: Options = &[(T::Int64, "container_request_concurrency max_batching_rows")];

const STORED_FUNCTION: &[Options] = &[
    ROUTINE,
    STORED_ROUTINE,
    FUNCTION,
    &[
        (T::String, "container_image endpoint"),
        (T::Name("DATA_MASKING"), "data_governance_type"),
        // A function takes no engine.
        (T::Name(""), "engine"),
        (T::StringPairArray, "user_defined_context"),
    ],
];

const PROCEDURE: Options = &[
    (T::Bool, "strict_mode"),
    (
        T::String,
        "container_image description main_class main_file_uri runtime_version",
    ),
    (T::Name("SPARK"), "engine"),
    (
        T::StringArray,
        "archive_uris file_uris jar_uris py_file_uris",
    ),
    (T::StringPairArray, "properties"),
];

const MATCH_RECOGNIZE: Options = &[(T::Bool, "use_longest_match")];

const SEARCH_INDEX: Options = &[
    (T::String, "analyzer_options"),
    (
        T::Name("LOG_ANALYZER NO_OP_ANALYZER PATTERN_ANALYZER"),
        "analyzer",
    ),
    (
        T::Name("COLUMN GLOBAL"),
        "default_index_column_granularity index_granularity",
    ),
    (
        T::NameArray(
            "ARRAY BIGNUMERIC BOOL BYTES DATE DATETIME FLOAT64 GEOGRAPHY INT64 INTERVAL JSON \
             NUMERIC RANGE STRING STRUCT TIME TIMESTAMP",
        ),
        "data_types",
    ),
];

/// BigQuery ignores the option on a column of a vector or an AI index.
const INDEX_COLUMN: Options = &[(T::Bool, "use_longest_match")];

const VECTOR_INDEX: Options = &[
    (T::Name(DISTANCE_TYPES), "distance_type"),
    (T::Name("IVF TREE_AH"), "index_type"),
    (T::String, "ivf_options tree_ah_options"),
];

const EXPORT_DATA: Options = &[
    (
        T::Bool,
        "auto_create_column_families header overwrite truncate use_avro_logical_types",
    ),
    (T::Name("DEFLATE GZIP NONE SNAPPY ZSTD"), "compression"),
    (
        T::Name("ALLOYDB AVRO CLOUD_BIGTABLE CLOUD_PUBSUB CLOUD_SPANNER CSV JSON PARQUET"),
        "format",
    ),
    (
        T::String,
        "alloydb_options bigtable_options field_delimiter pubsub_options spanner_options uri",
    ),
];

const EXPORT_MODEL: Options = &[
    (T::Int64, "trial_id"),
    (T::Name("ML_TF_SAVED_MODEL ML_XGBOOST_BOOSTER"), "format"),
    (T::String, "uri"),
];

pub(crate) const FILE_FORMATS: Names = "AVRO CLOUD_BIGTABLE CSV DATASTORE_BACKUP DELTA_LAKE \
     GOOGLE_SHEETS ICEBERG JSON NEWLINE_DELIMITED_JSON ORC PARQUET";

/// How `CREATE EXTERNAL TABLE` and `LOAD DATA` read files.
const FILES: Options = &[
    (
        T::Bool,
        "allow_jagged_rows allow_quoted_newlines enable_list_inference enable_logical_types \
         enum_as_string ignore_unknown_values preserve_ascii_control_characters",
    ),
    (T::Int64, "max_bad_records skip_leading_rows"),
    (
        T::String,
        "date_format datetime_format field_delimiter hive_partition_uri_prefix null_marker quote \
         reference_file_schema_uri sheet_range time_format time_zone timestamp_format",
    ),
    (T::Name("STRICT V1 V2"), "column_name_character_map"),
    (T::Name("GZIP"), "compression"),
    (
        T::Name(
            "ISO-8859-1 ISO_8859_1 UTF-16BE UTF-16LE UTF-32BE UTF-32LE UTF-8 UTF16BE UTF16LE \
             UTF32BE UTF32LE UTF8",
        ),
        "encoding",
    ),
    (T::Name(FILE_FORMATS), "format"),
    (T::Name("GEOJSON"), "json_extension"),
    (T::Name("NAME POSITION"), "source_column_match"),
    (T::StringArray, "null_markers projection_fields uris"),
    (
        T::NameArray("BIGNUMERIC NUMERIC STRING"),
        "decimal_target_types",
    ),
];

const EXTERNAL_TABLE: Options = &[
    (
        T::Bool,
        "require_hive_partition_filter require_partition_filter",
    ),
    (T::Timestamp, "expiration_timestamp"),
    (T::Interval, "max_staleness"),
    (
        T::Name("FILE_SYSTEM_MATCH NEW_LINE_DELIMITED_MANIFEST"),
        "file_set_spec_type",
    ),
    (T::Name("AUTOMATIC MANUAL"), "metadata_cache_mode"),
    (T::Name("DIRECTORY SIMPLE"), "object_metadata"),
    (T::String, "bigtable_options description"),
    (T::StringPairArray, "tags"),
];

const CONNECTION: Options = &[
    (T::Bool, "use_longest_match"),
    (T::String, "description friendly_name"),
];

const CREATE_CONNECTION: Options = &[(T::String, "connection_type")];

/// What a property graph, its labels and its properties take.
const PROPERTY_GRAPH: Options = &[
    (T::Bool, "use_longest_match"),
    (T::String, "description"),
    (T::StringArray, "synonyms"),
];

const RESERVATION: Options = &[
    (T::Bool, "ignore_idle_slots is_primary use_longest_match"),
    (
        T::Int64,
        "autoscale_max_slots max_slots scheduling_policy_concurrency scheduling_policy_max_slots \
         slot_capacity target_job_concurrency",
    ),
    (
        T::String,
        "failover_mode reservation_group scaling_mode secondary_location",
    ),
    (T::StringPairArray, "labels"),
];

const CREATE_RESERVATION: Options = &[(T::String, "edition")];

const RESERVATION_GROUP: Options = &[(T::Bool, "use_longest_match"), (T::String, "parent_group")];

const CAPACITY: Options = &[
    (T::Bool, "use_longest_match"),
    (T::String, "plan renewal_plan"),
];

const CREATE_CAPACITY: Options = &[(T::Int64, "slot_count"), (T::String, "edition")];

const ASSIGNMENT: Options = &[
    (T::Bool, "use_longest_match"),
    (
        T::Int64,
        "scheduling_policy_concurrency scheduling_policy_max_slots",
    ),
    (T::String, "priority"),
    (T::Json, "condition"),
];

const CREATE_ASSIGNMENT: Options = &[(T::String, "assignee job_type principal")];

const DATA_POLICY: Options = &[
    (T::Bool, "use_longest_match"),
    (T::String, "data_policy_type masking_expression"),
];

const BI_CAPACITY: Options = &[
    (T::Bool, "use_longest_match"),
    (T::Int64, "size_gb"),
    (T::StringArray, "preferred_tables"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_option_is_set_before_analysis_in_some_of_the_lists_that_declare_it() {
        for (name, target, is_early) in [
            ("description", OptionTarget::LoadDataTable, false),
            ("kms_key_name", OptionTarget::LoadDataTable, true),
            ("kms_key_name", OptionTarget::LoadDataColumn, false),
            ("kms_key_name", OptionTarget::Column, false),
            ("format", OptionTarget::LoadDataFromFiles, true),
            ("format", OptionTarget::LoadDataTable, false),
            ("format", OptionTarget::LoadDataColumn, false),
            ("expiration_timestamp", OptionTarget::Table, false),
            (
                "expiration_timestamp",
                OptionTarget::AlterTableSetOptions,
                true,
            ),
        ] {
            let option = lookup(target, name).unwrap();
            assert_eq!(option.is_set_before_analysis, is_early, "{target:?} {name}");
        }
    }

    /// Dry runs answered `Unknown option: <name>` to each of these, 2026-07-31 in
    /// `MATCH_RECOGNIZE`, 2026-09-17 in `CREATE EXTERNAL SCHEMA` and 2026-12-25 in the statements
    /// about reservations and data policies.
    #[test]
    fn a_list_does_not_declare_the_options_of_another() {
        for (target, names) in [
            (OptionTarget::Table, "privacy_policy location format"),
            (OptionTarget::View, "kms_key_name"),
            (OptionTarget::ViewColumn, "policy_tags"),
            (
                OptionTarget::MatchRecognize,
                "description labels friendly_name expiration_timestamp kms_key_name \
                 require_partition_filter enable_refresh max_staleness",
            ),
            (OptionTarget::ExportData, "uris description"),
            (OptionTarget::LoadDataFromFiles, "description"),
            (OptionTarget::Connection, "labels tags"),
            (OptionTarget::AlterConnection, "connection_type"),
            (
                OptionTarget::ExternalSchema,
                "default_kms_key_name default_partition_expiration_days default_rounding_mode \
                 default_table_expiration_days failover_reservation is_case_insensitive \
                 max_time_travel_hours primary_replica replica_kms_key storage_billing_model",
            ),
            (
                OptionTarget::AlterExternalSchema,
                "external_source location",
            ),
            (OptionTarget::UndropSchema, "description external_source"),
            (OptionTarget::CreateReservation, "description slot_count"),
            (OptionTarget::AlterReservation, "edition"),
            (OptionTarget::CreateReservationGroup, "labels edition"),
            (OptionTarget::AlterCapacity, "edition slot_count"),
            (OptionTarget::CreateAssignment, "labels edition"),
            (OptionTarget::AlterAssignment, "assignee job_type principal"),
            (OptionTarget::CreateDataPolicy, "condition description"),
            (OptionTarget::BiCapacity, "size plan"),
            (
                OptionTarget::TemporaryFunction,
                "container_image data_governance_type description engine",
            ),
        ] {
            for name in names.split_whitespace() {
                assert!(lookup(target, name).is_none(), "{target:?} {name}");
            }
        }
    }
}

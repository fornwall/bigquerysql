use crate::ascii::EqIgnoreCase as _;
use crate::resolved as r;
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
    ViewColumn,
    MaterializedView,
    AlterMaterializedView,
    AlterModel,
    Schema,
    Function,
    TableFunction,
    Procedure,
    MatchRecognize,
    SearchIndex,
    VectorIndex,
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
}

impl OptionTarget {
    /// The options that `ALTER ... SET OPTIONS` sets on an `object`.
    pub(crate) fn altered(object: r::AlterObject) -> Self {
        match object {
            r::AlterObject::Table => OptionTarget::AlterTableSetOptions,
            r::AlterObject::View => OptionTarget::View,
            r::AlterObject::MaterializedView => OptionTarget::AlterMaterializedView,
            r::AlterObject::Schema => OptionTarget::Schema,
            r::AlterObject::ExternalSchema => OptionTarget::AlterExternalSchema,
            r::AlterObject::Connection => OptionTarget::AlterConnection,
            r::AlterObject::Model => OptionTarget::AlterModel,
        }
    }

    fn options(self) -> [&'static [DdlOption]; 2] {
        match self {
            OptionTarget::Table
            | OptionTarget::Column
            | OptionTarget::TableConstraint
            | OptionTarget::AlterTableSetOptions => [&TABLE, &[]],
            OptionTarget::SnapshotTable => [&SNAPSHOT_TABLE, &[]],
            OptionTarget::ExternalTable | OptionTarget::ExternalTableColumn => {
                [&EXTERNAL_TABLE, &[]]
            }
            OptionTarget::View | OptionTarget::ViewColumn => [&VIEW, &[]],
            OptionTarget::MaterializedView => [&MATERIALIZED_VIEW, &CREATE_MATERIALIZED_VIEW],
            OptionTarget::AlterMaterializedView => [&MATERIALIZED_VIEW, &[]],
            OptionTarget::AlterModel => [&MODEL, &[]],
            OptionTarget::Schema => [&SCHEMA, &[]],
            OptionTarget::Function => [&FUNCTION, &[]],
            OptionTarget::TableFunction => [&TABLE_FUNCTION, &[]],
            OptionTarget::Procedure => [&PROCEDURE, &[]],
            OptionTarget::MatchRecognize => [&MATCH_RECOGNIZE, &[]],
            OptionTarget::SearchIndex => [&SEARCH_INDEX, &[]],
            OptionTarget::VectorIndex => [&VECTOR_INDEX, &[]],
            OptionTarget::ExportData => [&EXPORT_DATA, &[]],
            OptionTarget::ExportModel => [&EXPORT_MODEL, &[]],
            OptionTarget::LoadDataFromFiles => [&LOAD_DATA_FROM_FILES, &[]],
            OptionTarget::LoadDataTable | OptionTarget::LoadDataColumn => {
                [&TABLE, &LOAD_DATA_FROM_FILES]
            }
            OptionTarget::Connection => [&CONNECTION, &[]],
            OptionTarget::AlterConnection => [&ALTER_CONNECTION, &[]],
            OptionTarget::ExternalSchema => [&EXTERNAL_SCHEMA, &[]],
            OptionTarget::AlterExternalSchema => [&ALTER_EXTERNAL_SCHEMA, &[]],
            OptionTarget::UndropSchema => [&UNDROP_SCHEMA, &[]],
        }
    }

    /// What errors about the values in the list call it.
    pub(crate) const fn list_name(self) -> &'static str {
        match self {
            OptionTarget::Connection => "Create Connection OPTIONS",
            OptionTarget::AlterConnection => "Alter Connection OPTIONS",
            OptionTarget::Schema | OptionTarget::ExternalSchema => "schema OPTIONS",
            OptionTarget::AlterExternalSchema => "external schema OPTIONS",
            OptionTarget::UndropSchema => "UNDROP OPTIONS",
            OptionTarget::SnapshotTable => "snapshot table OPTIONS",
            OptionTarget::ExternalTable => "external table OPTIONS",
            OptionTarget::MaterializedView | OptionTarget::AlterMaterializedView => {
                "materialized view OPTIONS"
            }
            OptionTarget::AlterModel => "model OPTIONS",
            OptionTarget::Function => "function OPTIONS",
            OptionTarget::TableFunction => "table valued function OPTIONS",
            OptionTarget::Procedure => "procedure OPTIONS",
            OptionTarget::ExportData => "EXPORT DATA OPTIONS",
            OptionTarget::Column | OptionTarget::ViewColumn => "ALTER COLUMN options",
            _ => "table OPTIONS",
        }
    }

    pub(crate) fn allows_alter_array_operators(self) -> bool {
        matches!(
            self,
            OptionTarget::AlterTableSetOptions | OptionTarget::AlterMaterializedView
        )
    }

    pub(crate) fn unknown_name_error(self, name: &str) -> Option<String> {
        matches!(
            self,
            OptionTarget::VectorIndex | OptionTarget::ExportModel | OptionTarget::LoadDataFromFiles
        )
        .then(|| format!("unsupported option {name}"))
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
    StringArray,
    StringOrStringArray,
    StringPairArray,
}

impl OptionType {
    pub(crate) fn coercion_target(self) -> Option<Type> {
        Some(match self {
            OptionType::Bool => Type::Bool,
            OptionType::Int64 => Type::Int64,
            OptionType::Float64 => Type::Float64,
            OptionType::Timestamp => Type::Timestamp,
            OptionType::Interval => Type::Interval,
            OptionType::String => Type::String,
            OptionType::StringArray => Type::Array(Arc::new(Type::String)),
            OptionType::StringOrStringArray => return None,
            OptionType::StringPairArray => Type::Array(Arc::new(Type::Struct(Arc::new(vec![
                StructField::unnamed(Type::String),
                StructField::unnamed(Type::String),
            ])))),
        })
    }
}

/// An option BigQuery declares for a statement.
pub(crate) struct DdlOption {
    pub(crate) name: &'static str,
    pub(crate) ty: OptionType,
    failing_to_set_in: &'static [OptionTarget],
    pub(crate) allows_alter_array: bool,
}

const fn option(name: &'static str, ty: OptionType) -> DdlOption {
    DdlOption {
        name,
        ty,
        failing_to_set_in: &[],
        allows_alter_array: false,
    }
}

impl DdlOption {
    const fn failing_to_set_in(mut self, targets: &'static [OptionTarget]) -> Self {
        self.failing_to_set_in = targets;
        self
    }

    const fn allowing_alter_array(mut self) -> Self {
        self.allows_alter_array = true;
        self
    }

    /// Whether a value of the wrong type is reported as `failed to set '<name>' in OPTIONS()`.
    pub(crate) fn fails_to_set_in(&self, target: OptionTarget) -> bool {
        self.failing_to_set_in.contains(&target)
    }
}

pub(crate) fn lookup(target: OptionTarget, name: &str) -> Option<&'static DdlOption> {
    let [first, second] = target.options();
    first
        .iter()
        .chain(second)
        .find(|option| option.name.eq_ignore_case(name))
}

use OptionType as T;

static TABLE: [DdlOption; 20] = [
    option("asynchronous", T::Bool),
    option("data_governance_tags", T::StringPairArray),
    option("data_policies", T::StringArray),
    option("default_rounding_mode", T::String),
    option("description", T::String),
    option("enable_change_history", T::Bool),
    option("enable_fine_grained_mutations", T::Bool),
    option("expiration_timestamp", T::Timestamp)
        .failing_to_set_in(&[OptionTarget::AlterTableSetOptions]),
    option("file_format", T::String).failing_to_set_in(&[
        OptionTarget::Table,
        OptionTarget::AlterTableSetOptions,
        OptionTarget::LoadDataTable,
    ]),
    option("friendly_name", T::String),
    option("kms_key_name", T::String).failing_to_set_in(&[
        OptionTarget::Table,
        OptionTarget::AlterTableSetOptions,
        OptionTarget::LoadDataTable,
    ]),
    option("labels", T::StringPairArray),
    option("max_staleness", T::Interval),
    option("partition_expiration_days", T::Float64)
        .failing_to_set_in(&[OptionTarget::AlterTableSetOptions]),
    option("require_partition_filter", T::Bool),
    option("rounding_mode", T::String),
    option("storage_uri", T::String).failing_to_set_in(&[
        OptionTarget::Table,
        OptionTarget::AlterTableSetOptions,
        OptionTarget::LoadDataTable,
    ]),
    option("table_format", T::String).failing_to_set_in(&[
        OptionTarget::Table,
        OptionTarget::AlterTableSetOptions,
        OptionTarget::LoadDataTable,
    ]),
    option("tags", T::StringPairArray).allowing_alter_array(),
    option("use_longest_match", T::Bool),
];

static SNAPSHOT_TABLE: [DdlOption; 6] = [
    option("description", T::String),
    option("expiration_timestamp", T::Timestamp).failing_to_set_in(&[OptionTarget::SnapshotTable]),
    option("friendly_name", T::String),
    option("labels", T::StringPairArray),
    option("tags", T::StringPairArray),
    option("use_longest_match", T::Bool),
];

static VIEW: [DdlOption; 7] = [
    option("description", T::String),
    option("expiration_timestamp", T::Timestamp),
    option("friendly_name", T::String),
    option("labels", T::StringPairArray),
    option("privacy_policy", T::String),
    option("tags", T::StringPairArray),
    option("use_longest_match", T::Bool),
];

static MODEL: [DdlOption; 7] = [
    option("description", T::String),
    option("expiration_timestamp", T::Timestamp).failing_to_set_in(&[OptionTarget::AlterModel]),
    option("friendly_name", T::String),
    option("kms_key_name", T::String).failing_to_set_in(&[OptionTarget::AlterModel]),
    option("labels", T::StringPairArray),
    option("use_longest_match", T::Bool),
    option("vertex_ai_model_id", T::String),
];

static MATERIALIZED_VIEW: [DdlOption; 10] = [
    option("description", T::String),
    option("enable_refresh", T::Bool),
    option("expiration_timestamp", T::Timestamp)
        .failing_to_set_in(&[OptionTarget::AlterMaterializedView]),
    option("friendly_name", T::String),
    option("kms_key_name", T::String).failing_to_set_in(&[
        OptionTarget::MaterializedView,
        OptionTarget::AlterMaterializedView,
    ]),
    option("labels", T::StringPairArray),
    option("max_staleness", T::Interval),
    option("refresh_interval_minutes", T::Float64),
    option("tags", T::StringPairArray).allowing_alter_array(),
    option("use_longest_match", T::Bool),
];

static CREATE_MATERIALIZED_VIEW: [DdlOption; 2] = [
    option("allow_non_incremental_definition", T::Bool),
    option("replication_interval_seconds", T::Int64),
];

static SCHEMA: [DdlOption; 16] = [
    option("default_kms_key_name", T::String).failing_to_set_in(&[OptionTarget::Schema]),
    option("default_partition_expiration_days", T::Float64),
    option("default_rounding_mode", T::String),
    option("default_table_expiration_days", T::Float64),
    option("description", T::String),
    option("failover_reservation", T::String),
    option("friendly_name", T::String),
    option("is_case_insensitive", T::Bool),
    option("labels", T::StringPairArray),
    option("location", T::String).failing_to_set_in(&[OptionTarget::Schema]),
    option("max_time_travel_hours", T::Int64),
    option("primary_replica", T::String),
    option("replica_kms_key", T::String),
    option("storage_billing_model", T::String),
    option("tags", T::StringPairArray),
    option("use_longest_match", T::Bool),
];

static FUNCTION: [DdlOption; 3] = [
    option("data_governance_type", T::String),
    option("description", T::String),
    option("library", T::StringOrStringArray),
];

static TABLE_FUNCTION: [DdlOption; 1] = [option("description", T::String)];

static PROCEDURE: [DdlOption; 12] = [
    option("archive_uris", T::StringArray),
    option("container_image", T::String),
    option("description", T::String),
    option("engine", T::String),
    option("file_uris", T::StringArray),
    option("jar_uris", T::StringArray),
    option("main_class", T::String),
    option("main_file_uri", T::String),
    option("properties", T::StringPairArray),
    option("py_file_uris", T::StringArray),
    option("runtime_version", T::String),
    option("strict_mode", T::Bool).failing_to_set_in(&[OptionTarget::Procedure]),
];

static MATCH_RECOGNIZE: [DdlOption; 1] = [option("use_longest_match", T::Bool)];

static SEARCH_INDEX: [DdlOption; 3] = [
    option("analyzer", T::String),
    option("analyzer_options", T::String),
    option("data_types", T::StringArray),
];

static VECTOR_INDEX: [DdlOption; 4] = [
    option("distance_type", T::String).failing_to_set_in(&[OptionTarget::VectorIndex]),
    option("index_type", T::String).failing_to_set_in(&[OptionTarget::VectorIndex]),
    option("ivf_options", T::String).failing_to_set_in(&[OptionTarget::VectorIndex]),
    option("tree_ah_options", T::String).failing_to_set_in(&[OptionTarget::VectorIndex]),
];

static EXPORT_DATA: [DdlOption; 7] = [
    option("compression", T::String),
    option("field_delimiter", T::String),
    option("format", T::String),
    option("header", T::Bool),
    option("overwrite", T::Bool),
    option("uri", T::String).failing_to_set_in(&[OptionTarget::ExportData]),
    option("use_avro_logical_types", T::Bool),
];

static EXTERNAL_TABLE: [DdlOption; 40] = [
    option("allow_jagged_rows", T::Bool),
    option("allow_quoted_newlines", T::Bool),
    option("bigtable_options", T::String),
    option("column_name_character_map", T::String),
    option("compression", T::String),
    option("date_format", T::String),
    option("datetime_format", T::String),
    option("decimal_target_types", T::StringArray),
    option("description", T::String),
    option("enable_list_inference", T::Bool),
    option("enable_logical_types", T::Bool),
    option("encoding", T::String),
    option("enum_as_string", T::Bool),
    option("expiration_timestamp", T::Timestamp),
    option("field_delimiter", T::String),
    option("file_set_spec_type", T::String),
    option("format", T::String),
    option("hive_partition_uri_prefix", T::String),
    option("ignore_unknown_values", T::Bool),
    option("json_extension", T::String),
    option("max_bad_records", T::Int64),
    option("max_staleness", T::Interval),
    option("metadata_cache_mode", T::String),
    option("null_marker", T::String),
    option("null_markers", T::StringArray),
    option("object_metadata", T::String),
    option("preserve_ascii_control_characters", T::Bool),
    option("projection_fields", T::StringArray),
    option("quote", T::String),
    option("reference_file_schema_uri", T::String),
    option("require_hive_partition_filter", T::Bool),
    option("require_partition_filter", T::Bool),
    option("sheet_range", T::String),
    option("skip_leading_rows", T::Int64),
    option("source_column_match", T::String),
    option("tags", T::StringPairArray),
    option("time_format", T::String),
    option("time_zone", T::String),
    option("timestamp_format", T::String),
    option("uris", T::StringArray),
];

static EXPORT_MODEL: [DdlOption; 3] = [
    option("format", T::String).failing_to_set_in(&[OptionTarget::ExportModel]),
    option("trial_id", T::Int64).failing_to_set_in(&[OptionTarget::ExportModel]),
    option("uri", T::String).failing_to_set_in(&[OptionTarget::ExportModel]),
];

static LOAD_DATA_FROM_FILES: [DdlOption; 30] = [
    option("allow_jagged_rows", T::Bool).failing_to_set_in(&[OptionTarget::LoadDataFromFiles]),
    option("allow_quoted_newlines", T::Bool).failing_to_set_in(&[OptionTarget::LoadDataFromFiles]),
    option("column_name_character_map", T::String)
        .failing_to_set_in(&[OptionTarget::LoadDataFromFiles]),
    option("compression", T::String).failing_to_set_in(&[OptionTarget::LoadDataFromFiles]),
    option("date_format", T::String).failing_to_set_in(&[OptionTarget::LoadDataFromFiles]),
    option("datetime_format", T::String).failing_to_set_in(&[OptionTarget::LoadDataFromFiles]),
    option("decimal_target_types", T::StringArray)
        .failing_to_set_in(&[OptionTarget::LoadDataFromFiles]),
    option("enable_list_inference", T::Bool).failing_to_set_in(&[OptionTarget::LoadDataFromFiles]),
    option("enable_logical_types", T::Bool).failing_to_set_in(&[OptionTarget::LoadDataFromFiles]),
    option("encoding", T::String).failing_to_set_in(&[OptionTarget::LoadDataFromFiles]),
    option("enum_as_string", T::Bool).failing_to_set_in(&[OptionTarget::LoadDataFromFiles]),
    option("field_delimiter", T::String).failing_to_set_in(&[OptionTarget::LoadDataFromFiles]),
    option("format", T::String).failing_to_set_in(&[OptionTarget::LoadDataFromFiles]),
    option("hive_partition_uri_prefix", T::String)
        .failing_to_set_in(&[OptionTarget::LoadDataFromFiles]),
    option("ignore_unknown_values", T::Bool).failing_to_set_in(&[OptionTarget::LoadDataFromFiles]),
    option("json_extension", T::String).failing_to_set_in(&[OptionTarget::LoadDataFromFiles]),
    option("max_bad_records", T::Int64).failing_to_set_in(&[OptionTarget::LoadDataFromFiles]),
    option("null_marker", T::String).failing_to_set_in(&[OptionTarget::LoadDataFromFiles]),
    option("null_markers", T::StringArray).failing_to_set_in(&[OptionTarget::LoadDataFromFiles]),
    option("preserve_ascii_control_characters", T::Bool)
        .failing_to_set_in(&[OptionTarget::LoadDataFromFiles]),
    option("projection_fields", T::StringArray)
        .failing_to_set_in(&[OptionTarget::LoadDataFromFiles]),
    option("quote", T::String).failing_to_set_in(&[OptionTarget::LoadDataFromFiles]),
    option("reference_file_schema_uri", T::String)
        .failing_to_set_in(&[OptionTarget::LoadDataFromFiles]),
    option("sheet_range", T::String).failing_to_set_in(&[OptionTarget::LoadDataFromFiles]),
    option("skip_leading_rows", T::Int64).failing_to_set_in(&[OptionTarget::LoadDataFromFiles]),
    option("source_column_match", T::String).failing_to_set_in(&[OptionTarget::LoadDataFromFiles]),
    option("time_format", T::String).failing_to_set_in(&[OptionTarget::LoadDataFromFiles]),
    option("time_zone", T::String).failing_to_set_in(&[OptionTarget::LoadDataFromFiles]),
    option("timestamp_format", T::String).failing_to_set_in(&[OptionTarget::LoadDataFromFiles]),
    option("uris", T::StringArray).failing_to_set_in(&[OptionTarget::LoadDataFromFiles]),
];

static CONNECTION: [DdlOption; 4] = [
    option("connection_type", T::String),
    option("description", T::String),
    option("friendly_name", T::String),
    option("use_longest_match", T::Bool),
];

static ALTER_CONNECTION: [DdlOption; 3] = [
    option("description", T::String),
    option("friendly_name", T::String),
    option("use_longest_match", T::Bool),
];

static EXTERNAL_SCHEMA: [DdlOption; 7] = [
    option("description", T::String),
    option("external_source", T::String),
    option("friendly_name", T::String),
    option("labels", T::StringPairArray),
    option("location", T::String).failing_to_set_in(&[OptionTarget::ExternalSchema]),
    option("tags", T::StringPairArray),
    option("use_longest_match", T::Bool),
];

static ALTER_EXTERNAL_SCHEMA: [DdlOption; 5] = [
    option("description", T::String),
    option("friendly_name", T::String),
    option("labels", T::StringPairArray),
    option("tags", T::StringPairArray),
    option("use_longest_match", T::Bool),
];

static UNDROP_SCHEMA: [DdlOption; 2] = [
    option("location", T::String).failing_to_set_in(&[OptionTarget::UndropSchema]),
    option("use_longest_match", T::Bool),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{Column, SimpleCatalog, SimpleTable};

    fn catalog() -> SimpleCatalog {
        SimpleCatalog::new()
            .with_table(SimpleTable::new(
                "lcc_data",
                vec![Column::new("a", Type::Int64)],
            ))
            .with_table(SimpleTable::new(
                "sweep",
                vec![
                    Column::new("c_int64", Type::Int64),
                    Column::new("c_string", Type::String),
                    Column::new("c_arr_float64", Type::Array(Arc::new(Type::Float64))),
                ],
            ))
    }

    fn error_of(sql: &str) -> String {
        match crate::analyze(sql, &catalog()) {
            Ok(_) => "accepted outright".to_string(),
            Err(error) if is_a_procedure_step(sql, &error) => {
                format!("Query error: {error}")
            }
            Err(error) => error.to_string(),
        }
    }

    fn is_a_procedure_step(sql: &str, error: &crate::Error) -> bool {
        sql.starts_with("CREATE PROCEDURE")
            && error.analysis_kind() == Some(crate::AnalysisKind::ScriptStepRestriction)
    }

    /// A list of options and, for a value of the wrong type, the statement that was dry run with
    /// each of them, `{}` standing for the option.
    const MEASURED: [(&[DdlOption], OptionTarget, &str); 23] = [
        (
            &TABLE,
            OptionTarget::Table,
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS({})",
        ),
        (
            &SNAPSHOT_TABLE,
            OptionTarget::SnapshotTable,
            "CREATE SNAPSHOT TABLE sq_scratch.zz_snq_a CLONE sq_scratch.lcc_data OPTIONS({})",
        ),
        (
            &VIEW,
            OptionTarget::View,
            "CREATE VIEW sq_scratch.opt_probe_vzz OPTIONS({}) AS SELECT 1 AS a",
        ),
        (
            &VIEW,
            OptionTarget::ViewColumn,
            "CREATE VIEW sq_scratch.vcol_probe (a OPTIONS({})) AS SELECT 1 AS x",
        ),
        (
            &MODEL,
            OptionTarget::AlterModel,
            "ALTER MODEL IF EXISTS sq_scratch.opt_probe_m SET OPTIONS({})",
        ),
        (
            &MATERIALIZED_VIEW,
            OptionTarget::AlterMaterializedView,
            "ALTER MATERIALIZED VIEW IF EXISTS sq_scratch.no_such_mv SET OPTIONS({})",
        ),
        (
            &CREATE_MATERIALIZED_VIEW,
            OptionTarget::MaterializedView,
            "CREATE MATERIALIZED VIEW sq_scratch.opt_probe_mvzz OPTIONS({}) AS SELECT c_int64 \
             FROM sq_scratch.sweep",
        ),
        (
            &SCHEMA,
            OptionTarget::Schema,
            "CREATE SCHEMA sq_scratch_probe_zz OPTIONS({})",
        ),
        (
            &FUNCTION,
            OptionTarget::Function,
            "CREATE FUNCTION sq_scratch.f() RETURNS STRING OPTIONS({}) AS ('x')",
        ),
        (
            &TABLE_FUNCTION,
            OptionTarget::TableFunction,
            "CREATE TABLE FUNCTION sq_scratch.f() OPTIONS({}) AS (SELECT 1 AS a)",
        ),
        (
            &PROCEDURE,
            OptionTarget::Procedure,
            "CREATE PROCEDURE sq_scratch.zz_p() OPTIONS({}) BEGIN END",
        ),
        (
            &MATCH_RECOGNIZE,
            OptionTarget::MatchRecognize,
            "SELECT * FROM (SELECT 1 AS id) MATCH_RECOGNIZE(ORDER BY id MEASURES max(id) AS m \
             PATTERN (A) DEFINE A AS true OPTIONS({}))",
        ),
        (
            &SEARCH_INDEX,
            OptionTarget::SearchIndex,
            "CREATE SEARCH INDEX zz_si ON sq_scratch.sweep(c_string) OPTIONS({})",
        ),
        (
            &VECTOR_INDEX,
            OptionTarget::VectorIndex,
            "CREATE VECTOR INDEX zz_vi ON sq_scratch.sweep(c_arr_float64) OPTIONS(index_type = \
             'IVF', {})",
        ),
        (
            &EXPORT_DATA,
            OptionTarget::ExportData,
            "EXPORT DATA OPTIONS(uri='gs://sq-nope/x-*.csv', format='CSV', {}) AS SELECT 1 AS a",
        ),
        (
            &EXTERNAL_TABLE,
            OptionTarget::ExternalTable,
            "CREATE EXTERNAL TABLE ext_new (id INT64) OPTIONS(format='CSV', uris=['gs://b/x.csv'], \
             {})",
        ),
        (
            &EXPORT_MODEL,
            OptionTarget::ExportModel,
            "EXPORT MODEL sq_scratch.zz_no_such_model OPTIONS({})",
        ),
        (
            &LOAD_DATA_FROM_FILES,
            OptionTarget::LoadDataFromFiles,
            "LOAD DATA INTO sq_scratch.zz_load_target FROM \
             FILES(uris=['gs://cloud-samples-data/bigquery/us-states/us-states.csv'], \
             format='CSV', {})",
        ),
        (
            &CONNECTION,
            OptionTarget::Connection,
            "CREATE CONNECTION `us.zz_conn_probe` OPTIONS(connection_type = 'CLOUD_RESOURCE', {})",
        ),
        (
            &ALTER_CONNECTION,
            OptionTarget::AlterConnection,
            "ALTER CONNECTION IF EXISTS `us.zz_no_such_conn` SET OPTIONS({})",
        ),
        (
            &EXTERNAL_SCHEMA,
            OptionTarget::ExternalSchema,
            "CREATE EXTERNAL SCHEMA zz_ext_probe OPTIONS({})",
        ),
        (
            &ALTER_EXTERNAL_SCHEMA,
            OptionTarget::AlterExternalSchema,
            "ALTER EXTERNAL SCHEMA IF EXISTS zz_no_such_ext SET OPTIONS({})",
        ),
        (
            &UNDROP_SCHEMA,
            OptionTarget::UndropSchema,
            "UNDROP SCHEMA zz_no_such_ds OPTIONS({})",
        ),
    ];

    /// The statement an option was dry run with where it is not its list's.
    fn own_statement(target: OptionTarget, name: &str) -> Option<&'static str> {
        Some(match (target, name) {
            (OptionTarget::AlterMaterializedView, "description") => {
                "CREATE MATERIALIZED VIEW sq_scratch.opt_probe_mvzz OPTIONS({}) AS SELECT c_int64 \
                 FROM sq_scratch.sweep"
            }
            (OptionTarget::Function, "data_governance_type") => {
                "CREATE FUNCTION sq_scratch.f(x STRING) RETURNS STRING OPTIONS({}) AS (x)"
            }
            (OptionTarget::VectorIndex, "index_type") => {
                "CREATE VECTOR INDEX zz_vi ON sq_scratch.sweep(c_arr_float64) OPTIONS({})"
            }
            (OptionTarget::ExportData, "format") => {
                "EXPORT DATA OPTIONS(uri='gs://sq-nope/x-*.csv', {}) AS SELECT 1 AS a"
            }
            (OptionTarget::ExportData, "uri") => {
                "EXPORT DATA OPTIONS({}, format='CSV') AS SELECT 1 AS a"
            }
            (
                OptionTarget::ExternalTable,
                "compression" | "format" | "ignore_unknown_values" | "max_bad_records" | "uris",
            ) => "CREATE EXTERNAL TABLE sq_scratch.ext_types (id INT64) OPTIONS({})",
            (OptionTarget::LoadDataFromFiles, "format") => {
                "LOAD DATA INTO sq_scratch.zz_load_target FROM \
                 FILES(uris=['gs://cloud-samples-data/bigquery/us-states/us-states.csv'], {})"
            }
            (OptionTarget::LoadDataFromFiles, "uris") => {
                "LOAD DATA INTO sq_scratch.zz_load_target FROM FILES({}, format='CSV')"
            }
            (OptionTarget::Connection, "connection_type") => {
                "CREATE CONNECTION `us.zz_conn_probe` OPTIONS({})"
            }
            _ => return None,
        })
    }

    /// A value of another type than the option's, and its type.
    fn mistyped_value(
        option: &DdlOption,
        target: OptionTarget,
        has_own_statement: bool,
    ) -> (&'static str, &'static str) {
        match (target, option.name, option.ty) {
            (OptionTarget::ExternalTable, ..) if !has_own_statement => ("b'x'", "BYTES"),
            (OptionTarget::ExternalTable, _, T::Int64) => ("'five'", "STRING"),
            (OptionTarget::LoadDataFromFiles, "uris", _) => (
                "'gs://cloud-samples-data/bigquery/us-states/us-states.csv'",
                "STRING",
            ),
            (OptionTarget::AlterMaterializedView, "enable_refresh" | "max_staleness", _)
            | (_, _, T::Int64 | T::Float64) => ("'x'", "STRING"),
            _ => ("1", "INT64"),
        }
    }

    #[test]
    fn a_value_of_the_wrong_type_gets_the_error_of_a_dry_run() {
        for (options, target, statement) in MEASURED {
            for option in options {
                let name = option.name;
                let own = own_statement(target, name);
                let (value, found) = mistyped_value(option, target, own.is_some());
                let equals = match target {
                    OptionTarget::Procedure
                    | OptionTarget::ExportData
                    | OptionTarget::ExternalTable
                    | OptionTarget::ExportModel
                    | OptionTarget::LoadDataFromFiles => "=",
                    _ => " = ",
                };
                let statement = own.unwrap_or(statement);
                let at = statement.find("{}").unwrap() + name.len() + equals.len() + 1;
                let sql = statement.replace("{}", &format!("{name}{equals}{value}"));
                let error = match option.ty.coercion_target() {
                    None => format!(
                        "Expected STRING or ARRAY<STRING>; got {found}; failed to set '{name}' \
                         in function OPTIONS"
                    ),
                    Some(expected) if option.fails_to_set_in(target) => format!(
                        "Expected type {expected}; found {found}; failed to set '{name}' in \
                         OPTIONS() at [1:{at}]"
                    ),
                    Some(expected) => {
                        let step = if target == OptionTarget::Procedure {
                            "Query error: "
                        } else {
                            ""
                        };
                        format!(
                            "{step}Option {name} value has type {found} which cannot be coerced \
                             to expected type {expected} at [1:{at}]"
                        )
                    }
                };
                assert_eq!(error_of(&sql), error, "{sql}");
            }
        }
    }

    #[test]
    fn option_names_are_sorted_lower_case_and_unique() {
        for (options, target, _) in MEASURED {
            assert!(
                options.is_sorted_by(|a, b| a.name < b.name),
                "{target:?} is out of order or repeats a name"
            );
            for option in options {
                assert_eq!(option.name, option.name.to_ascii_lowercase());
            }
        }
    }

    #[test]
    fn an_option_fails_to_set_only_in_lists_that_declare_it() {
        for (options, ..) in MEASURED {
            for option in options {
                for &target in option.failing_to_set_in {
                    assert!(std::ptr::eq(lookup(target, option.name).unwrap(), option));
                }
            }
        }
    }

    #[test]
    fn an_option_name_is_found_in_any_case() {
        assert!(lookup(OptionTarget::Table, "DESCRIPTION").is_some());
        assert!(lookup(OptionTarget::MatchRecognize, "USE_LONGEST_MATCH").is_some());
    }

    /// Dry runs answered `Unknown option: <name>` to each of these, 2026-07-31 in
    /// `MATCH_RECOGNIZE` and 2026-09-17 in `CREATE EXTERNAL SCHEMA`.
    #[test]
    fn a_list_does_not_declare_the_options_of_another() {
        for (target, names) in [
            (OptionTarget::Table, "privacy_policy location"),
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
        ] {
            for name in names.split_whitespace() {
                assert!(lookup(target, name).is_none(), "{target:?} {name}");
            }
        }
    }

    #[test]
    fn a_load_data_table_or_column_list_declares_the_table_and_the_from_files_options() {
        for target in [OptionTarget::LoadDataTable, OptionTarget::LoadDataColumn] {
            for option in &LOAD_DATA_FROM_FILES {
                assert!(lookup(OptionTarget::Table, option.name).is_none());
                assert!(!lookup(target, option.name).unwrap().fails_to_set_in(target));
            }
        }
        for (name, target, fails_to_set) in [
            ("description", OptionTarget::LoadDataTable, false),
            ("description", OptionTarget::LoadDataColumn, false),
            ("kms_key_name", OptionTarget::LoadDataTable, true),
            ("kms_key_name", OptionTarget::LoadDataColumn, false),
            ("kms_key_name", OptionTarget::Column, false),
            (
                "expiration_timestamp",
                OptionTarget::AlterTableSetOptions,
                true,
            ),
        ] {
            assert_eq!(
                lookup(target, name).unwrap().fails_to_set_in(target),
                fails_to_set,
                "{target:?} {name}"
            );
        }
    }

    #[test]
    fn a_load_data_table_option_list_types_every_from_files_name_and_then_rejects_it() {
        const WELL_TYPED: [&str; LOAD_DATA_FROM_FILES.len()] = [
            "allow_jagged_rows = true",
            "allow_quoted_newlines = true",
            "column_name_character_map = 'STRICT'",
            "compression = 'GZIP'",
            "date_format = 'YYYY-MM-DD'",
            "datetime_format = 'YYYY-MM-DD HH24:MI:SS'",
            "decimal_target_types = ['NUMERIC']",
            "enable_list_inference = true",
            "enable_logical_types = true",
            "encoding = 'UTF-8'",
            "enum_as_string = true",
            "field_delimiter = ','",
            "format = 'CSV'",
            "hive_partition_uri_prefix = 'gs://b/x'",
            "ignore_unknown_values = true",
            "json_extension = 'GEOJSON'",
            "max_bad_records = 1",
            "null_marker = ''",
            "null_markers = ['']",
            "preserve_ascii_control_characters = true",
            "projection_fields = ['a']",
            "quote = '\"'",
            "reference_file_schema_uri = 'gs://b/x'",
            "sheet_range = 'A1:B2'",
            "skip_leading_rows = 1",
            "source_column_match = 'POSITION'",
            "time_format = 'HH24:MI:SS'",
            "time_zone = 'UTC'",
            "timestamp_format = 'YYYY-MM-DD HH24:MI:SS'",
            "uris = ['gs://b/x']",
        ];
        let load = |list: &str| {
            error_of(&format!(
                "LOAD DATA INTO sq_scratch.zz_load_target OPTIONS ({list}) FROM FILES (uris = \
                 ['gs://cloud-samples-data/bigquery/us-states/us-states.csv'], format = 'CSV')"
            ))
        };
        for (option, well_typed) in LOAD_DATA_FROM_FILES.iter().zip(WELL_TYPED) {
            let name = option.name;
            assert!(well_typed.starts_with(&format!("{name} = ")));
            assert_eq!(
                load(well_typed),
                format!("Unsupported option '{name}' in table OPTIONS"),
                "dry run 2026-10-21 against bigquerytest-503519: OPTIONS ({well_typed})",
            );
            assert_eq!(
                load(&format!("{name} = DATE '2020-01-01'")),
                format!(
                    "Option {name} value has type DATE which cannot be coerced to expected type \
                     {} at [1:{}]",
                    option.ty.coercion_target().unwrap(),
                    54 + name.len()
                ),
                "dry run 2026-10-21 against bigquerytest-503519: every FROM FILES name is typed \
                 at the table list with the type its own list gives it",
            );
        }
    }
}

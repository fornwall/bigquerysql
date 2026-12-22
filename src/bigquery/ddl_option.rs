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

    /// What errors about its values call the list, the options it declares, and those of them that
    /// report a value of the wrong type as `failed to set '<name>' in OPTIONS()`.
    const fn definition(self) -> (&'static str, &'static [Options], &'static str) {
        use OptionTarget as O;
        const STORED: &str = "file_format kms_key_name storage_uri table_format";
        match self {
            O::Table => ("table OPTIONS", &[RESOURCE, TABLE], STORED),
            O::AlterTableSetOptions => (
                "table OPTIONS",
                &[RESOURCE, TABLE],
                "expiration_timestamp file_format kms_key_name partition_expiration_days \
                 storage_uri table_format",
            ),
            O::LoadDataTable => ("table OPTIONS", &[RESOURCE, TABLE, FILES], STORED),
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
            O::Schema => (
                "schema OPTIONS",
                &[RESOURCE, SCHEMA],
                "default_kms_key_name location",
            ),
            O::ExternalSchema => ("schema OPTIONS", &[RESOURCE, EXTERNAL_SCHEMA], "location"),
            O::AlterExternalSchema => ("external schema OPTIONS", &[RESOURCE], ""),
            O::UndropSchema => ("UNDROP OPTIONS", &[UNDROP_SCHEMA], "location"),
            O::Function => ("function OPTIONS", &[FUNCTION], ""),
            O::TableFunction => ("table valued function OPTIONS", &[TABLE_FUNCTION], ""),
            O::Procedure => ("procedure OPTIONS", &[PROCEDURE], "strict_mode"),
            O::MatchRecognize => ("table OPTIONS", &[MATCH_RECOGNIZE], ""),
            O::SearchIndex => ("table OPTIONS", &[SEARCH_INDEX], ""),
            O::VectorIndex => ("table OPTIONS", &[VECTOR_INDEX], ""),
            O::ExportData => ("EXPORT DATA OPTIONS", &[EXPORT_DATA], "uri"),
            O::ExportModel => ("table OPTIONS", &[EXPORT_MODEL], ""),
            O::LoadDataFromFiles => ("table OPTIONS", &[FILES], ""),
            O::Connection => (
                "Create Connection OPTIONS",
                &[CONNECTION, CREATE_CONNECTION],
                "",
            ),
            O::AlterConnection => ("Alter Connection OPTIONS", &[CONNECTION], ""),
        }
    }

    /// What errors about the values in the list call it.
    pub(crate) const fn list_name(self) -> &'static str {
        self.definition().0
    }

    /// Whether BigQuery sets every option of the list before it analyzes the statement, and so
    /// reports an unknown name without its position.
    pub(crate) const fn is_set_before_analysis(self) -> bool {
        matches!(
            self,
            OptionTarget::VectorIndex | OptionTarget::ExportModel | OptionTarget::LoadDataFromFiles
        )
    }

    /// Whether the list takes `+=` and `-=` for the option `name`.
    pub(crate) fn allows_alter_array_operators(self, name: &str) -> bool {
        matches!(
            self,
            OptionTarget::AlterTableSetOptions | OptionTarget::AlterMaterializedView
        ) && name.eq_ignore_case("tags")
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

/// An option that an [`OptionTarget`] declares.
pub(crate) struct DdlOption {
    pub(crate) name: &'static str,
    pub(crate) ty: OptionType,
    /// Whether a value of the wrong type is reported as `failed to set '<name>' in OPTIONS()`.
    pub(crate) fails_to_set: bool,
}

pub(crate) fn lookup(target: OptionTarget, name: &str) -> Option<DdlOption> {
    let (_, options, failing_to_set) = target.definition();
    let (ty, name) = declared(options).find(|(_, declared)| declared.eq_ignore_case(name))?;
    Some(DdlOption {
        name,
        ty,
        fails_to_set: target.is_set_before_analysis()
            || failing_to_set.split(' ').any(|failing| failing == name),
    })
}

fn declared(options: &[Options]) -> impl Iterator<Item = (OptionType, &'static str)> {
    let types = options.iter().copied().flatten();
    types.flat_map(|&(ty, names)| names.split(' ').map(move |name| (ty, name)))
}

/// The names of options, separated by spaces, under the type of their values.
type Options = &'static [(OptionType, &'static str)];

use OptionType as T;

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
        T::String,
        "default_rounding_mode file_format kms_key_name rounding_mode storage_uri table_format",
    ),
    (T::StringArray, "data_policies"),
    (T::StringPairArray, "data_governance_tags"),
];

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
        "default_kms_key_name default_rounding_mode failover_reservation location primary_replica \
         replica_kms_key storage_billing_model",
    ),
];

const EXTERNAL_SCHEMA: Options = &[(T::String, "external_source location")];

const UNDROP_SCHEMA: Options = &[(T::Bool, "use_longest_match"), (T::String, "location")];

const FUNCTION: Options = &[
    (T::String, "data_governance_type description"),
    (T::StringOrStringArray, "library"),
];

const TABLE_FUNCTION: Options = &[(T::String, "description")];

const PROCEDURE: Options = &[
    (T::Bool, "strict_mode"),
    (
        T::String,
        "container_image description engine main_class main_file_uri runtime_version",
    ),
    (
        T::StringArray,
        "archive_uris file_uris jar_uris py_file_uris",
    ),
    (T::StringPairArray, "properties"),
];

const MATCH_RECOGNIZE: Options = &[(T::Bool, "use_longest_match")];

const SEARCH_INDEX: Options = &[
    (T::String, "analyzer analyzer_options"),
    (T::StringArray, "data_types"),
];

const VECTOR_INDEX: Options = &[(
    T::String,
    "distance_type index_type ivf_options tree_ah_options",
)];

const EXPORT_DATA: Options = &[
    (T::Bool, "header overwrite use_avro_logical_types"),
    (T::String, "compression field_delimiter format uri"),
];

const EXPORT_MODEL: Options = &[(T::Int64, "trial_id"), (T::String, "format uri")];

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
        "column_name_character_map compression date_format datetime_format encoding \
         field_delimiter format hive_partition_uri_prefix json_extension null_marker quote \
         reference_file_schema_uri sheet_range source_column_match time_format time_zone \
         timestamp_format",
    ),
    (
        T::StringArray,
        "decimal_target_types null_markers projection_fields uris",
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
        T::String,
        "bigtable_options description file_set_spec_type metadata_cache_mode object_metadata",
    ),
    (T::StringPairArray, "tags"),
];

const CONNECTION: Options = &[
    (T::Bool, "use_longest_match"),
    (T::String, "description friendly_name"),
];

const CREATE_CONNECTION: Options = &[(T::String, "connection_type")];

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
            Err(error) if is_procedure_step(sql, &error) => {
                format!("Query error: {error}")
            }
            Err(error) => error.to_string(),
        }
    }

    fn is_procedure_step(sql: &str, error: &crate::Error) -> bool {
        sql.starts_with("CREATE PROCEDURE")
            && error.analysis_kind() == Some(crate::AnalysisKind::ScriptStepRestriction)
    }

    /// The statement that was dry run with a value of the wrong type for each option of a list, `{}`
    /// standing for the option.
    const MEASURED: [(OptionTarget, &str); 23] = [
        (
            OptionTarget::Table,
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS({})",
        ),
        (
            OptionTarget::SnapshotTable,
            "CREATE SNAPSHOT TABLE sq_scratch.zz_snq_a CLONE sq_scratch.lcc_data OPTIONS({})",
        ),
        (
            OptionTarget::View,
            "CREATE VIEW sq_scratch.opt_probe_vzz OPTIONS({}) AS SELECT 1 AS a",
        ),
        (
            OptionTarget::ViewColumn,
            "CREATE VIEW sq_scratch.vcol_probe (a OPTIONS({})) AS SELECT 1 AS x",
        ),
        (
            OptionTarget::AlterModel,
            "ALTER MODEL IF EXISTS sq_scratch.opt_probe_m SET OPTIONS({})",
        ),
        (
            OptionTarget::AlterMaterializedView,
            "ALTER MATERIALIZED VIEW IF EXISTS sq_scratch.no_such_mv SET OPTIONS({})",
        ),
        (
            OptionTarget::MaterializedView,
            "CREATE MATERIALIZED VIEW sq_scratch.opt_probe_mvzz OPTIONS({}) AS SELECT c_int64 \
             FROM sq_scratch.sweep",
        ),
        (
            OptionTarget::Schema,
            "CREATE SCHEMA sq_scratch_probe_zz OPTIONS({})",
        ),
        (
            OptionTarget::Function,
            "CREATE FUNCTION sq_scratch.f() RETURNS STRING OPTIONS({}) AS ('x')",
        ),
        (
            OptionTarget::TableFunction,
            "CREATE TABLE FUNCTION sq_scratch.f() OPTIONS({}) AS (SELECT 1 AS a)",
        ),
        (
            OptionTarget::Procedure,
            "CREATE PROCEDURE sq_scratch.zz_p() OPTIONS({}) BEGIN END",
        ),
        (
            OptionTarget::MatchRecognize,
            "SELECT * FROM (SELECT 1 AS id) MATCH_RECOGNIZE(ORDER BY id MEASURES max(id) AS m \
             PATTERN (A) DEFINE A AS true OPTIONS({}))",
        ),
        (
            OptionTarget::SearchIndex,
            "CREATE SEARCH INDEX zz_si ON sq_scratch.sweep(c_string) OPTIONS({})",
        ),
        (
            OptionTarget::VectorIndex,
            "CREATE VECTOR INDEX zz_vi ON sq_scratch.sweep(c_arr_float64) OPTIONS(index_type = \
             'IVF', {})",
        ),
        (
            OptionTarget::ExportData,
            "EXPORT DATA OPTIONS(uri='gs://sq-nope/x-*.csv', format='CSV', {}) AS SELECT 1 AS a",
        ),
        (
            OptionTarget::ExternalTable,
            "CREATE EXTERNAL TABLE ext_new (id INT64) OPTIONS(format='CSV', uris=['gs://b/x.csv'], \
             {})",
        ),
        (
            OptionTarget::ExportModel,
            "EXPORT MODEL sq_scratch.zz_no_such_model OPTIONS({})",
        ),
        (
            OptionTarget::LoadDataFromFiles,
            "LOAD DATA INTO sq_scratch.zz_load_target FROM \
             FILES(uris=['gs://cloud-samples-data/bigquery/us-states/us-states.csv'], \
             format='CSV', {})",
        ),
        (
            OptionTarget::Connection,
            "CREATE CONNECTION `us.zz_conn_probe` OPTIONS(connection_type = 'CLOUD_RESOURCE', {})",
        ),
        (
            OptionTarget::AlterConnection,
            "ALTER CONNECTION IF EXISTS `us.zz_no_such_conn` SET OPTIONS({})",
        ),
        (
            OptionTarget::ExternalSchema,
            "CREATE EXTERNAL SCHEMA zz_ext_probe OPTIONS({})",
        ),
        (
            OptionTarget::AlterExternalSchema,
            "ALTER EXTERNAL SCHEMA IF EXISTS zz_no_such_ext SET OPTIONS({})",
        ),
        (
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
        for (target, statement) in MEASURED {
            for (_, name) in declared(target.definition().1) {
                if target == OptionTarget::MaterializedView
                    && lookup(OptionTarget::AlterMaterializedView, name).is_some()
                {
                    continue;
                }
                let option = lookup(target, name).unwrap();
                let own = own_statement(target, name);
                let (value, found) = mistyped_value(&option, target, own.is_some());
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
                    Some(expected) if option.fails_to_set => format!(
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
    fn option_names_are_lower_case_and_declared_once() {
        for (target, _) in MEASURED {
            let (_, options, failing_to_set) = target.definition();
            let mut names: Vec<_> = declared(options).map(|(_, name)| name).collect();
            assert!(names.iter().all(|name| *name == name.to_ascii_lowercase()));
            let mut failing = failing_to_set.split_whitespace();
            assert!(failing.all(|name| names.contains(&name)), "{target:?}");
            let count = names.len();
            names.sort_unstable();
            names.dedup();
            assert_eq!(names.len(), count, "{target:?} repeats a name");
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
        ] {
            for name in names.split_whitespace() {
                assert!(lookup(target, name).is_none(), "{target:?} {name}");
            }
        }
    }

    #[test]
    fn an_option_fails_to_set_in_some_of_the_lists_that_declare_it() {
        for (name, target, fails_to_set) in [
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
            assert_eq!(option.fails_to_set, fails_to_set, "{target:?} {name}");
        }
    }

    #[test]
    fn a_load_data_table_option_list_types_every_from_files_name_and_then_rejects_it() {
        const WELL_TYPED: [&str; 30] = [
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
        assert_eq!(declared(&[FILES]).count(), WELL_TYPED.len());
        for well_typed in WELL_TYPED {
            let (name, _) = well_typed.split_once(" = ").unwrap();
            let option = lookup(OptionTarget::LoadDataFromFiles, name).unwrap();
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

use crate::ascii::EqIgnoreCase as _;
use crate::types::{StructField, Type};
use std::sync::Arc;

macro_rules! failed_to_set_at {
    () => {
        &[]
    };
    (alter_array) => {
        &[]
    };
    ($($site:ident),+) => {
        &[$(OptionSite::$site),+]
    };
}

macro_rules! allow_alter_array {
    (alter_array) => {
        true
    };
    ($($site:ident),*) => {
        false
    };
}

macro_rules! ddl_options {
    (
        $($scope:ident {
            $($name:ident: $ty:ident $([$($flag:tt)*])? => $probe:literal -> $reply:literal;)*
        })*
    ) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub(crate) enum OptionScope {
            $($scope,)*
        }

        impl OptionScope {
            #[cfg(test)]
            const ALL: &'static [OptionScope] = &[$(OptionScope::$scope,)*];
        }

        pub(crate) fn options(scope: OptionScope) -> &'static [DdlOption] {
            match scope {
                $(OptionScope::$scope => {
                    const ROWS: &[DdlOption] = &[$(DdlOption {
                        name: stringify!($name),
                        ty: OptionType::$ty,
                        failed_to_set_at: failed_to_set_at!($($($flag)*)?),
                        allow_alter_array: allow_alter_array!($($($flag)*)?),
                        #[cfg(test)]
                        probe: $probe,
                        #[cfg(test)]
                        reply: $reply,
                    },)*];
                    ROWS
                })*
            }
        }
    };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OptionSite {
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

impl OptionSite {
    pub(crate) fn scopes(self) -> &'static [OptionScope] {
        match self {
            OptionSite::Table
            | OptionSite::Column
            | OptionSite::TableConstraint
            | OptionSite::AlterTableSetOptions => &[OptionScope::TableStatement],
            OptionSite::SnapshotTable => &[OptionScope::SnapshotTable],
            OptionSite::ExternalTable | OptionSite::ExternalTableColumn => {
                &[OptionScope::ExternalTable]
            }
            OptionSite::View => &[OptionScope::View],
            OptionSite::ViewColumn => &[OptionScope::ViewColumn],
            OptionSite::MaterializedView => &[
                OptionScope::MaterializedView,
                OptionScope::CreateMaterializedView,
            ],
            OptionSite::AlterMaterializedView => &[OptionScope::MaterializedView],
            OptionSite::Schema => &[OptionScope::Schema],
            OptionSite::Function => &[OptionScope::Function],
            OptionSite::TableFunction => &[OptionScope::TableFunction],
            OptionSite::Procedure => &[OptionScope::Procedure],
            OptionSite::MatchRecognize => &[OptionScope::MatchRecognize],
            OptionSite::SearchIndex => &[OptionScope::SearchIndex],
            OptionSite::VectorIndex => &[OptionScope::VectorIndex],
            OptionSite::ExportData => &[OptionScope::ExportData],
            OptionSite::ExportModel => &[OptionScope::ExportModel],
            OptionSite::LoadDataFromFiles => &[OptionScope::LoadDataFromFiles],
            OptionSite::LoadDataTable | OptionSite::LoadDataColumn => {
                &[OptionScope::TableStatement, OptionScope::LoadDataFromFiles]
            }
            OptionSite::Connection => &[OptionScope::Connection],
            OptionSite::AlterConnection => &[OptionScope::AlterConnection],
            OptionSite::ExternalSchema => &[OptionScope::ExternalSchema],
            OptionSite::AlterExternalSchema => &[OptionScope::AlterExternalSchema],
            OptionSite::UndropSchema => &[OptionScope::UndropSchema],
        }
    }

    pub(crate) fn allows_alter_array_operators(self) -> bool {
        matches!(
            self,
            OptionSite::AlterTableSetOptions | OptionSite::AlterMaterializedView
        )
    }

    pub(crate) fn unknown_name_rejection(self, written: &str) -> Option<String> {
        match self {
            OptionSite::VectorIndex | OptionSite::ExportModel | OptionSite::LoadDataFromFiles => {
                Some(format!("unsupported option {written}"))
            }
            OptionSite::Table
            | OptionSite::SnapshotTable
            | OptionSite::ExternalTable
            | OptionSite::ExternalTableColumn
            | OptionSite::Column
            | OptionSite::TableConstraint
            | OptionSite::AlterTableSetOptions
            | OptionSite::View
            | OptionSite::ViewColumn
            | OptionSite::MaterializedView
            | OptionSite::AlterMaterializedView
            | OptionSite::Schema
            | OptionSite::Function
            | OptionSite::TableFunction
            | OptionSite::Procedure
            | OptionSite::MatchRecognize
            | OptionSite::SearchIndex
            | OptionSite::ExportData
            | OptionSite::LoadDataTable
            | OptionSite::LoadDataColumn
            | OptionSite::Connection
            | OptionSite::AlterConnection
            | OptionSite::ExternalSchema
            | OptionSite::AlterExternalSchema
            | OptionSite::UndropSchema => None,
        }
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

pub(crate) struct DdlOption {
    pub(crate) name: &'static str,
    pub(crate) ty: OptionType,
    pub(crate) failed_to_set_at: &'static [OptionSite],
    pub(crate) allow_alter_array: bool,
    #[cfg(test)]
    probe: &'static str,
    #[cfg(test)]
    reply: &'static str,
}

impl DdlOption {
    pub(crate) fn fails_to_set_at(&self, site: OptionSite) -> bool {
        self.failed_to_set_at.contains(&site)
    }
}

pub(crate) fn lookup(site: OptionSite, name: &str) -> Option<&'static DdlOption> {
    site.scopes()
        .iter()
        .find_map(|&scope| options(scope).iter().find(|o| o.name.eq_ignore_case(name)))
}

ddl_options! {
    TableStatement {
        asynchronous: Bool =>
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(asynchronous = 1)"
            -> "Option asynchronous value has type INT64 which cannot be coerced to expected \
            type BOOL at [1:71]";
        data_governance_tags: StringPairArray =>
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(data_governance_tags = 1)"
            -> "Option data_governance_tags value has type INT64 which cannot be coerced to \
            expected type ARRAY<STRUCT<STRING, STRING>> at [1:79]";
        data_policies: StringArray =>
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(data_policies = 1)"
            -> "Option data_policies value has type INT64 which cannot be coerced to expected \
            type ARRAY<STRING> at [1:72]";
        default_rounding_mode: String =>
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(default_rounding_mode = 1)"
            -> "Option default_rounding_mode value has type INT64 which cannot be coerced to \
            expected type STRING at [1:80]";
        description: String =>
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(description = 1)"
            -> "Option description value has type INT64 which cannot be coerced to expected type \
            STRING at [1:70]";
        enable_change_history: Bool =>
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(enable_change_history = 1)"
            -> "Option enable_change_history value has type INT64 which cannot be coerced to \
            expected type BOOL at [1:80]";
        enable_fine_grained_mutations: Bool =>
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) \
            OPTIONS(enable_fine_grained_mutations = 1)"
            -> "Option enable_fine_grained_mutations value has type INT64 which cannot be \
            coerced to expected type BOOL at [1:88]";
        expiration_timestamp: Timestamp [AlterTableSetOptions] =>
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(expiration_timestamp = 1)"
            -> "Option expiration_timestamp value has type INT64 which cannot be coerced to \
            expected type TIMESTAMP at [1:79]";
        file_format: String [Table, AlterTableSetOptions, LoadDataTable] =>
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(file_format = 1)"
            -> "Expected type STRING; found INT64; failed to set 'file_format' in OPTIONS() at \
            [1:70]";
        friendly_name: String =>
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(friendly_name = 1)"
            -> "Option friendly_name value has type INT64 which cannot be coerced to expected \
            type STRING at [1:72]";
        kms_key_name: String [Table, AlterTableSetOptions, LoadDataTable] =>
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(kms_key_name = 1)"
            -> "Expected type STRING; found INT64; failed to set 'kms_key_name' in OPTIONS() at \
            [1:71]";
        labels: StringPairArray =>
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(labels = 1)"
            -> "Option labels value has type INT64 which cannot be coerced to expected type \
            ARRAY<STRUCT<STRING, STRING>> at [1:65]";
        max_staleness: Interval =>
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(max_staleness = 1)"
            -> "Option max_staleness value has type INT64 which cannot be coerced to expected \
            type INTERVAL at [1:72]";
        partition_expiration_days: Float64 [AlterTableSetOptions] =>
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(partition_expiration_days = \
            'x')"
            -> "Option partition_expiration_days value has type STRING which cannot be coerced \
            to expected type FLOAT64 at [1:84]";
        require_partition_filter: Bool =>
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(require_partition_filter = 1)"
            -> "Option require_partition_filter value has type INT64 which cannot be coerced to \
            expected type BOOL at [1:83]";
        rounding_mode: String =>
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(rounding_mode = 1)"
            -> "Option rounding_mode value has type INT64 which cannot be coerced to expected \
            type STRING at [1:72]";
        storage_uri: String [Table, AlterTableSetOptions, LoadDataTable] =>
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(storage_uri = 1)"
            -> "Expected type STRING; found INT64; failed to set 'storage_uri' in OPTIONS() at \
            [1:70]";
        table_format: String [Table, AlterTableSetOptions, LoadDataTable] =>
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(table_format = 1)"
            -> "Expected type STRING; found INT64; failed to set 'table_format' in OPTIONS() at \
            [1:71]";
        tags: StringPairArray [alter_array] =>
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(tags = 1)"
            -> "Option tags value has type INT64 which cannot be coerced to expected type \
            ARRAY<STRUCT<STRING, STRING>> at [1:63]";
        use_longest_match: Bool =>
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(use_longest_match = 1)"
            -> "Option use_longest_match value has type INT64 which cannot be coerced to \
            expected type BOOL at [1:76]";
    }
    SnapshotTable {
        description: String =>
            "CREATE SNAPSHOT TABLE sq_scratch.zz_snq_a CLONE sq_scratch.lcc_data \
            OPTIONS(description = 1)"
            -> "Option description value has type INT64 which cannot be coerced to expected type \
            STRING at [1:91]";
        expiration_timestamp: Timestamp [SnapshotTable] =>
            "CREATE SNAPSHOT TABLE sq_scratch.zz_snq_a CLONE sq_scratch.lcc_data \
            OPTIONS(expiration_timestamp = 1)"
            -> "Expected type TIMESTAMP; found INT64; failed to set 'expiration_timestamp' in \
            OPTIONS() at [1:100]";
        friendly_name: String =>
            "CREATE SNAPSHOT TABLE sq_scratch.zz_snq_a CLONE sq_scratch.lcc_data \
            OPTIONS(friendly_name = 1)"
            -> "Option friendly_name value has type INT64 which cannot be coerced to expected \
            type STRING at [1:93]";
        labels: StringPairArray =>
            "CREATE SNAPSHOT TABLE sq_scratch.zz_snq_a CLONE sq_scratch.lcc_data OPTIONS(labels \
            = 1)"
            -> "Option labels value has type INT64 which cannot be coerced to expected type \
            ARRAY<STRUCT<STRING, STRING>> at [1:86]";
        tags: StringPairArray =>
            "CREATE SNAPSHOT TABLE sq_scratch.zz_snq_a CLONE sq_scratch.lcc_data OPTIONS(tags = \
            1)"
            -> "Option tags value has type INT64 which cannot be coerced to expected type \
            ARRAY<STRUCT<STRING, STRING>> at [1:84]";
        use_longest_match: Bool =>
            "CREATE SNAPSHOT TABLE sq_scratch.zz_snq_a CLONE sq_scratch.lcc_data \
            OPTIONS(use_longest_match = 1)"
            -> "Option use_longest_match value has type INT64 which cannot be coerced to \
            expected type BOOL at [1:97]";
    }
    View {
        description: String =>
            "CREATE VIEW sq_scratch.opt_probe_vzz OPTIONS(description = 1) AS SELECT 1 AS a"
            -> "Option description value has type INT64 which cannot be coerced to expected type \
            STRING at [1:60]";
        expiration_timestamp: Timestamp =>
            "CREATE VIEW sq_scratch.opt_probe_vzz OPTIONS(expiration_timestamp = 1) AS SELECT 1 \
            AS a"
            -> "Option expiration_timestamp value has type INT64 which cannot be coerced to \
            expected type TIMESTAMP at [1:69]";
        friendly_name: String =>
            "CREATE VIEW sq_scratch.opt_probe_vzz OPTIONS(friendly_name = 1) AS SELECT 1 AS a"
            -> "Option friendly_name value has type INT64 which cannot be coerced to expected \
            type STRING at [1:62]";
        labels: StringPairArray =>
            "CREATE VIEW sq_scratch.opt_probe_vzz OPTIONS(labels = 1) AS SELECT 1 AS a"
            -> "Option labels value has type INT64 which cannot be coerced to expected type \
            ARRAY<STRUCT<STRING, STRING>> at [1:55]";
        privacy_policy: String =>
            "CREATE VIEW sq_scratch.opt_probe_vzz OPTIONS(privacy_policy = 1) AS SELECT 1 AS a"
            -> "Option privacy_policy value has type INT64 which cannot be coerced to expected \
            type STRING at [1:63]";
        tags: StringPairArray =>
            "CREATE VIEW sq_scratch.opt_probe_vzz OPTIONS(tags = 1) AS SELECT 1 AS a"
            -> "Option tags value has type INT64 which cannot be coerced to expected type \
            ARRAY<STRUCT<STRING, STRING>> at [1:53]";
        use_longest_match: Bool =>
            "CREATE VIEW sq_scratch.opt_probe_vzz OPTIONS(use_longest_match = 1) AS SELECT 1 AS a"
            -> "Option use_longest_match value has type INT64 which cannot be coerced to \
            expected type BOOL at [1:66]";
    }
    ViewColumn {
        description: String =>
            "CREATE VIEW sq_scratch.vcol_probe (a OPTIONS(description = 1)) AS SELECT 1 AS x"
            -> "Option description value has type INT64 which cannot be coerced to expected type \
            STRING at [1:60]";
    }
    MaterializedView {
        description: String =>
            "CREATE MATERIALIZED VIEW sq_scratch.opt_probe_mvzz OPTIONS(description = 1) AS \
            SELECT c_int64 FROM sq_scratch.sweep"
            -> "Option description value has type INT64 which cannot be coerced to expected type \
            STRING at [1:74]";
        enable_refresh: Bool =>
            "ALTER MATERIALIZED VIEW IF EXISTS sq_scratch.no_such_mv SET OPTIONS(enable_refresh \
            = 'x')"
            -> "Option enable_refresh value has type STRING which cannot be coerced to expected \
            type BOOL at [1:86]";
        expiration_timestamp: Timestamp [AlterMaterializedView] =>
            "ALTER MATERIALIZED VIEW IF EXISTS sq_scratch.no_such_mv SET \
            OPTIONS(expiration_timestamp = 1)"
            -> "Expected type TIMESTAMP; found INT64; failed to set 'expiration_timestamp' in \
            OPTIONS() at [1:92]";
        friendly_name: String =>
            "ALTER MATERIALIZED VIEW IF EXISTS sq_scratch.no_such_mv SET OPTIONS(friendly_name = \
            1)"
            -> "Option friendly_name value has type INT64 which cannot be coerced to expected \
            type STRING at [1:85]";
        kms_key_name: String [MaterializedView, AlterMaterializedView] =>
            "ALTER MATERIALIZED VIEW IF EXISTS sq_scratch.no_such_mv SET OPTIONS(kms_key_name = \
            1)"
            -> "Expected type STRING; found INT64; failed to set 'kms_key_name' in OPTIONS() at \
            [1:84]";
        labels: StringPairArray =>
            "ALTER MATERIALIZED VIEW IF EXISTS sq_scratch.no_such_mv SET OPTIONS(labels = 1)"
            -> "Option labels value has type INT64 which cannot be coerced to expected type \
            ARRAY<STRUCT<STRING, STRING>> at [1:78]";
        max_staleness: Interval =>
            "ALTER MATERIALIZED VIEW IF EXISTS sq_scratch.no_such_mv SET OPTIONS(max_staleness = \
            'x')"
            -> "Option max_staleness value has type STRING which cannot be coerced to expected \
            type INTERVAL at [1:85]";
        refresh_interval_minutes: Float64 =>
            "ALTER MATERIALIZED VIEW IF EXISTS sq_scratch.no_such_mv SET \
            OPTIONS(refresh_interval_minutes = 'x')"
            -> "Option refresh_interval_minutes value has type STRING which cannot be coerced to \
            expected type FLOAT64 at [1:96]";
        tags: StringPairArray [alter_array] =>
            "ALTER MATERIALIZED VIEW IF EXISTS sq_scratch.no_such_mv SET OPTIONS(tags = 1)"
            -> "Option tags value has type INT64 which cannot be coerced to expected type \
            ARRAY<STRUCT<STRING, STRING>> at [1:76]";
        use_longest_match: Bool =>
            "ALTER MATERIALIZED VIEW IF EXISTS sq_scratch.no_such_mv SET \
            OPTIONS(use_longest_match = 1)"
            -> "Option use_longest_match value has type INT64 which cannot be coerced to \
            expected type BOOL at [1:89]";
    }
    CreateMaterializedView {
        allow_non_incremental_definition: Bool =>
            "CREATE MATERIALIZED VIEW sq_scratch.opt_probe_mvzz \
            OPTIONS(allow_non_incremental_definition = 1) AS SELECT c_int64 FROM sq_scratch.sweep"
            -> "Option allow_non_incremental_definition value has type INT64 which cannot be \
            coerced to expected type BOOL at [1:95]";
        replication_interval_seconds: Int64 =>
            "CREATE MATERIALIZED VIEW sq_scratch.opt_probe_mvzz \
            OPTIONS(replication_interval_seconds = 'x') AS SELECT c_int64 FROM sq_scratch.sweep"
            -> "Option replication_interval_seconds value has type STRING which cannot be \
            coerced to expected type INT64 at [1:91]";
    }
    Schema {
        default_kms_key_name: String [Schema] =>
            "CREATE SCHEMA sq_scratch_probe_zz OPTIONS(default_kms_key_name = 1)"
            -> "Expected type STRING; found INT64; failed to set 'default_kms_key_name' in \
            OPTIONS() at [1:66]";
        default_partition_expiration_days: Float64 =>
            "CREATE SCHEMA sq_scratch_probe_zz OPTIONS(default_partition_expiration_days = 'x')"
            -> "Option default_partition_expiration_days value has type STRING which cannot be \
            coerced to expected type FLOAT64 at [1:79]";
        default_rounding_mode: String =>
            "CREATE SCHEMA sq_scratch_probe_zz OPTIONS(default_rounding_mode = 1)"
            -> "Option default_rounding_mode value has type INT64 which cannot be coerced to \
            expected type STRING at [1:67]";
        default_table_expiration_days: Float64 =>
            "CREATE SCHEMA sq_scratch_probe_zz OPTIONS(default_table_expiration_days = 'x')"
            -> "Option default_table_expiration_days value has type STRING which cannot be \
            coerced to expected type FLOAT64 at [1:75]";
        description: String =>
            "CREATE SCHEMA sq_scratch_probe_zz OPTIONS(description = 1)"
            -> "Option description value has type INT64 which cannot be coerced to expected type \
            STRING at [1:57]";
        failover_reservation: String =>
            "CREATE SCHEMA sq_scratch_probe_zz OPTIONS(failover_reservation = 1)"
            -> "Option failover_reservation value has type INT64 which cannot be coerced to \
            expected type STRING at [1:66]";
        friendly_name: String =>
            "CREATE SCHEMA sq_scratch_probe_zz OPTIONS(friendly_name = 1)"
            -> "Option friendly_name value has type INT64 which cannot be coerced to expected \
            type STRING at [1:59]";
        is_case_insensitive: Bool =>
            "CREATE SCHEMA sq_scratch_probe_zz OPTIONS(is_case_insensitive = 1)"
            -> "Option is_case_insensitive value has type INT64 which cannot be coerced to \
            expected type BOOL at [1:65]";
        labels: StringPairArray =>
            "CREATE SCHEMA sq_scratch_probe_zz OPTIONS(labels = 1)"
            -> "Option labels value has type INT64 which cannot be coerced to expected type \
            ARRAY<STRUCT<STRING, STRING>> at [1:52]";
        location: String [Schema] =>
            "CREATE SCHEMA sq_scratch_probe_zz OPTIONS(location = 1)"
            -> "Expected type STRING; found INT64; failed to set 'location' in OPTIONS() at \
            [1:54]";
        max_time_travel_hours: Int64 =>
            "CREATE SCHEMA sq_scratch_probe_zz OPTIONS(max_time_travel_hours = 'x')"
            -> "Option max_time_travel_hours value has type STRING which cannot be coerced to \
            expected type INT64 at [1:67]";
        primary_replica: String =>
            "CREATE SCHEMA sq_scratch_probe_zz OPTIONS(primary_replica = 1)"
            -> "Option primary_replica value has type INT64 which cannot be coerced to expected \
            type STRING at [1:61]";
        replica_kms_key: String =>
            "CREATE SCHEMA sq_scratch_probe_zz OPTIONS(replica_kms_key = 1)"
            -> "Option replica_kms_key value has type INT64 which cannot be coerced to expected \
            type STRING at [1:61]";
        storage_billing_model: String =>
            "CREATE SCHEMA sq_scratch_probe_zz OPTIONS(storage_billing_model = 1)"
            -> "Option storage_billing_model value has type INT64 which cannot be coerced to \
            expected type STRING at [1:67]";
        tags: StringPairArray =>
            "CREATE SCHEMA sq_scratch_probe_zz OPTIONS(tags = 1)"
            -> "Option tags value has type INT64 which cannot be coerced to expected type \
            ARRAY<STRUCT<STRING, STRING>> at [1:50]";
        use_longest_match: Bool =>
            "CREATE SCHEMA sq_scratch_probe_zz OPTIONS(use_longest_match = 1)"
            -> "Option use_longest_match value has type INT64 which cannot be coerced to \
            expected type BOOL at [1:63]";
    }
    Function {
        data_governance_type: String =>
            "CREATE FUNCTION sq_scratch.f(x STRING) RETURNS STRING OPTIONS(data_governance_type \
            = 1) AS (x)"
            -> "Option data_governance_type value has type INT64 which cannot be coerced to \
            expected type STRING at [1:86]";
        description: String =>
            "CREATE FUNCTION sq_scratch.f() RETURNS STRING OPTIONS(description = 1) AS ('x')"
            -> "Option description value has type INT64 which cannot be coerced to expected type \
            STRING at [1:69]";
        library: StringOrStringArray =>
            "CREATE FUNCTION sq_scratch.f() RETURNS STRING OPTIONS(library = 1) AS ('x')"
            -> "Expected STRING or ARRAY<STRING>; got INT64; failed to set 'library' in function \
            OPTIONS";
    }
    TableFunction {
        description: String =>
            "CREATE TABLE FUNCTION sq_scratch.f() OPTIONS(description = 1) AS (SELECT 1 AS a)"
            -> "Option description value has type INT64 which cannot be coerced to expected type \
            STRING at [1:60]";
    }
    Procedure {
        archive_uris: StringArray =>
            "CREATE PROCEDURE sq_scratch.zz_p() OPTIONS(archive_uris=1) BEGIN END"
            -> "Query error: Option archive_uris value has type INT64 which cannot be coerced to \
            expected type ARRAY<STRING> at [1:57]";
        container_image: String =>
            "CREATE PROCEDURE sq_scratch.zz_p() OPTIONS(container_image=1) BEGIN END"
            -> "Query error: Option container_image value has type INT64 which cannot be coerced \
            to expected type STRING at [1:60]";
        description: String =>
            "CREATE PROCEDURE sq_scratch.zz_p() OPTIONS(description=1) BEGIN END"
            -> "Query error: Option description value has type INT64 which cannot be coerced to \
            expected type STRING at [1:56]";
        engine: String =>
            "CREATE PROCEDURE sq_scratch.zz_p() OPTIONS(engine=1) BEGIN END"
            -> "Query error: Option engine value has type INT64 which cannot be coerced to \
            expected type STRING at [1:51]";
        file_uris: StringArray =>
            "CREATE PROCEDURE sq_scratch.zz_p() OPTIONS(file_uris=1) BEGIN END"
            -> "Query error: Option file_uris value has type INT64 which cannot be coerced to \
            expected type ARRAY<STRING> at [1:54]";
        jar_uris: StringArray =>
            "CREATE PROCEDURE sq_scratch.zz_p() OPTIONS(jar_uris=1) BEGIN END"
            -> "Query error: Option jar_uris value has type INT64 which cannot be coerced to \
            expected type ARRAY<STRING> at [1:53]";
        main_class: String =>
            "CREATE PROCEDURE sq_scratch.zz_p() OPTIONS(main_class=1) BEGIN END"
            -> "Query error: Option main_class value has type INT64 which cannot be coerced to \
            expected type STRING at [1:55]";
        main_file_uri: String =>
            "CREATE PROCEDURE sq_scratch.zz_p() OPTIONS(main_file_uri=1) BEGIN END"
            -> "Query error: Option main_file_uri value has type INT64 which cannot be coerced to \
            expected type STRING at [1:58]";
        properties: StringPairArray =>
            "CREATE PROCEDURE sq_scratch.zz_p() OPTIONS(properties=1) BEGIN END"
            -> "Query error: Option properties value has type INT64 which cannot be coerced to \
            expected type ARRAY<STRUCT<STRING, STRING>> at [1:55]";
        py_file_uris: StringArray =>
            "CREATE PROCEDURE sq_scratch.zz_p() OPTIONS(py_file_uris=1) BEGIN END"
            -> "Query error: Option py_file_uris value has type INT64 which cannot be coerced to \
            expected type ARRAY<STRING> at [1:57]";
        runtime_version: String =>
            "CREATE PROCEDURE sq_scratch.zz_p() OPTIONS(runtime_version=1) BEGIN END"
            -> "Query error: Option runtime_version value has type INT64 which cannot be coerced \
            to expected type STRING at [1:60]";
        strict_mode: Bool [Procedure] =>
            "CREATE PROCEDURE sq_scratch.zz_p() OPTIONS(strict_mode=1) BEGIN END"
            -> "Expected type BOOL; found INT64; failed to set 'strict_mode' in OPTIONS() at \
            [1:56]";
    }
    MatchRecognize {
        use_longest_match: Bool =>
            "SELECT * FROM (SELECT 1 AS id) MATCH_RECOGNIZE(ORDER BY id MEASURES max(id) AS m \
            PATTERN (A) DEFINE A AS true OPTIONS(use_longest_match = 1))"
            -> "Option use_longest_match value has type INT64 which cannot be coerced to \
            expected type BOOL at [1:139]";
    }
    SearchIndex {
        analyzer: String =>
            "CREATE SEARCH INDEX zz_si ON sq_scratch.sweep(c_string) OPTIONS(analyzer = 1)"
            -> "Option analyzer value has type INT64 which cannot be coerced to expected type \
            STRING at [1:76]";
        analyzer_options: String =>
            "CREATE SEARCH INDEX zz_si ON sq_scratch.sweep(c_string) OPTIONS(analyzer_options = \
            1)"
            -> "Option analyzer_options value has type INT64 which cannot be coerced to expected \
            type STRING at [1:84]";
        data_types: StringArray =>
            "CREATE SEARCH INDEX zz_si ON sq_scratch.sweep(c_string) OPTIONS(data_types = 1)"
            -> "Option data_types value has type INT64 which cannot be coerced to expected type \
            ARRAY<STRING> at [1:78]";
    }
    VectorIndex {
        distance_type: String [VectorIndex] =>
            "CREATE VECTOR INDEX zz_vi ON sq_scratch.sweep(c_arr_float64) OPTIONS(index_type = \
            'IVF', distance_type = 1)"
            -> "Expected type STRING; found INT64; failed to set 'distance_type' in OPTIONS() at \
            [1:106]";
        index_type: String [VectorIndex] =>
            "CREATE VECTOR INDEX zz_vi ON sq_scratch.sweep(c_arr_float64) OPTIONS(index_type = 1)"
            -> "Expected type STRING; found INT64; failed to set 'index_type' in OPTIONS() at \
            [1:83]";
        ivf_options: String [VectorIndex] =>
            "CREATE VECTOR INDEX zz_vi ON sq_scratch.sweep(c_arr_float64) OPTIONS(index_type = \
            'IVF', ivf_options = 1)"
            -> "Expected type STRING; found INT64; failed to set 'ivf_options' in OPTIONS() at \
            [1:104]";
        tree_ah_options: String [VectorIndex] =>
            "CREATE VECTOR INDEX zz_vi ON sq_scratch.sweep(c_arr_float64) OPTIONS(index_type = \
            'IVF', tree_ah_options = 1)"
            -> "Expected type STRING; found INT64; failed to set 'tree_ah_options' in OPTIONS() \
            at [1:108]";
    }
    ExportData {
        compression: String =>
            "EXPORT DATA OPTIONS(uri='gs://sq-nope/x-*.csv', format='CSV', compression=1) AS \
            SELECT 1 AS a"
            -> "Option compression value has type INT64 which cannot be coerced to expected type \
            STRING at [1:75]";
        field_delimiter: String =>
            "EXPORT DATA OPTIONS(uri='gs://sq-nope/x-*.csv', format='CSV', field_delimiter=1) AS \
            SELECT 1 AS a"
            -> "Option field_delimiter value has type INT64 which cannot be coerced to expected \
            type STRING at [1:79]";
        format: String =>
            "EXPORT DATA OPTIONS(uri='gs://sq-nope/x-*.csv', format=1) AS SELECT 1 AS a"
            -> "Option format value has type INT64 which cannot be coerced to expected type \
            STRING at [1:56]";
        header: Bool =>
            "EXPORT DATA OPTIONS(uri='gs://sq-nope/x-*.csv', format='CSV', header=1) AS SELECT 1 \
            AS a"
            -> "Option header value has type INT64 which cannot be coerced to expected type BOOL \
            at [1:70]";
        overwrite: Bool =>
            "EXPORT DATA OPTIONS(uri='gs://sq-nope/x-*.csv', format='CSV', overwrite=1) AS \
            SELECT 1 AS a"
            -> "Option overwrite value has type INT64 which cannot be coerced to expected type \
            BOOL at [1:73]";
        uri: String [ExportData] =>
            "EXPORT DATA OPTIONS(uri=1, format='CSV') AS SELECT 1 AS a"
            -> "Expected type STRING; found INT64; failed to set 'uri' in OPTIONS() at [1:25]";
        use_avro_logical_types: Bool =>
            "EXPORT DATA OPTIONS(uri='gs://sq-nope/x-*.csv', format='CSV', \
            use_avro_logical_types=1) AS SELECT 1 AS a"
            -> "Option use_avro_logical_types value has type INT64 which cannot be coerced to \
            expected type BOOL at [1:86]";
    }
    ExternalTable {
        allow_jagged_rows: Bool =>
            "CREATE EXTERNAL TABLE ext_new (id INT64) OPTIONS(format='CSV', \
            uris=['gs://b/x.csv'], allow_jagged_rows=b'x')"
            -> "Option allow_jagged_rows value has type BYTES which cannot be coerced to expected \
            type BOOL at [1:105]";
        allow_quoted_newlines: Bool =>
            "CREATE EXTERNAL TABLE ext_new (id INT64) OPTIONS(format='CSV', \
            uris=['gs://b/x.csv'], allow_quoted_newlines=b'x')"
            -> "Option allow_quoted_newlines value has type BYTES which cannot be coerced to \
            expected type BOOL at [1:109]";
        bigtable_options: String =>
            "CREATE EXTERNAL TABLE ext_new (id INT64) OPTIONS(format='CSV', \
            uris=['gs://b/x.csv'], bigtable_options=b'x')"
            -> "Option bigtable_options value has type BYTES which cannot be coerced to expected \
            type STRING at [1:104]";
        column_name_character_map: String =>
            "CREATE EXTERNAL TABLE ext_new (id INT64) OPTIONS(format='CSV', \
            uris=['gs://b/x.csv'], column_name_character_map=b'x')"
            -> "Option column_name_character_map value has type BYTES which cannot be coerced to \
            expected type STRING at [1:113]";
        compression: String =>
            "CREATE EXTERNAL TABLE sq_scratch.ext_types (id INT64) OPTIONS(compression=1)"
            -> "Option compression value has type INT64 which cannot be coerced to expected type STRING at [1:75]";
        date_format: String =>
            "CREATE EXTERNAL TABLE ext_new (id INT64) OPTIONS(format='CSV', \
            uris=['gs://b/x.csv'], date_format=b'x')"
            -> "Option date_format value has type BYTES which cannot be coerced to expected type \
            STRING at [1:99]";
        datetime_format: String =>
            "CREATE EXTERNAL TABLE ext_new (id INT64) OPTIONS(format='CSV', \
            uris=['gs://b/x.csv'], datetime_format=b'x')"
            -> "Option datetime_format value has type BYTES which cannot be coerced to expected \
            type STRING at [1:103]";
        decimal_target_types: StringArray =>
            "CREATE EXTERNAL TABLE ext_new (id INT64) OPTIONS(format='CSV', \
            uris=['gs://b/x.csv'], decimal_target_types=b'x')"
            -> "Option decimal_target_types value has type BYTES which cannot be coerced to \
            expected type ARRAY<STRING> at [1:108]";
        description: String =>
            "CREATE EXTERNAL TABLE ext_new (id INT64) OPTIONS(format='CSV', \
            uris=['gs://b/x.csv'], description=b'x')"
            -> "Option description value has type BYTES which cannot be coerced to expected type \
            STRING at [1:99]";
        enable_list_inference: Bool =>
            "CREATE EXTERNAL TABLE ext_new (id INT64) OPTIONS(format='CSV', \
            uris=['gs://b/x.csv'], enable_list_inference=b'x')"
            -> "Option enable_list_inference value has type BYTES which cannot be coerced to \
            expected type BOOL at [1:109]";
        enable_logical_types: Bool =>
            "CREATE EXTERNAL TABLE ext_new (id INT64) OPTIONS(format='CSV', \
            uris=['gs://b/x.csv'], enable_logical_types=b'x')"
            -> "Option enable_logical_types value has type BYTES which cannot be coerced to \
            expected type BOOL at [1:108]";
        encoding: String =>
            "CREATE EXTERNAL TABLE ext_new (id INT64) OPTIONS(format='CSV', \
            uris=['gs://b/x.csv'], encoding=b'x')"
            -> "Option encoding value has type BYTES which cannot be coerced to expected type \
            STRING at [1:96]";
        enum_as_string: Bool =>
            "CREATE EXTERNAL TABLE ext_new (id INT64) OPTIONS(format='CSV', \
            uris=['gs://b/x.csv'], enum_as_string=b'x')"
            -> "Option enum_as_string value has type BYTES which cannot be coerced to expected \
            type BOOL at [1:102]";
        expiration_timestamp: Timestamp =>
            "CREATE EXTERNAL TABLE ext_new (id INT64) OPTIONS(format='CSV', \
            uris=['gs://b/x.csv'], expiration_timestamp=b'x')"
            -> "Option expiration_timestamp value has type BYTES which cannot be coerced to \
            expected type TIMESTAMP at [1:108]";
        field_delimiter: String =>
            "CREATE EXTERNAL TABLE ext_new (id INT64) OPTIONS(format='CSV', \
            uris=['gs://b/x.csv'], field_delimiter=b'x')"
            -> "Option field_delimiter value has type BYTES which cannot be coerced to expected \
            type STRING at [1:103]";
        file_set_spec_type: String =>
            "CREATE EXTERNAL TABLE ext_new (id INT64) OPTIONS(format='CSV', \
            uris=['gs://b/x.csv'], file_set_spec_type=b'x')"
            -> "Option file_set_spec_type value has type BYTES which cannot be coerced to \
            expected type STRING at [1:106]";
        format: String =>
            "CREATE EXTERNAL TABLE sq_scratch.ext_types (id INT64) OPTIONS(format=1)"
            -> "Option format value has type INT64 which cannot be coerced to expected type STRING at [1:70]";
        hive_partition_uri_prefix: String =>
            "CREATE EXTERNAL TABLE ext_new (id INT64) OPTIONS(format='CSV', \
            uris=['gs://b/x.csv'], hive_partition_uri_prefix=b'x')"
            -> "Option hive_partition_uri_prefix value has type BYTES which cannot be coerced to \
            expected type STRING at [1:113]";
        ignore_unknown_values: Bool =>
            "CREATE EXTERNAL TABLE sq_scratch.ext_types (id INT64) OPTIONS(ignore_unknown_values=1)"
            -> "Option ignore_unknown_values value has type INT64 which cannot be coerced to expected type BOOL at [1:85]";
        json_extension: String =>
            "CREATE EXTERNAL TABLE ext_new (id INT64) OPTIONS(format='CSV', \
            uris=['gs://b/x.csv'], json_extension=b'x')"
            -> "Option json_extension value has type BYTES which cannot be coerced to expected \
            type STRING at [1:102]";
        max_bad_records: Int64 =>
            "CREATE EXTERNAL TABLE sq_scratch.ext_types (id INT64) OPTIONS(max_bad_records='five')"
            -> "Option max_bad_records value has type STRING which cannot be coerced to expected type INT64 at [1:79]";
        max_staleness: Interval =>
            "CREATE EXTERNAL TABLE ext_new (id INT64) OPTIONS(format='CSV', \
            uris=['gs://b/x.csv'], max_staleness=b'x')"
            -> "Option max_staleness value has type BYTES which cannot be coerced to expected \
            type INTERVAL at [1:101]";
        metadata_cache_mode: String =>
            "CREATE EXTERNAL TABLE ext_new (id INT64) OPTIONS(format='CSV', \
            uris=['gs://b/x.csv'], metadata_cache_mode=b'x')"
            -> "Option metadata_cache_mode value has type BYTES which cannot be coerced to \
            expected type STRING at [1:107]";
        null_marker: String =>
            "CREATE EXTERNAL TABLE ext_new (id INT64) OPTIONS(format='CSV', \
            uris=['gs://b/x.csv'], null_marker=b'x')"
            -> "Option null_marker value has type BYTES which cannot be coerced to expected type \
            STRING at [1:99]";
        null_markers: StringArray =>
            "CREATE EXTERNAL TABLE ext_new (id INT64) OPTIONS(format='CSV', \
            uris=['gs://b/x.csv'], null_markers=b'x')"
            -> "Option null_markers value has type BYTES which cannot be coerced to expected type \
            ARRAY<STRING> at [1:100]";
        object_metadata: String =>
            "CREATE EXTERNAL TABLE ext_new (id INT64) OPTIONS(format='CSV', \
            uris=['gs://b/x.csv'], object_metadata=b'x')"
            -> "Option object_metadata value has type BYTES which cannot be coerced to expected \
            type STRING at [1:103]";
        preserve_ascii_control_characters: Bool =>
            "CREATE EXTERNAL TABLE ext_new (id INT64) OPTIONS(format='CSV', \
            uris=['gs://b/x.csv'], preserve_ascii_control_characters=b'x')"
            -> "Option preserve_ascii_control_characters value has type BYTES which cannot be \
            coerced to expected type BOOL at [1:121]";
        projection_fields: StringArray =>
            "CREATE EXTERNAL TABLE ext_new (id INT64) OPTIONS(format='CSV', \
            uris=['gs://b/x.csv'], projection_fields=b'x')"
            -> "Option projection_fields value has type BYTES which cannot be coerced to expected \
            type ARRAY<STRING> at [1:105]";
        quote: String =>
            "CREATE EXTERNAL TABLE ext_new (id INT64) OPTIONS(format='CSV', \
            uris=['gs://b/x.csv'], quote=b'x')"
            -> "Option quote value has type BYTES which cannot be coerced to expected type STRING \
            at [1:93]";
        reference_file_schema_uri: String =>
            "CREATE EXTERNAL TABLE ext_new (id INT64) OPTIONS(format='CSV', \
            uris=['gs://b/x.csv'], reference_file_schema_uri=b'x')"
            -> "Option reference_file_schema_uri value has type BYTES which cannot be coerced to \
            expected type STRING at [1:113]";
        require_hive_partition_filter: Bool =>
            "CREATE EXTERNAL TABLE ext_new (id INT64) OPTIONS(format='CSV', \
            uris=['gs://b/x.csv'], require_hive_partition_filter=b'x')"
            -> "Option require_hive_partition_filter value has type BYTES which cannot be coerced \
            to expected type BOOL at [1:117]";
        require_partition_filter: Bool =>
            "CREATE EXTERNAL TABLE ext_new (id INT64) OPTIONS(format='CSV', \
            uris=['gs://b/x.csv'], require_partition_filter=b'x')"
            -> "Option require_partition_filter value has type BYTES which cannot be coerced to \
            expected type BOOL at [1:112]";
        sheet_range: String =>
            "CREATE EXTERNAL TABLE ext_new (id INT64) OPTIONS(format='CSV', \
            uris=['gs://b/x.csv'], sheet_range=b'x')"
            -> "Option sheet_range value has type BYTES which cannot be coerced to expected type \
            STRING at [1:99]";
        skip_leading_rows: Int64 =>
            "CREATE EXTERNAL TABLE ext_new (id INT64) OPTIONS(format='CSV', \
            uris=['gs://b/x.csv'], skip_leading_rows=b'x')"
            -> "Option skip_leading_rows value has type BYTES which cannot be coerced to expected \
            type INT64 at [1:105]";
        source_column_match: String =>
            "CREATE EXTERNAL TABLE ext_new (id INT64) OPTIONS(format='CSV', \
            uris=['gs://b/x.csv'], source_column_match=b'x')"
            -> "Option source_column_match value has type BYTES which cannot be coerced to \
            expected type STRING at [1:107]";
        tags: StringPairArray =>
            "CREATE EXTERNAL TABLE ext_new (id INT64) OPTIONS(format='CSV', \
            uris=['gs://b/x.csv'], tags=b'x')"
            -> "Option tags value has type BYTES which cannot be coerced to expected type \
            ARRAY<STRUCT<STRING, STRING>> at [1:92]";
        time_format: String =>
            "CREATE EXTERNAL TABLE ext_new (id INT64) OPTIONS(format='CSV', \
            uris=['gs://b/x.csv'], time_format=b'x')"
            -> "Option time_format value has type BYTES which cannot be coerced to expected type \
            STRING at [1:99]";
        time_zone: String =>
            "CREATE EXTERNAL TABLE ext_new (id INT64) OPTIONS(format='CSV', \
            uris=['gs://b/x.csv'], time_zone=b'x')"
            -> "Option time_zone value has type BYTES which cannot be coerced to expected type \
            STRING at [1:97]";
        timestamp_format: String =>
            "CREATE EXTERNAL TABLE ext_new (id INT64) OPTIONS(format='CSV', \
            uris=['gs://b/x.csv'], timestamp_format=b'x')"
            -> "Option timestamp_format value has type BYTES which cannot be coerced to expected \
            type STRING at [1:104]";
        uris: StringArray =>
            "CREATE EXTERNAL TABLE sq_scratch.ext_types (id INT64) OPTIONS(uris=1)"
            -> "Option uris value has type INT64 which cannot be coerced to expected type ARRAY<STRING> at [1:68]";
    }
    ExportModel {
        format: String [ExportModel] =>
            "EXPORT MODEL sq_scratch.zz_no_such_model OPTIONS(format=1)"
            -> "Expected type STRING; found INT64; failed to set 'format' in OPTIONS() at [1:57]";
        trial_id: Int64 [ExportModel] =>
            "EXPORT MODEL sq_scratch.zz_no_such_model OPTIONS(trial_id='x')"
            -> "Expected type INT64; found STRING; failed to set 'trial_id' in OPTIONS() at \
            [1:59]";
        uri: String [ExportModel] =>
            "EXPORT MODEL sq_scratch.zz_no_such_model OPTIONS(uri=1)"
            -> "Expected type STRING; found INT64; failed to set 'uri' in OPTIONS() at [1:54]";
    }
    LoadDataFromFiles {
        allow_jagged_rows: Bool [LoadDataFromFiles] =>
            "LOAD DATA INTO sq_scratch.zz_load_target FROM \
            FILES(uris=['gs://cloud-samples-data/bigquery/us-states/us-states.csv'], \
            format='CSV', allow_jagged_rows=1)"
            -> "Expected type BOOL; found INT64; failed to set 'allow_jagged_rows' in OPTIONS() \
            at [1:152]";
        allow_quoted_newlines: Bool [LoadDataFromFiles] =>
            "LOAD DATA INTO sq_scratch.zz_load_target FROM \
            FILES(uris=['gs://cloud-samples-data/bigquery/us-states/us-states.csv'], \
            format='CSV', allow_quoted_newlines=1)"
            -> "Expected type BOOL; found INT64; failed to set 'allow_quoted_newlines' in \
            OPTIONS() at [1:156]";
        column_name_character_map: String [LoadDataFromFiles] =>
            "LOAD DATA INTO sq_scratch.zz_load_target FROM \
            FILES(uris=['gs://cloud-samples-data/bigquery/us-states/us-states.csv'], \
            format='CSV', column_name_character_map=1)"
            -> "Expected type STRING; found INT64; failed to set 'column_name_character_map' in \
            OPTIONS() at [1:160]";
        compression: String [LoadDataFromFiles] =>
            "LOAD DATA INTO sq_scratch.zz_load_target FROM \
            FILES(uris=['gs://cloud-samples-data/bigquery/us-states/us-states.csv'], \
            format='CSV', compression=1)"
            -> "Expected type STRING; found INT64; failed to set 'compression' in OPTIONS() at \
            [1:146]";
        date_format: String [LoadDataFromFiles] =>
            "LOAD DATA INTO sq_scratch.zz_load_target FROM \
            FILES(uris=['gs://cloud-samples-data/bigquery/us-states/us-states.csv'], \
            format='CSV', date_format=1)"
            -> "Expected type STRING; found INT64; failed to set 'date_format' in OPTIONS() at \
            [1:146]";
        datetime_format: String [LoadDataFromFiles] =>
            "LOAD DATA INTO sq_scratch.zz_load_target FROM \
            FILES(uris=['gs://cloud-samples-data/bigquery/us-states/us-states.csv'], \
            format='CSV', datetime_format=1)"
            -> "Expected type STRING; found INT64; failed to set 'datetime_format' in OPTIONS() \
            at [1:150]";
        decimal_target_types: StringArray [LoadDataFromFiles] =>
            "LOAD DATA INTO sq_scratch.zz_load_target FROM \
            FILES(uris=['gs://cloud-samples-data/bigquery/us-states/us-states.csv'], \
            format='CSV', decimal_target_types=1)"
            -> "Expected type ARRAY<STRING>; found INT64; failed to set 'decimal_target_types' \
            in OPTIONS() at [1:155]";
        enable_list_inference: Bool [LoadDataFromFiles] =>
            "LOAD DATA INTO sq_scratch.zz_load_target FROM \
            FILES(uris=['gs://cloud-samples-data/bigquery/us-states/us-states.csv'], \
            format='CSV', enable_list_inference=1)"
            -> "Expected type BOOL; found INT64; failed to set 'enable_list_inference' in \
            OPTIONS() at [1:156]";
        enable_logical_types: Bool [LoadDataFromFiles] =>
            "LOAD DATA INTO sq_scratch.zz_load_target FROM \
            FILES(uris=['gs://cloud-samples-data/bigquery/us-states/us-states.csv'], \
            format='CSV', enable_logical_types=1)"
            -> "Expected type BOOL; found INT64; failed to set 'enable_logical_types' in \
            OPTIONS() at [1:155]";
        encoding: String [LoadDataFromFiles] =>
            "LOAD DATA INTO sq_scratch.zz_load_target FROM \
            FILES(uris=['gs://cloud-samples-data/bigquery/us-states/us-states.csv'], \
            format='CSV', encoding=1)"
            -> "Expected type STRING; found INT64; failed to set 'encoding' in OPTIONS() at \
            [1:143]";
        enum_as_string: Bool [LoadDataFromFiles] =>
            "LOAD DATA INTO sq_scratch.zz_load_target FROM \
            FILES(uris=['gs://cloud-samples-data/bigquery/us-states/us-states.csv'], \
            format='CSV', enum_as_string=1)"
            -> "Expected type BOOL; found INT64; failed to set 'enum_as_string' in OPTIONS() at \
            [1:149]";
        field_delimiter: String [LoadDataFromFiles] =>
            "LOAD DATA INTO sq_scratch.zz_load_target FROM \
            FILES(uris=['gs://cloud-samples-data/bigquery/us-states/us-states.csv'], \
            format='CSV', field_delimiter=1)"
            -> "Expected type STRING; found INT64; failed to set 'field_delimiter' in OPTIONS() \
            at [1:150]";
        format: String [LoadDataFromFiles] =>
            "LOAD DATA INTO sq_scratch.zz_load_target FROM \
            FILES(uris=['gs://cloud-samples-data/bigquery/us-states/us-states.csv'], format=1)"
            -> "Expected type STRING; found INT64; failed to set 'format' in OPTIONS() at [1:127]";
        hive_partition_uri_prefix: String [LoadDataFromFiles] =>
            "LOAD DATA INTO sq_scratch.zz_load_target FROM \
            FILES(uris=['gs://cloud-samples-data/bigquery/us-states/us-states.csv'], \
            format='CSV', hive_partition_uri_prefix=1)"
            -> "Expected type STRING; found INT64; failed to set 'hive_partition_uri_prefix' in \
            OPTIONS() at [1:160]";
        ignore_unknown_values: Bool [LoadDataFromFiles] =>
            "LOAD DATA INTO sq_scratch.zz_load_target FROM \
            FILES(uris=['gs://cloud-samples-data/bigquery/us-states/us-states.csv'], \
            format='CSV', ignore_unknown_values=1)"
            -> "Expected type BOOL; found INT64; failed to set 'ignore_unknown_values' in \
            OPTIONS() at [1:156]";
        json_extension: String [LoadDataFromFiles] =>
            "LOAD DATA INTO sq_scratch.zz_load_target FROM \
            FILES(uris=['gs://cloud-samples-data/bigquery/us-states/us-states.csv'], \
            format='CSV', json_extension=1)"
            -> "Expected type STRING; found INT64; failed to set 'json_extension' in OPTIONS() \
            at [1:149]";
        max_bad_records: Int64 [LoadDataFromFiles] =>
            "LOAD DATA INTO sq_scratch.zz_load_target FROM \
            FILES(uris=['gs://cloud-samples-data/bigquery/us-states/us-states.csv'], \
            format='CSV', max_bad_records='x')"
            -> "Expected type INT64; found STRING; failed to set 'max_bad_records' in OPTIONS() \
            at [1:150]";
        null_marker: String [LoadDataFromFiles] =>
            "LOAD DATA INTO sq_scratch.zz_load_target FROM \
            FILES(uris=['gs://cloud-samples-data/bigquery/us-states/us-states.csv'], \
            format='CSV', null_marker=1)"
            -> "Expected type STRING; found INT64; failed to set 'null_marker' in OPTIONS() at \
            [1:146]";
        null_markers: StringArray [LoadDataFromFiles] =>
            "LOAD DATA INTO sq_scratch.zz_load_target FROM \
            FILES(uris=['gs://cloud-samples-data/bigquery/us-states/us-states.csv'], \
            format='CSV', null_markers=1)"
            -> "Expected type ARRAY<STRING>; found INT64; failed to set 'null_markers' in \
            OPTIONS() at [1:147]";
        preserve_ascii_control_characters: Bool [LoadDataFromFiles] =>
            "LOAD DATA INTO sq_scratch.zz_load_target FROM \
            FILES(uris=['gs://cloud-samples-data/bigquery/us-states/us-states.csv'], \
            format='CSV', preserve_ascii_control_characters=1)"
            -> "Expected type BOOL; found INT64; failed to set \
            'preserve_ascii_control_characters' in OPTIONS() at [1:168]";
        projection_fields: StringArray [LoadDataFromFiles] =>
            "LOAD DATA INTO sq_scratch.zz_load_target FROM \
            FILES(uris=['gs://cloud-samples-data/bigquery/us-states/us-states.csv'], \
            format='CSV', projection_fields=1)"
            -> "Expected type ARRAY<STRING>; found INT64; failed to set 'projection_fields' in \
            OPTIONS() at [1:152]";
        quote: String [LoadDataFromFiles] =>
            "LOAD DATA INTO sq_scratch.zz_load_target FROM \
            FILES(uris=['gs://cloud-samples-data/bigquery/us-states/us-states.csv'], \
            format='CSV', quote=1)"
            -> "Expected type STRING; found INT64; failed to set 'quote' in OPTIONS() at [1:140]";
        reference_file_schema_uri: String [LoadDataFromFiles] =>
            "LOAD DATA INTO sq_scratch.zz_load_target FROM \
            FILES(uris=['gs://cloud-samples-data/bigquery/us-states/us-states.csv'], \
            format='CSV', reference_file_schema_uri=1)"
            -> "Expected type STRING; found INT64; failed to set 'reference_file_schema_uri' in \
            OPTIONS() at [1:160]";
        sheet_range: String [LoadDataFromFiles] =>
            "LOAD DATA INTO sq_scratch.zz_load_target FROM \
            FILES(uris=['gs://cloud-samples-data/bigquery/us-states/us-states.csv'], \
            format='CSV', sheet_range=1)"
            -> "Expected type STRING; found INT64; failed to set 'sheet_range' in OPTIONS() at \
            [1:146]";
        skip_leading_rows: Int64 [LoadDataFromFiles] =>
            "LOAD DATA INTO sq_scratch.zz_load_target FROM \
            FILES(uris=['gs://cloud-samples-data/bigquery/us-states/us-states.csv'], \
            format='CSV', skip_leading_rows='x')"
            -> "Expected type INT64; found STRING; failed to set 'skip_leading_rows' in \
            OPTIONS() at [1:152]";
        source_column_match: String [LoadDataFromFiles] =>
            "LOAD DATA INTO sq_scratch.zz_load_target FROM \
            FILES(uris=['gs://cloud-samples-data/bigquery/us-states/us-states.csv'], \
            format='CSV', source_column_match=1)"
            -> "Expected type STRING; found INT64; failed to set 'source_column_match' in \
            OPTIONS() at [1:154]";
        time_format: String [LoadDataFromFiles] =>
            "LOAD DATA INTO sq_scratch.zz_load_target FROM \
            FILES(uris=['gs://cloud-samples-data/bigquery/us-states/us-states.csv'], \
            format='CSV', time_format=1)"
            -> "Expected type STRING; found INT64; failed to set 'time_format' in OPTIONS() at \
            [1:146]";
        time_zone: String [LoadDataFromFiles] =>
            "LOAD DATA INTO sq_scratch.zz_load_target FROM \
            FILES(uris=['gs://cloud-samples-data/bigquery/us-states/us-states.csv'], \
            format='CSV', time_zone=1)"
            -> "Expected type STRING; found INT64; failed to set 'time_zone' in OPTIONS() at \
            [1:144]";
        timestamp_format: String [LoadDataFromFiles] =>
            "LOAD DATA INTO sq_scratch.zz_load_target FROM \
            FILES(uris=['gs://cloud-samples-data/bigquery/us-states/us-states.csv'], \
            format='CSV', timestamp_format=1)"
            -> "Expected type STRING; found INT64; failed to set 'timestamp_format' in OPTIONS() \
            at [1:151]";
        uris: StringArray [LoadDataFromFiles] =>
            "LOAD DATA INTO sq_scratch.zz_load_target FROM \
            FILES(uris='gs://cloud-samples-data/bigquery/us-states/us-states.csv', format='CSV')"
            -> "Expected type ARRAY<STRING>; found STRING; failed to set 'uris' in OPTIONS() at \
            [1:58]";
    }
    Connection {
        connection_type: String =>
            "CREATE CONNECTION `us.zz_conn_probe` OPTIONS(connection_type = 1)"
            -> "Option connection_type value has type INT64 which cannot be coerced to expected \
            type STRING at [1:64]";
        description: String =>
            "CREATE CONNECTION `us.zz_conn_probe` OPTIONS(connection_type = 'CLOUD_RESOURCE', \
            description = 1)"
            -> "Option description value has type INT64 which cannot be coerced to expected type \
            STRING at [1:96]";
        friendly_name: String =>
            "CREATE CONNECTION `us.zz_conn_probe` OPTIONS(connection_type = 'CLOUD_RESOURCE', \
            friendly_name = 1)"
            -> "Option friendly_name value has type INT64 which cannot be coerced to expected \
            type STRING at [1:98]";
        use_longest_match: Bool =>
            "CREATE CONNECTION `us.zz_conn_probe` OPTIONS(connection_type = 'CLOUD_RESOURCE', \
            use_longest_match = 1)"
            -> "Option use_longest_match value has type INT64 which cannot be coerced to \
            expected type BOOL at [1:102]";
    }
    AlterConnection {
        description: String =>
            "ALTER CONNECTION IF EXISTS `us.zz_no_such_conn` SET OPTIONS(description = 1)"
            -> "Option description value has type INT64 which cannot be coerced to expected type \
            STRING at [1:75]";
        friendly_name: String =>
            "ALTER CONNECTION IF EXISTS `us.zz_no_such_conn` SET OPTIONS(friendly_name = 1)"
            -> "Option friendly_name value has type INT64 which cannot be coerced to expected \
            type STRING at [1:77]";
        use_longest_match: Bool =>
            "ALTER CONNECTION IF EXISTS `us.zz_no_such_conn` SET OPTIONS(use_longest_match = 1)"
            -> "Option use_longest_match value has type INT64 which cannot be coerced to \
            expected type BOOL at [1:81]";
    }
    ExternalSchema {
        description: String =>
            "CREATE EXTERNAL SCHEMA zz_ext_probe OPTIONS(description = 1)"
            -> "Option description value has type INT64 which cannot be coerced to expected type \
            STRING at [1:59]";
        external_source: String =>
            "CREATE EXTERNAL SCHEMA zz_ext_probe OPTIONS(external_source = 1)"
            -> "Option external_source value has type INT64 which cannot be coerced to expected \
            type STRING at [1:63]";
        friendly_name: String =>
            "CREATE EXTERNAL SCHEMA zz_ext_probe OPTIONS(friendly_name = 1)"
            -> "Option friendly_name value has type INT64 which cannot be coerced to expected \
            type STRING at [1:61]";
        labels: StringPairArray =>
            "CREATE EXTERNAL SCHEMA zz_ext_probe OPTIONS(labels = 1)"
            -> "Option labels value has type INT64 which cannot be coerced to expected type \
            ARRAY<STRUCT<STRING, STRING>> at [1:54]";
        location: String [ExternalSchema] =>
            "CREATE EXTERNAL SCHEMA zz_ext_probe OPTIONS(location = 1)"
            -> "Expected type STRING; found INT64; failed to set 'location' in OPTIONS() at \
            [1:56]";
        tags: StringPairArray =>
            "CREATE EXTERNAL SCHEMA zz_ext_probe OPTIONS(tags = 1)"
            -> "Option tags value has type INT64 which cannot be coerced to expected type \
            ARRAY<STRUCT<STRING, STRING>> at [1:52]";
        use_longest_match: Bool =>
            "CREATE EXTERNAL SCHEMA zz_ext_probe OPTIONS(use_longest_match = 1)"
            -> "Option use_longest_match value has type INT64 which cannot be coerced to \
            expected type BOOL at [1:65]";
    }
    AlterExternalSchema {
        description: String =>
            "ALTER EXTERNAL SCHEMA IF EXISTS zz_no_such_ext SET OPTIONS(description = 1)"
            -> "Option description value has type INT64 which cannot be coerced to expected type \
            STRING at [1:74]";
        friendly_name: String =>
            "ALTER EXTERNAL SCHEMA IF EXISTS zz_no_such_ext SET OPTIONS(friendly_name = 1)"
            -> "Option friendly_name value has type INT64 which cannot be coerced to expected \
            type STRING at [1:76]";
        labels: StringPairArray =>
            "ALTER EXTERNAL SCHEMA IF EXISTS zz_no_such_ext SET OPTIONS(labels = 1)"
            -> "Option labels value has type INT64 which cannot be coerced to expected type \
            ARRAY<STRUCT<STRING, STRING>> at [1:69]";
        tags: StringPairArray =>
            "ALTER EXTERNAL SCHEMA IF EXISTS zz_no_such_ext SET OPTIONS(tags = 1)"
            -> "Option tags value has type INT64 which cannot be coerced to expected type \
            ARRAY<STRUCT<STRING, STRING>> at [1:67]";
        use_longest_match: Bool =>
            "ALTER EXTERNAL SCHEMA IF EXISTS zz_no_such_ext SET OPTIONS(use_longest_match = 1)"
            -> "Option use_longest_match value has type INT64 which cannot be coerced to \
            expected type BOOL at [1:80]";
    }
    UndropSchema {
        location: String [UndropSchema] =>
            "UNDROP SCHEMA zz_no_such_ds OPTIONS(location = 1)"
            -> "Expected type STRING; found INT64; failed to set 'location' in OPTIONS() at \
            [1:48]";
        use_longest_match: Bool =>
            "UNDROP SCHEMA zz_no_such_ds OPTIONS(use_longest_match = 1)"
            -> "Option use_longest_match value has type INT64 which cannot be coerced to \
            expected type BOOL at [1:57]";
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{Column, SimpleCatalog, SimpleTable};

    fn probe_catalog() -> SimpleCatalog {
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

    fn reply_to(sql: &str) -> String {
        match crate::analyze(sql, &probe_catalog()) {
            Ok(_) => "accepted outright".to_string(),
            Err(error) if a_procedure_step_dresses(sql, &error) => {
                format!("Query error: {error}")
            }
            Err(error) => error.to_string(),
        }
    }

    fn a_procedure_step_dresses(sql: &str, error: &crate::Error) -> bool {
        sql.starts_with("CREATE PROCEDURE")
            && error.analysis_kind() == Some(crate::AnalysisKind::ScriptStepRestriction)
    }

    #[test]
    fn every_row_matches_the_probe_it_was_measured_with() {
        for &scope in OptionScope::ALL {
            for row in options(scope) {
                let probe = row.probe.to_ascii_lowercase();
                assert!(
                    probe
                        .match_indices(row.name)
                        .any(|(at, _)| probe[at + row.name.len()..].trim_start().starts_with('=')),
                    "{scope:?} {}: the probe must set the row's own option",
                    row.name
                );
                assert_eq!(
                    reply_to(row.probe),
                    row.reply,
                    "{scope:?} {}: `{}` against bigquerytest-503519 by dry run",
                    row.name,
                    row.probe
                );
            }
        }
    }

    #[test]
    fn the_match_recognize_scope_holds_exactly_the_one_name_bigquery_admits() {
        assert_eq!(
            options(OptionScope::MatchRecognize).len(),
            1,
            "dry runs 2026-07-31: description, labels, friendly_name, expiration_timestamp, \
             kms_key_name, require_partition_filter, enable_refresh and max_staleness each \
             answered `Unknown option: <name> at [1:119]` inside a MATCH_RECOGNIZE OPTIONS list, \
             four of them table options this catalog declares elsewhere",
        );
        assert!(lookup(OptionSite::MatchRecognize, "USE_LONGEST_MATCH").is_some());
        assert!(lookup(OptionSite::MatchRecognize, "description").is_none());
    }

    #[test]
    fn rows_are_lower_case_unique_and_sorted() {
        for &scope in OptionScope::ALL {
            let rows = options(scope);
            for (i, row) in rows.iter().enumerate() {
                assert_eq!(
                    row.name,
                    row.name.to_ascii_lowercase(),
                    "{} is not lower-case",
                    row.name
                );
                assert!(
                    rows[..i].iter().all(|other| other.name != row.name),
                    "{} is declared twice",
                    row.name
                );
                assert!(
                    i == 0 || rows[i - 1].name < row.name,
                    "{} is out of order",
                    row.name
                );
            }
        }
    }

    #[test]
    fn failed_to_set_sites_belong_to_the_row_scope() {
        for &scope in OptionScope::ALL {
            for row in options(scope) {
                for site in row.failed_to_set_at {
                    assert!(
                        site.scopes().contains(&scope),
                        "{}'s failed_to_set_at names {site:?}, which does not read its scope",
                        row.name
                    );
                }
            }
        }
    }

    #[test]
    fn a_load_data_table_or_column_option_list_reads_the_table_scope_and_every_from_files_row() {
        for site in [OptionSite::LoadDataTable, OptionSite::LoadDataColumn] {
            for row in options(OptionScope::LoadDataFromFiles) {
                assert!(lookup(OptionSite::Table, row.name).is_none());
                assert!(lookup(OptionSite::Column, row.name).is_none());
                assert!(!lookup(site, row.name).unwrap().fails_to_set_at(site));
            }
            assert!(!lookup(site, "description").unwrap().fails_to_set_at(site));
        }
        assert!(lookup(OptionSite::LoadDataFromFiles, "description").is_none());
        assert!(
            lookup(OptionSite::LoadDataTable, "kms_key_name")
                .unwrap()
                .fails_to_set_at(OptionSite::LoadDataTable)
        );
        assert!(
            !lookup(OptionSite::LoadDataColumn, "kms_key_name")
                .unwrap()
                .fails_to_set_at(OptionSite::LoadDataColumn)
        );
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
            reply_to(&format!(
                "LOAD DATA INTO sq_scratch.zz_load_target OPTIONS ({list}) FROM FILES (uris = \
                 ['gs://cloud-samples-data/bigquery/us-states/us-states.csv'], format = 'CSV')"
            ))
        };
        let rows = options(OptionScope::LoadDataFromFiles);
        assert_eq!(rows.len(), WELL_TYPED.len());
        for (row, well_typed) in rows.iter().zip(WELL_TYPED) {
            let name = row.name;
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
                    row.ty.coercion_target().unwrap(),
                    54 + name.len()
                ),
                "dry run 2026-10-21 against bigquerytest-503519: every FROM FILES name is typed \
                 at the table list with the type its own list gives it",
            );
        }
    }

    #[test]
    fn export_data_words_a_uri_mismatch_and_a_format_mismatch_differently() {
        assert!(
            lookup(OptionSite::ExportData, "uri")
                .unwrap()
                .fails_to_set_at(OptionSite::ExportData)
        );
        assert!(
            !lookup(OptionSite::ExportData, "format")
                .unwrap()
                .fails_to_set_at(OptionSite::ExportData)
        );
        assert!(lookup(OptionSite::ExportData, "uris").is_none());
        assert!(lookup(OptionSite::ExportData, "description").is_none());
    }

    #[test]
    fn lookup_is_case_insensitive_as_upstream_lower_cases_the_key() {
        assert!(lookup(OptionSite::Table, "DESCRIPTION").is_some());
        assert!(lookup(OptionSite::Column, "description").is_some());
        assert!(lookup(OptionSite::View, "kms_key_name").is_none());
        assert!(lookup(OptionSite::ViewColumn, "description").is_some());
        assert!(lookup(OptionSite::ViewColumn, "policy_tags").is_none());
        assert!(lookup(OptionSite::Table, "privacy_policy").is_none());
        assert!(lookup(OptionSite::Schema, "location").is_some());
        assert!(lookup(OptionSite::Table, "location").is_none());
    }

    #[test]
    fn a_connection_and_an_external_schema_lose_names_when_they_are_altered() {
        for name in ["description", "friendly_name", "use_longest_match"] {
            assert!(lookup(OptionSite::Connection, name).is_some());
            assert!(lookup(OptionSite::AlterConnection, name).is_some());
            assert!(lookup(OptionSite::ExternalSchema, name).is_some());
            assert!(lookup(OptionSite::AlterExternalSchema, name).is_some());
        }
        assert!(lookup(OptionSite::Connection, "connection_type").is_some());
        assert!(lookup(OptionSite::AlterConnection, "connection_type").is_none());
        assert!(lookup(OptionSite::ExternalSchema, "external_source").is_some());
        assert!(lookup(OptionSite::AlterExternalSchema, "external_source").is_none());
        assert!(lookup(OptionSite::ExternalSchema, "location").is_some());
        assert!(lookup(OptionSite::AlterExternalSchema, "location").is_none());
        for name in ["labels", "tags"] {
            assert!(lookup(OptionSite::ExternalSchema, name).is_some());
            assert!(lookup(OptionSite::Connection, name).is_none());
        }
    }

    #[test]
    fn an_external_schema_is_not_a_schema_and_undrop_admits_two_names() {
        for name in [
            "default_kms_key_name",
            "default_partition_expiration_days",
            "default_rounding_mode",
            "default_table_expiration_days",
            "failover_reservation",
            "is_case_insensitive",
            "max_time_travel_hours",
            "primary_replica",
            "replica_kms_key",
            "storage_billing_model",
        ] {
            assert!(lookup(OptionSite::Schema, name).is_some());
            assert!(
                lookup(OptionSite::ExternalSchema, name).is_none(),
                "{name} answered `Unknown option: {name} at [1:45]` under a CREATE EXTERNAL \
                 SCHEMA (dry runs 2026-09-17)"
            );
        }
        assert_eq!(options(OptionScope::UndropSchema).len(), 2);
        assert!(lookup(OptionSite::UndropSchema, "location").is_some());
        assert!(lookup(OptionSite::UndropSchema, "description").is_none());
        assert!(lookup(OptionSite::UndropSchema, "external_source").is_none());
    }

    #[test]
    fn only_location_fails_to_set_in_the_namespace_lists() {
        for site in [OptionSite::ExternalSchema, OptionSite::UndropSchema] {
            assert!(lookup(site, "location").unwrap().fails_to_set_at(site));
        }
        assert!(
            !lookup(OptionSite::ExternalSchema, "external_source")
                .unwrap()
                .fails_to_set_at(OptionSite::ExternalSchema)
        );
        assert!(
            !lookup(OptionSite::Connection, "connection_type")
                .unwrap()
                .fails_to_set_at(OptionSite::Connection)
        );
    }

    #[test]
    fn the_two_sentences_are_measured_per_pair() {
        let kms = lookup(OptionSite::Table, "kms_key_name").unwrap();
        assert!(kms.fails_to_set_at(OptionSite::Table));
        assert!(!kms.fails_to_set_at(OptionSite::Column));
        let exp = lookup(OptionSite::Table, "expiration_timestamp").unwrap();
        assert!(!exp.fails_to_set_at(OptionSite::Table));
        assert!(exp.fails_to_set_at(OptionSite::AlterTableSetOptions));
    }
}

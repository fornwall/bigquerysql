use super::{ACCEPTED, assert_divergences, assert_outcomes, assert_product_restrictions, catalog};
use bigquerysql::{AnalyzeOptions, QueryParameters, Type, analyze_with};

#[test]
fn tablesample_size_and_partition_rules_are_upstreams() {
    assert_outcomes(&[
        (
            "SELECT x FROM t TABLESAMPLE SYSTEM (1.5 ROWS)",
            "ROWS expects an integer literal or parameter at [1:37]",
        ),
        (
            "SELECT x FROM t TABLESAMPLE SYSTEM (101 PERCENT)",
            "PERCENT value must be in the range [0, 100] at [1:37]",
        ),
        (
            "SELECT x FROM t TABLESAMPLE SYSTEM (1 PERCENT PARTITION BY x)",
            "The TABLESAMPLE SYSTEM method does not support PARTITION BY. Remove \
             PARTITION BY, or use the TABLESAMPLE RESERVOIR method at [1:47]",
        ),
    ]);
}

#[test]
fn tablesample_takes_parameters_for_its_size_and_seed() {
    let options = AnalyzeOptions::default().with_query_parameters(QueryParameters::named([
        ("rows", Type::Uint32),
        ("repeat", Type::Int64),
        ("percent", Type::Float64),
    ]));
    // An integer parameter is a legal ROWS size and REPEATABLE seed, so only the method is refused.
    let refused = analyze_with(
        "SELECT x FROM t TABLESAMPLE RESERVOIR (@rows ROWS) REPEATABLE(@repeat)",
        &catalog(),
        &options,
    )
    .expect_err("BigQuery has neither the RESERVOIR method nor a REPEATABLE clause");
    assert_eq!(
        refused.to_string(),
        "Unsupported sampling method RESERVOIR for TABLESAMPLE."
    );

    let dump = analyze_with(
        "SELECT x FROM t TABLESAMPLE SYSTEM (@percent PERCENT)",
        &catalog(),
        &options,
    )
    .expect("a DOUBLE parameter is a legal percentage")
    .statement()
    .debug_string();
    assert!(
        dump.contains("size: Parameter(@percent) [FLOAT64]"),
        "{dump}"
    );
}

// The method answers first, then the units, then REPEATABLE, then WITH WEIGHT.
#[test]
fn bigquery_tablesample_restrictions_answer_in_order() {
    assert_product_restrictions(&[
        (
            "SELECT x FROM t TABLESAMPLE RESERVOIR (1 ROWS) WITH WEIGHT REPEATABLE(1)",
            "Unsupported sampling method RESERVOIR for TABLESAMPLE.",
        ),
        (
            "SELECT Value, w FROM KeyValue TABLESAMPLE RESERVOIR \
             (10 ROWS PARTITION BY Value) WITH WEIGHT AS w REPEATABLE(7)",
            "Unsupported sampling method RESERVOIR for TABLESAMPLE.",
        ),
        (
            "SELECT x FROM t TABLESAMPLE SYSTEM (1 ROWS) WITH WEIGHT REPEATABLE(1)",
            "Units for SYSTEM sampling must be PERCENT.",
        ),
        (
            "SELECT x FROM t TABLESAMPLE SYSTEM (1 PERCENT) WITH WEIGHT REPEATABLE(1)",
            "REPEATABLE clause is unsupported.",
        ),
        (
            "SELECT x FROM t TABLESAMPLE SYSTEM (1 PERCENT) WITH WEIGHT",
            "WITH WEIGHT is unsupported with TABLESAMPLE.",
        ),
        (
            "SELECT a FROM (SELECT 1 AS a) TABLESAMPLE SYSTEM (1 PERCENT)",
            "TABLESAMPLE SYSTEM can only be applied directly to base tables.",
        ),
    ]);
}

#[test]
fn a_table_subquery_resolves_before_its_sample_or_pivot_is_refused() {
    assert_outcomes(&[
        (
            "SELECT 1 FROM (SELECT nosuchcol FROM KeyValue) TABLESAMPLE SYSTEM (1 PERCENT)",
            "Unrecognized name: nosuchcol at [1:23]",
        ),
        (
            "SELECT 1 FROM (SELECT nosuchcol FROM KeyValue) PIVOT(SUM(Key) FOR Key IN (1))",
            "Unrecognized name: nosuchcol at [1:23]",
        ),
    ]);
}

const RESERVED_PARTITION: &str = "Invalid field name \"_partition_zz\". Field names are not \
    allowed to start with the (case-insensitive) prefixes _PARTITION, _TABLE_, _FILE_, \
    _ROW_TIMESTAMP, __ROOT__, _COLIDENTIFIER, and __DREMEL_PK_MERGED_STRUCT_";

const AGGREGATION_THRESHOLD: &str = "SELECT WITH AGGREGATION_THRESHOLD must query at least one \
    table with privacy policy or specify threshold and privacy_unit_column options.";

#[test]
fn a_view_body_refuses_only_the_reservoir_sampling_method() {
    const BERNOULLI: &str = "Unsupported sampling method BERNOULLI for TABLESAMPLE.";
    const ZZBOGUS: &str = "Unsupported sampling method ZZBOGUS for TABLESAMPLE.";
    const POISSON: &str = "Unsupported sampling method POISSON for TABLESAMPLE.";
    // A materialized view body is exempt from nothing: BigQuery answers `Materialized view query
    // cannot use TABLESAMPLE operator.` there.
    assert_outcomes(&[
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS \
                  SELECT name AS x FROM sq_scratch.gt_person TABLESAMPLE SYSTEM (10 PERCENT)",
            ACCEPTED,
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS \
                  SELECT name AS x FROM sq_scratch.gt_person TABLESAMPLE reservoir (1 ROWS)",
            "Unsupported sampling method RESERVOIR for TABLESAMPLE.",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS \
                  SELECT name AS x FROM sq_scratch.gt_person TABLESAMPLE ReSeRvOiR (1 ROWS)",
            "Unsupported sampling method RESERVOIR for TABLESAMPLE.",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT name AS _partition_zz \
                  FROM sq_scratch.gt_person TABLESAMPLE RESERVOIR (1 ROWS)",
            "Unsupported sampling method RESERVOIR for TABLESAMPLE.",
        ),
        (
            "SELECT name AS x FROM sq_scratch.gt_person TABLESAMPLE BERNOULLI (10 PERCENT)",
            BERNOULLI,
        ),
        (
            "SELECT name AS x FROM sq_scratch.gt_person TABLESAMPLE ZZBOGUS (10 PERCENT)",
            ZZBOGUS,
        ),
        (
            "CREATE TABLE sq_scratch.zz_x22_t AS SELECT name AS x \
                  FROM sq_scratch.gt_person TABLESAMPLE BERNOULLI (10 PERCENT)",
            BERNOULLI,
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT x \
                  FROM (SELECT name AS x FROM sq_scratch.gt_person) \
                  TABLESAMPLE RESERVOIR (1 ROWS)",
            "Unsupported sampling method RESERVOIR for TABLESAMPLE.",
        ),
        (
            "SELECT name AS x FROM sq_scratch.gt_person TABLESAMPLE POISSON (10 PERCENT)",
            POISSON,
        ),
        (
            "SELECT name AS x FROM sq_scratch.gt_person TABLESAMPLE zz_bogus (10 PERCENT)",
            "Unsupported sampling method ZZ_BOGUS for TABLESAMPLE.",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT name AS x \
                  FROM sq_scratch.gt_person TABLESAMPLE BERNOULLI (10 PERCENT)",
            ACCEPTED,
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT name AS x \
                  FROM sq_scratch.gt_person TABLESAMPLE ZZBOGUS (10 PERCENT)",
            ACCEPTED,
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT name AS x \
                  FROM sq_scratch.gt_person TABLESAMPLE POISSON (10 PERCENT)",
            ACCEPTED,
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT name AS x \
                  FROM sq_scratch.gt_person TABLESAMPLE reservoir_zz (1 ROWS)",
            ACCEPTED,
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT name AS x \
                  FROM sq_scratch.gt_person TABLESAMPLE zzreservoir (1 ROWS)",
            ACCEPTED,
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT x \
                  FROM (SELECT name AS x FROM sq_scratch.gt_person) \
                  TABLESAMPLE BERNOULLI (10 PERCENT)",
            ACCEPTED,
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT name AS _partition_zz \
                  FROM sq_scratch.gt_person TABLESAMPLE BERNOULLI (10 PERCENT)",
            RESERVED_PARTITION,
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v OPTIONS(use_longest_match = true) \
                  AS SELECT name AS x FROM sq_scratch.gt_person \
                  TABLESAMPLE BERNOULLI (10 PERCENT)",
            "Unsupported option 'use_longest_match' in table OPTIONS",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT AS VALUE STRUCT(name AS a) \
                  FROM sq_scratch.gt_person TABLESAMPLE BERNOULLI (10 PERCENT)",
            "CREATE VIEW AS SELECT AS [VALUE|STRUCT] is unsupported",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT COLLATE(name,'binary') AS x \
                  FROM sq_scratch.gt_person TABLESAMPLE BERNOULLI (10 PERCENT)",
            "Collation 'binary' is unsupported.",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT COLLATE(name,'aa') AS x \
                  FROM sq_scratch.gt_person TABLESAMPLE BERNOULLI (10 PERCENT)",
            "Collation 'aa' is unsupported.",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT name AS `bad!name` \
                  FROM sq_scratch.gt_person TABLESAMPLE BERNOULLI (10 PERCENT)",
            "Illegal field name: bad!name",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT WITH AGGREGATION_THRESHOLD \
                  COUNT(*) AS c FROM sq_scratch.gt_person TABLESAMPLE BERNOULLI (10 PERCENT)",
            AGGREGATION_THRESHOLD,
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT SAFE.COUNT(*) AS c \
                  FROM sq_scratch.gt_person TABLESAMPLE BERNOULLI (10 PERCENT)",
            ACCEPTED,
        ),
        (
            "CREATE TABLE sq_scratch.zz_x22_t AS SELECT AS VALUE name \
                  FROM sq_scratch.gt_person TABLESAMPLE POISSON (10 PERCENT)",
            "CREATE TABLE AS SELECT AS [VALUE|STRUCT] is unsupported",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT COLLATE(name,'binary') AS x \
                  FROM sq_scratch.gt_person TABLESAMPLE RESERVOIR (1 ROWS)",
            "Unsupported sampling method RESERVOIR for TABLESAMPLE.",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT name AS `bad!name` \
                  FROM sq_scratch.gt_person TABLESAMPLE RESERVOIR (1 ROWS)",
            "Unsupported sampling method RESERVOIR for TABLESAMPLE.",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT WITH AGGREGATION_THRESHOLD \
                  COUNT(*) AS c FROM sq_scratch.gt_person TABLESAMPLE RESERVOIR (1 ROWS)",
            "Unsupported sampling method RESERVOIR for TABLESAMPLE.",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT SAFE.COUNT(*) AS c \
                  FROM sq_scratch.gt_person TABLESAMPLE RESERVOIR (1 ROWS)",
            "Unsupported sampling method RESERVOIR for TABLESAMPLE.",
        ),
    ]);
    // BigQuery refuses "Unsupported sampling method RESERVOIR for TABLESAMPLE." ahead of the value-table rule and every other method behind
    // it; this analyzer checks the value table first.
    assert_divergences(&[
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT AS VALUE STRUCT(name AS a) \
                FROM sq_scratch.gt_person TABLESAMPLE RESERVOIR (1 ROWS)",
            "CREATE VIEW AS SELECT AS [VALUE|STRUCT] is unsupported",
            "Unsupported sampling method RESERVOIR for TABLESAMPLE.",
        ),
        (
            "CREATE TABLE sq_scratch.zz_x22_t AS SELECT AS VALUE name \
                FROM sq_scratch.gt_person TABLESAMPLE RESERVOIR (1 ROWS)",
            "CREATE TABLE AS SELECT AS [VALUE|STRUCT] is unsupported",
            "Unsupported sampling method RESERVOIR for TABLESAMPLE.",
        ),
    ]);
}

#[test]
fn a_temporary_view_is_refused_after_its_sampling_method_and_before_its_sampling_shape() {
    // Measured 2026-12-05.
    const TEMP_VIEW: &str = "CREATE TEMP VIEW is unsupported";
    assert_outcomes(&[
        (
            "CREATE TEMP VIEW sq_scratch.zz_x22_v AS SELECT name AS x \
                FROM sq_scratch.gt_person TABLESAMPLE RESERVOIR (1 ROWS)",
            "Unsupported sampling method RESERVOIR for TABLESAMPLE.",
        ),
        (
            "CREATE TEMP VIEW sq_scratch.zz_x22_v AS SELECT name AS x \
                FROM sq_scratch.gt_person TABLESAMPLE SYSTEM (10 PERCENT)",
            TEMP_VIEW,
        ),
        (
            "CREATE TEMP VIEW sq_scratch.zz_x22_v AS SELECT name AS x \
                FROM sq_scratch.gt_person TABLESAMPLE BERNOULLI (10 PERCENT)",
            TEMP_VIEW,
        ),
        (
            "CREATE TEMP VIEW sq_scratch.zz_x22_v AS SELECT name AS x \
                FROM sq_scratch.gt_person TABLESAMPLE SYSTEM (10 ROWS)",
            TEMP_VIEW,
        ),
        (
            "CREATE TEMP VIEW sq_scratch.zz_x22_v AS SELECT name AS x \
                FROM sq_scratch.gt_person TABLESAMPLE SYSTEM (10 PERCENT) REPEATABLE (1)",
            TEMP_VIEW,
        ),
        (
            "CREATE TEMP VIEW sq_scratch.zz_x22_v AS SELECT name AS x \
                FROM sq_scratch.gt_person TABLESAMPLE SYSTEM (10 PERCENT) WITH WEIGHT",
            TEMP_VIEW,
        ),
    ]);
}

#[test]
fn a_view_body_skips_tablesample_shape_rules() {
    const UNITS: &str = "Units for SYSTEM sampling must be PERCENT.";
    const REPEATABLE: &str = "REPEATABLE clause is unsupported.";
    const WEIGHT: &str = "WITH WEIGHT is unsupported with TABLESAMPLE.";
    const BASE_TABLES: &str = "TABLESAMPLE SYSTEM can only be applied directly to base tables.";
    assert_outcomes(&[
        (
            "SELECT name AS x FROM sq_scratch.gt_person TABLESAMPLE SYSTEM (10 ROWS)",
            UNITS,
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS \
                  SELECT name AS x FROM sq_scratch.gt_person TABLESAMPLE SYSTEM (10 ROWS)",
            ACCEPTED,
        ),
        (
            "SELECT name AS x FROM sq_scratch.gt_person \
                  TABLESAMPLE SYSTEM (10 PERCENT) REPEATABLE (1)",
            REPEATABLE,
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT name AS x FROM sq_scratch.gt_person \
                  TABLESAMPLE SYSTEM (10 PERCENT) REPEATABLE (1)",
            ACCEPTED,
        ),
        (
            "SELECT name AS x FROM sq_scratch.gt_person \
                  TABLESAMPLE SYSTEM (10 PERCENT) WITH WEIGHT",
            WEIGHT,
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT name AS x FROM sq_scratch.gt_person \
                  TABLESAMPLE SYSTEM (10 PERCENT) WITH WEIGHT",
            ACCEPTED,
        ),
        (
            "SELECT x FROM (SELECT 1 AS x) TABLESAMPLE SYSTEM (10 PERCENT)",
            BASE_TABLES,
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS \
                  SELECT x FROM (SELECT 1 AS x) TABLESAMPLE SYSTEM (10 PERCENT)",
            ACCEPTED,
        ),
        (
            "SELECT name AS x FROM sq_scratch.gt_person TABLESAMPLE RESERVOIR (1 ROWS)",
            "Unsupported sampling method RESERVOIR for TABLESAMPLE.",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS \
                  SELECT name AS x FROM sq_scratch.gt_person TABLESAMPLE RESERVOIR (1 ROWS)",
            "Unsupported sampling method RESERVOIR for TABLESAMPLE.",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT name AS x FROM sq_scratch.gt_person \
                  TABLESAMPLE RESERVOIR (10 PERCENT) WITH WEIGHT",
            "Unsupported sampling method RESERVOIR for TABLESAMPLE.",
        ),
        (
            "CREATE TABLE sq_scratch.zz_x22_t AS \
                  SELECT name AS x FROM sq_scratch.gt_person TABLESAMPLE SYSTEM (10 ROWS)",
            UNITS,
        ),
        (
            "CREATE TABLE sq_scratch.zz_x22_t AS \
                  SELECT x FROM (SELECT 1 AS x) TABLESAMPLE SYSTEM (10 PERCENT)",
            BASE_TABLES,
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT AS VALUE STRUCT(name AS a) \
                  FROM sq_scratch.gt_person TABLESAMPLE SYSTEM (10 ROWS)",
            "CREATE VIEW AS SELECT AS [VALUE|STRUCT] is unsupported",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT COLLATE(name,'binary') AS x \
                  FROM sq_scratch.gt_person TABLESAMPLE SYSTEM (10 ROWS)",
            "Collation 'binary' is unsupported.",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT name AS `bad!name` \
                  FROM sq_scratch.gt_person TABLESAMPLE SYSTEM (10 ROWS)",
            "Illegal field name: bad!name",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT WITH AGGREGATION_THRESHOLD \
                  COUNT(*) AS c FROM sq_scratch.gt_person TABLESAMPLE SYSTEM (10 ROWS)",
            AGGREGATION_THRESHOLD,
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT name AS _partition_zz \
                  FROM sq_scratch.gt_person TABLESAMPLE SYSTEM (10 ROWS)",
            RESERVED_PARTITION,
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT 1 AS x FROM sq_scratch.gt_person \
                  TABLESAMPLE SYSTEM (10 ROWS), (SELECT COLLATE('a','binary') AS c)",
            ACCEPTED,
        ),
    ]);
}

#[test]
fn a_sampling_method_is_checked_before_ddl_rules_and_its_shape_after() {
    const UNITS: &str = "Units for SYSTEM sampling must be PERCENT.";
    assert_outcomes(&[
        (
            "CREATE TABLE sq_scratch.zz_w39 AS SELECT AS VALUE name \
                  FROM sq_scratch.gt_person TABLESAMPLE SYSTEM (10 ROWS)",
            "CREATE TABLE AS SELECT AS [VALUE|STRUCT] is unsupported",
        ),
        (
            "CREATE TABLE sq_scratch.zz_w39 (x STRING) PARTITION BY x \
                  AS SELECT name AS x FROM sq_scratch.gt_person \
                  TABLESAMPLE SYSTEM (10 ROWS)",
            "PARTITION BY expression must be DATE(<timestamp_column>), \
                   DATE(<datetime_column>), \
                   DATETIME_TRUNC(<datetime_column>, DAY/HOUR/MONTH/YEAR), a DATE column, \
                   TIMESTAMP_TRUNC(<timestamp_column>, DAY/HOUR/MONTH/YEAR), \
                   DATE_TRUNC(<date_column>, MONTH/YEAR), or \
                   RANGE_BUCKET(<int64_column>, GENERATE_ARRAY(<int64_value>, \
                   <int64_value>[, <int64_value>]))",
        ),
        (
            "CREATE TABLE sq_scratch.zz_w39 CLUSTER BY UPPER(x) \
                  AS SELECT name AS x FROM sq_scratch.gt_person \
                  TABLESAMPLE SYSTEM (10 ROWS)",
            "Entries in the CLUSTER BY clause must be column names",
        ),
        (
            "CREATE TABLE sq_scratch.zz_w39 (x STRING, PRIMARY KEY (x)) \
                  AS SELECT name AS x FROM sq_scratch.gt_person \
                  TABLESAMPLE SYSTEM (10 ROWS)",
            "Enforcement of primary keys is not supported",
        ),
        (
            "CREATE TABLE sq_scratch.zz_w39 (x STRING) \
                  OPTIONS(use_longest_match = true) \
                  AS SELECT name AS x FROM sq_scratch.gt_person \
                  TABLESAMPLE SYSTEM (10 ROWS)",
            "Unsupported option 'use_longest_match' in table OPTIONS",
        ),
        (
            "CREATE TABLE sq_scratch.zz_w39 (x STRING) \
                  OPTIONS(require_partition_filter = true) \
                  AS SELECT name AS x FROM sq_scratch.gt_person \
                  TABLESAMPLE SYSTEM (10 ROWS)",
            "require_partition_filter value in table OPTIONS is only supported for \
                   a CREATE TABLE statement with a PARTITION BY clause",
        ),
        (
            "CREATE TABLE sq_scratch.zz_w39 (x STRING, y ARRAY<INT64> NOT NULL) \
                  AS SELECT name AS x, [1] AS y FROM sq_scratch.gt_person \
                  TABLESAMPLE SYSTEM (10 ROWS)",
            "NOT NULL cannot be applied to ARRAY field 'y'. NULL arrays are always \
                   stored as an empty array.",
        ),
        (
            "CREATE TABLE sq_scratch.zz_w39 (`bad!name` STRING) \
                  AS SELECT name AS `bad!name` FROM sq_scratch.gt_person \
                  TABLESAMPLE SYSTEM (10 ROWS)",
            "Illegal field name: bad!name",
        ),
        (
            "CREATE TABLE sq_scratch.zz_w39 (x STRING, PRIMARY KEY () NOT ENFORCED) \
                  AS SELECT name AS x FROM sq_scratch.gt_person \
                  TABLESAMPLE SYSTEM (10 ROWS)",
            UNITS,
        ),
        (
            "CREATE TABLE sq_scratch.zz_w39 (_partition_zz STRING) \
                  AS SELECT name AS _partition_zz FROM sq_scratch.gt_person \
                  TABLESAMPLE SYSTEM (10 ROWS)",
            UNITS,
        ),
        (
            "CREATE TABLE sq_scratch.zz_w39 (x BYTES) CLUSTER BY x \
                  AS SELECT CAST(name AS BYTES) AS x FROM sq_scratch.gt_person \
                  TABLESAMPLE SYSTEM (10 ROWS)",
            UNITS,
        ),
        (
            "CREATE TABLE sq_scratch.zz_w39 AS SELECT SAFE.COUNT(*) AS c \
                  FROM sq_scratch.gt_person TABLESAMPLE SYSTEM (10 ROWS)",
            UNITS,
        ),
        (
            "CREATE TABLE sq_scratch.zz_w39 (`bad!name` STRING) \
                  AS SELECT name AS `bad!name` FROM sq_scratch.gt_person \
                  TABLESAMPLE RESERVOIR (1 ROWS)",
            "Unsupported sampling method RESERVOIR for TABLESAMPLE.",
        ),
        (
            "SELECT name FROM sq_scratch.gt_person TABLESAMPLE SYSTEM (1 PERCENT) \
                  REPEATABLE(1)",
            "REPEATABLE clause is unsupported.",
        ),
        (
            "SELECT name FROM sq_scratch.gt_person TABLESAMPLE SYSTEM (1 PERCENT) \
                  WITH WEIGHT",
            "WITH WEIGHT is unsupported with TABLESAMPLE.",
        ),
        (
            "CREATE TABLE sq_scratch.zz_w39 AS SELECT COLLATE(name,'binary') AS x \
                  FROM sq_scratch.gt_person TABLESAMPLE SYSTEM (1 PERCENT) REPEATABLE(1)",
            "Collation 'binary' is unsupported.",
        ),
        (
            "CREATE TABLE sq_scratch.zz_w39 AS SELECT COLLATE(name,'binary') AS x \
                  FROM sq_scratch.gt_person TABLESAMPLE SYSTEM (1 PERCENT) WITH WEIGHT",
            "Collation 'binary' is unsupported.",
        ),
    ]);
}

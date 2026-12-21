use super::{ACCEPTED, assert_bigquery_restrictions, assert_outcomes, resolved};

#[test]
fn a_materialized_view_resolves_like_a_view() {
    assert_eq!(
        resolved(
            "CREATE OR REPLACE MATERIALIZED VIEW mv OPTIONS(description = 'd') \
             AS SELECT Key AS k FROM KeyValue"
        ),
        "\
CreateMaterializedViewStmt
  name_path: mv
  create_mode: CREATE_OR_REPLACE
  option_list:
    description := Literal(String(\"d\")) [STRING]
  output_columns:
    k := KeyValue.Key#1 [INT64]
  ColumnDefinition k [INT64] := mv.k#3
  sql: SELECT Key AS k FROM KeyValue
  query:
    ProjectScan [KeyValue.Key#1]
      TableScan(KeyValue) [KeyValue.Key#1] column_index_list=[0]
",
    );
}

#[test]
fn a_recursive_view_resolves_its_body_and_is_then_refused() {
    // Measured 2026-12-05: the body's own errors, a statement hint, RESERVOIR sampling, SIMPLE
    // path mode and a materialized view's column list answer first; option values,
    // partitioning, clustering, output names and the body's later rules answer after.
    const RECURSIVE: &str = "CREATE RECURSIVE VIEW is not supported.";
    const MATERIALIZED: &str = "CREATE MATERIALIZED RECURSIVE VIEW is not supported.";
    assert_bigquery_restrictions(&[
        ("CREATE RECURSIVE VIEW a.b AS SELECT 1 AS n", RECURSIVE),
        (
            "CREATE OR REPLACE RECURSIVE VIEW a.b AS SELECT 1 AS n",
            RECURSIVE,
        ),
        (
            "CREATE RECURSIVE VIEW a.b AS \
             SELECT 1 AS n UNION ALL SELECT n + 1 FROM a.b WHERE n < 3",
            RECURSIVE,
        ),
        (
            "CREATE RECURSIVE VIEW a AS \
             (WITH RECURSIVE a AS (SELECT 1 AS n UNION ALL SELECT n + 1 FROM a) \
              SELECT n AS view_n FROM a)",
            RECURSIVE,
        ),
        (
            "CREATE RECURSIVE VIEW a.b AS SELECT 1 AS `_PARTITIONTIME`",
            RECURSIVE,
        ),
        (
            "CREATE RECURSIVE VIEW a.b AS SELECT 1 AS `bad!name`",
            RECURSIVE,
        ),
        (
            "CREATE RECURSIVE VIEW a.b AS SELECT STRUCT(1 AS a, 2 AS a) AS s",
            RECURSIVE,
        ),
        (
            "CREATE RECURSIVE VIEW a.b AS SELECT COLLATE('a', 'und:cs') AS s",
            RECURSIVE,
        ),
        (
            "CREATE RECURSIVE VIEW a.b OPTIONS (use_longest_match = true) AS SELECT 1 AS x",
            RECURSIVE,
        ),
        (
            "CREATE MATERIALIZED RECURSIVE VIEW a.b AS \
             SELECT 1 AS n UNION ALL SELECT n + 1 FROM a.b WHERE n < 3",
            MATERIALIZED,
        ),
        (
            "CREATE MATERIALIZED RECURSIVE VIEW a.b PARTITION BY label AS SELECT label FROM t",
            MATERIALIZED,
        ),
        (
            "CREATE MATERIALIZED RECURSIVE VIEW a.b CLUSTER BY x, x AS SELECT x FROM t",
            MATERIALIZED,
        ),
        (
            "CREATE MATERIALIZED RECURSIVE VIEW a.b \
             OPTIONS (allow_non_incremental_definition = TRUE) AS SELECT x FROM t ORDER BY x",
            MATERIALIZED,
        ),
        (
            "CREATE MATERIALIZED RECURSIVE VIEW a.b AS SELECT RAND() AS r",
            MATERIALIZED,
        ),
    ]);
    assert_outcomes(&[
        (
            "@{hint=1} CREATE RECURSIVE VIEW a.b AS SELECT 1 AS x",
            "Hints (@{...}) are unsupported.",
        ),
        (
            "CREATE RECURSIVE VIEW a.b AS SELECT x FROM t TABLESAMPLE RESERVOIR (10 ROWS)",
            "Unsupported sampling method RESERVOIR for TABLESAMPLE.",
        ),
        (
            "CREATE MATERIALIZED RECURSIVE VIEW a.b (n) AS SELECT 1 AS n",
            "Explicit column lists not supported for MATERIALIZED VIEW",
        ),
        (
            "CREATE RECURSIVE VIEW a.b (x) AS SELECT 1 AS x UNION ALL \
             SELECT undefined_fn() FROM a.b WHERE x < 3",
            "Function not found: undefined_fn at [1:65]",
        ),
    ]);
}

#[test]
fn create_approx_view_is_refused_before_resolution() {
    assert_bigquery_restrictions(&[
        (
            "CREATE APPROX VIEW v AS SELECT 1 AS a",
            "CREATE APPROX VIEW is not supported",
        ),
        (
            "CREATE OR REPLACE APPROX VIEW IF NOT EXISTS v AS SELECT 1 AS a",
            "CREATE APPROX VIEW is not supported",
        ),
        (
            "CREATE APPROX VIEW v AS SELECT no_such_column FROM KeyValue",
            "CREATE APPROX VIEW is not supported",
        ),
        (
            "CREATE APPROX VIEW v (a) AS SELECT 1",
            "CREATE APPROX VIEW is not supported",
        ),
    ]);
}

#[test]
fn a_view_reports_body_errors_before_option_errors() {
    const OPTION: &str = "Unsupported option 'use_longest_match' in table OPTIONS";
    const DUPLICATE: &str = "'friendly_name' is specified more than once in table OPTIONS";
    assert_outcomes(&[
        (
            "CREATE VIEW sq_scratch.zz_x22_v OPTIONS(use_longest_match = true) \
                  AS SELECT AS VALUE STRUCT(1 AS a)",
            "CREATE VIEW AS SELECT AS [VALUE|STRUCT] is unsupported",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v OPTIONS(use_longest_match = true) \
                  AS SELECT name AS x FROM sq_scratch.gt_person TABLESAMPLE RESERVOIR (1 ROWS)",
            "Unsupported sampling method RESERVOIR for TABLESAMPLE.",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v OPTIONS(use_longest_match = true) \
                  AS SELECT COLLATE('a','binary') AS x",
            "Collation 'binary' is unsupported.",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v \
                  OPTIONS(friendly_name = 'a', friendly_name = 'b') \
                  AS SELECT COLLATE('a','binary') AS x",
            "Collation 'binary' is unsupported.",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v OPTIONS(use_longest_match = true) \
                  AS SELECT 1 AS `bad!name`",
            "Illegal field name: bad!name",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v \
                  OPTIONS(friendly_name = 'a', friendly_name = 'b') \
                  AS SELECT 1 AS `bad!name`",
            "Illegal field name: bad!name",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v OPTIONS(use_longest_match = true) \
                  AS SELECT STRUCT(1 AS `bad!name`) AS s",
            "Illegal field name: bad!name",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v (_partition_zz) \
                  OPTIONS(use_longest_match = true) AS SELECT 1 AS x",
            OPTION,
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v OPTIONS(use_longest_match = true) \
                  AS SELECT WITH AGGREGATION_THRESHOLD COUNT(*) AS c FROM (SELECT 1 AS uid)",
            "SELECT WITH AGGREGATION_THRESHOLD must query at least one table with \
                   privacy policy or specify threshold and privacy_unit_column options.",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v OPTIONS(use_longest_match = true) \
                  AS SELECT WITH AGGREGATION_THRESHOLD \
                  OPTIONS(max_groups_contributed=2, threshold=1, privacy_unit_column=uid) \
                  COUNT(*) AS c FROM (SELECT 1 AS uid)",
            "Unsupported option for SELECT WITH AGGREGATION_THRESHOLD: \
                   max_groups_contributed",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v OPTIONS(use_longest_match = true) \
                  AS SELECT 1 AS x FROM (SELECT COLLATE('a','binary') AS c)",
            OPTION,
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v OPTIONS(use_longest_match = true) \
                  AS SELECT ARRAY_AGG(DISTINCT y) OVER () AS a FROM (SELECT 1 AS y)",
            OPTION,
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v OPTIONS(use_longest_match = true) \
                  AS SELECT SAFE.COUNT(*) AS c FROM (SELECT 1 AS y)",
            OPTION,
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v OPTIONS(use_longest_match = true) \
                  AS SELECT 1 AS _partition_zz",
            OPTION,
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v \
                  OPTIONS(friendly_name = 'a', friendly_name = 'b') \
                  AS SELECT 1 AS _partition_zz",
            DUPLICATE,
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v OPTIONS(use_longest_match = true) \
                  AS SELECT 1 AS x",
            OPTION,
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v OPTIONS(zzz_nope = 1) \
                  AS SELECT COLLATE('a','binary') AS x",
            "Unknown option: zzz_nope at [1:41]",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v OPTIONS(use_longest_match = true) \
                  AS SELECT name AS x FROM sq_scratch.gt_person TABLESAMPLE SYSTEM (10 ROWS)",
            OPTION,
        ),
        (
            "CREATE TABLE sq_scratch.zz_x22_t OPTIONS(use_longest_match = true) \
                  AS SELECT COLLATE('a','binary') AS x",
            OPTION,
        ),
        (
            "CREATE TABLE sq_scratch.zz_x22_t OPTIONS(use_longest_match = true) \
                  AS SELECT 1 AS `bad!name`",
            OPTION,
        ),
        (
            "CREATE TABLE sq_scratch.zz_x22_t OPTIONS(use_longest_match = true) \
                  AS SELECT 1 AS _partition_zz",
            OPTION,
        ),
        (
            "CREATE TABLE sq_scratch.zz_x22_t OPTIONS(use_longest_match = true) \
                  AS SELECT name AS x FROM sq_scratch.gt_person TABLESAMPLE SYSTEM (10 ROWS)",
            OPTION,
        ),
    ]);
}

#[test]
fn a_view_body_allows_restricted_aggregate_calls() {
    assert_outcomes(&[
        (
            "SELECT SAFE.COUNT(*) AS c FROM (SELECT 1 AS y)",
            "SAFE is unsupported with aggregate function $count_star",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS \
             SELECT SAFE.COUNT(*) AS c FROM (SELECT 1 AS y)",
            ACCEPTED,
        ),
        (
            "SELECT SAFE.SUM(y) AS c FROM (SELECT 1 AS y)",
            "SAFE is unsupported with aggregate function sum",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT SAFE.SUM(y) AS c FROM (SELECT 1 AS y)",
            ACCEPTED,
        ),
        (
            "SELECT COUNT(DISTINCT s) AS c FROM (SELECT STRUCT(1 AS a) AS s)",
            "Aggregate functions with DISTINCT cannot be used with arguments of type STRUCT",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS \
             SELECT COUNT(DISTINCT s) AS c FROM (SELECT STRUCT(1 AS a) AS s)",
            ACCEPTED,
        ),
        (
            "SELECT COUNT(DISTINCT [y]) AS c FROM (SELECT 1 AS y)",
            "Aggregate functions with DISTINCT cannot be used with arguments of type ARRAY",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT COUNT(DISTINCT [y]) AS c \
             FROM (SELECT 1 AS y)",
            ACCEPTED,
        ),
        (
            "SELECT COUNT(DISTINCT s) OVER () AS c FROM (SELECT STRUCT(1 AS a) AS s)",
            "Analytic aggregate functions with DISTINCT cannot be used with arguments of \
             type STRUCT",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS \
             SELECT COUNT(DISTINCT s) OVER () AS c FROM (SELECT STRUCT(1 AS a) AS s)",
            ACCEPTED,
        ),
        (
            "SELECT COUNT(DISTINCT [y]) OVER () AS c FROM (SELECT 1 AS y)",
            "Analytic aggregate functions with DISTINCT cannot be used with arguments of \
             type ARRAY",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT COUNT(DISTINCT [y]) OVER () AS c \
             FROM (SELECT 1 AS y)",
            ACCEPTED,
        ),
        (
            "SELECT SUM(x HAVING MAX y) AS c FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
            "Unsupported having modifier in the aggregate function sum.",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT SUM(x HAVING MAX y) AS c \
             FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
            ACCEPTED,
        ),
        (
            "SELECT ARRAY_AGG(x HAVING MIN y) AS c FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
            "Unsupported having modifier in the aggregate function array_agg.",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT ARRAY_AGG(x HAVING MIN y) AS c \
             FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
            ACCEPTED,
        ),
        (
            "SELECT SAFE.COUNT(DISTINCT s) AS c FROM (SELECT STRUCT(1 AS a) AS s)",
            "SAFE is unsupported with aggregate function count",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS \
             SELECT SAFE.COUNT(DISTINCT s) AS c FROM (SELECT STRUCT(1 AS a) AS s)",
            ACCEPTED,
        ),
        (
            "CREATE OR REPLACE VIEW sq_scratch.zz_x22_v AS \
             SELECT SAFE.COUNT(*) AS c FROM (SELECT 1 AS y)",
            ACCEPTED,
        ),
        (
            "CREATE TABLE sq_scratch.zz_x22_t AS SELECT SAFE.COUNT(*) AS c FROM (SELECT 1 AS y)",
            "SAFE is unsupported with aggregate function $count_star",
        ),
        (
            "CREATE TABLE sq_scratch.zz_x22_t AS \
             SELECT COUNT(DISTINCT s) AS c FROM (SELECT STRUCT(1 AS a) AS s)",
            "Aggregate functions with DISTINCT cannot be used with arguments of type STRUCT",
        ),
        (
            "CREATE TABLE sq_scratch.zz_x22_t AS \
             SELECT COUNT(DISTINCT s) OVER () AS c FROM (SELECT STRUCT(1 AS a) AS s)",
            "Analytic aggregate functions with DISTINCT cannot be used with arguments of \
             type STRUCT",
        ),
        (
            "CREATE TABLE sq_scratch.zz_x22_t AS SELECT ARRAY_AGG(x HAVING MIN y) AS c \
             FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
            "Unsupported having modifier in the aggregate function array_agg.",
        ),
    ]);
}

#[test]
fn a_view_body_allows_analytic_distinct() {
    #[rustfmt::skip]
    assert_outcomes(&[
        (
            "SELECT ARRAY_AGG(DISTINCT y) OVER () AS a FROM (SELECT 1 AS y)",
            "Analytic function array_agg does not support DISTINCT.",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS \
             SELECT ARRAY_AGG(DISTINCT y) OVER () AS a FROM (SELECT 1 AS y)",
            ACCEPTED,
        ),
        (
            "CREATE VIEW IF NOT EXISTS sq_scratch.zz_x22_v AS \
             SELECT ARRAY_AGG(DISTINCT y) OVER () AS a FROM (SELECT 1 AS y)",
            ACCEPTED,
        ),
        (
            "SELECT BIT_AND(DISTINCT y) OVER () AS a FROM (SELECT 1 AS y)",
            "Analytic function bit_and does not support DISTINCT.",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS \
             SELECT BIT_AND(DISTINCT y) OVER () AS a FROM (SELECT 1 AS y)",
            ACCEPTED,
        ),
        (
            "SELECT STRING_AGG(DISTINCT s) OVER () AS a FROM (SELECT 'x' AS s)",
            "Analytic function string_agg does not support DISTINCT.",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS \
             SELECT STRING_AGG(DISTINCT s) OVER () AS a FROM (SELECT 'x' AS s)",
            ACCEPTED,
        ),
        (
            "SELECT LOGICAL_AND(DISTINCT b) OVER () AS a FROM (SELECT true AS b)",
            "Analytic function logical_and does not support DISTINCT.",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS \
             SELECT LOGICAL_AND(DISTINCT b) OVER () AS a FROM (SELECT true AS b)",
            ACCEPTED,
        ),
        (
            "SELECT COUNTIF(DISTINCT b) OVER () AS a FROM (SELECT true AS b)",
            "Analytic function countif does not support DISTINCT.",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS \
             SELECT COUNTIF(DISTINCT b) OVER () AS a FROM (SELECT true AS b)",
            ACCEPTED,
        ),
        (
            "SELECT APPROX_COUNT_DISTINCT(DISTINCT y) OVER () AS a FROM (SELECT 1 AS y)",
            "Analytic function approx_count_distinct does not support DISTINCT.",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS \
             SELECT APPROX_COUNT_DISTINCT(DISTINCT y) OVER () AS a FROM (SELECT 1 AS y)",
            ACCEPTED,
        ),
        (
            "SELECT APPROX_QUANTILES(DISTINCT y, 2) OVER () AS a FROM (SELECT 1 AS y)",
            "Analytic function approx_quantiles does not support DISTINCT.",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS \
             SELECT APPROX_QUANTILES(DISTINCT y, 2) OVER () AS a FROM (SELECT 1 AS y)",
            ACCEPTED,
        ),
        (
            "SELECT APPROX_TOP_COUNT(DISTINCT y, 2) OVER () AS a FROM (SELECT 1 AS y)",
            "Analytic function approx_top_count does not support DISTINCT.",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS \
             SELECT APPROX_TOP_COUNT(DISTINCT y, 2) OVER () AS a FROM (SELECT 1 AS y)",
            ACCEPTED,
        ),
        (
            "SELECT APPROX_TOP_SUM(DISTINCT y, y, 2) OVER () AS a FROM (SELECT 1 AS y)",
            "Analytic function approx_top_sum does not support DISTINCT.",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS \
             SELECT APPROX_TOP_SUM(DISTINCT y, y, 2) OVER () AS a FROM (SELECT 1 AS y)",
            ACCEPTED,
        ),
        (
            "CREATE TABLE sq_scratch.zz_x22_t AS \
             SELECT BIT_AND(DISTINCT y) OVER () AS a FROM (SELECT 1 AS y)",
            "Analytic function bit_and does not support DISTINCT.",
        ),
        ("SELECT COUNT(DISTINCT y) OVER () AS a FROM (SELECT 1 AS y)", ACCEPTED),
        ("SELECT MIN(DISTINCT y) OVER () AS a FROM (SELECT 1 AS y)", ACCEPTED),
        (
            "SELECT ANY_VALUE(x HAVING MAX y) AS c FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
            ACCEPTED,
        ),
        (
            "SELECT HLL_COUNT.MERGE(DISTINCT b) OVER () AS a \
             FROM (SELECT CAST(NULL AS BYTES) AS b)",
            "Analytic function merge does not support DISTINCT.",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS \
             SELECT HLL_COUNT.MERGE(DISTINCT b) OVER () AS a \
             FROM (SELECT CAST(NULL AS BYTES) AS b)",
            ACCEPTED,
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS \
             SELECT SAFE.HLL_COUNT.INIT(x) OVER () AS a FROM (SELECT 1 AS x)",
            ACCEPTED,
        ),
    ]);
}

#[test]
fn a_view_body_keeps_threshold_and_positioned_errors() {
    assert_outcomes(&[
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS \
             SELECT WITH AGGREGATION_THRESHOLD COUNT(*) AS c FROM (SELECT 1 AS uid)",
            "SELECT WITH AGGREGATION_THRESHOLD must query at least one table with privacy \
             policy or specify threshold and privacy_unit_column options.",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT WITH AGGREGATION_THRESHOLD \
             OPTIONS(max_groups_contributed=2, threshold=1, privacy_unit_column=uid) \
             COUNT(*) AS c FROM (SELECT 1 AS uid)",
            "Unsupported option for SELECT WITH AGGREGATION_THRESHOLD: max_groups_contributed",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT WITH AGGREGATION_THRESHOLD \
             OPTIONS(max_rows_contributed=2, threshold=1, privacy_unit_column=uid) \
             COUNT(*) AS c FROM (SELECT 1 AS uid)",
            "Unsupported option for SELECT WITH AGGREGATION_THRESHOLD: max_rows_contributed",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS \
             SELECT COUNT(DISTINCT CAST(NULL AS JSON)) AS c FROM (SELECT 1 AS y)",
            "Aggregate functions with DISTINCT cannot be used with arguments of type JSON \
             at [1:43]",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS \
             SELECT PERCENTILE_CONT(DISTINCT y, 0.5) OVER () AS a FROM (SELECT 1 AS y)",
            "DISTINCT is not allowed for analytic function percentile_cont at [1:43]",
        ),
    ]);
}

#[test]
fn a_temporary_view_is_refused_before_its_options_and_body_rules() {
    const UNSUPPORTED: &str = "CREATE TEMP VIEW is unsupported";
    assert_bigquery_restrictions(&[
        (
            "CREATE TEMP VIEW sq_scratch.zz_x22_tv AS SELECT 1 AS c",
            UNSUPPORTED,
        ),
        (
            "CREATE TEMPORARY VIEW sq_scratch.zz_x22_tv AS SELECT 1 AS c",
            UNSUPPORTED,
        ),
        (
            "CREATE TEMP VIEW sq_scratch.zz_x22_tv AS SELECT SAFE.SUM(y) AS c FROM (SELECT 1 AS y)",
            UNSUPPORTED,
        ),
        (
            "CREATE TEMP VIEW sq_scratch.zz_x22_tv AS \
             SELECT ARRAY_AGG(DISTINCT y) OVER () AS a FROM (SELECT 1 AS y)",
            UNSUPPORTED,
        ),
        (
            "CREATE TEMP VIEW sq_scratch.zz_x22_tv OPTIONS(use_longest_match = true) \
             AS SELECT 1 AS x",
            UNSUPPORTED,
        ),
        (
            "CREATE TEMP VIEW sq_scratch.zz_x22_tv AS SELECT COLLATE('a','binary') AS x",
            UNSUPPORTED,
        ),
        (
            "CREATE TEMP VIEW sq_scratch.zz_x22_tv AS SELECT 1 AS `bad!name`",
            UNSUPPORTED,
        ),
        (
            "CREATE TEMP VIEW sq_scratch.zz_x22_tv \
             OPTIONS(description = 'x', description = 'y') AS SELECT 1 AS a",
            UNSUPPORTED,
        ),
        (
            "CREATE TEMP RECURSIVE VIEW sq_scratch.zz_x22_tv AS SELECT 1 AS x",
            "CREATE RECURSIVE VIEW is not supported.",
        ),
    ]);
}

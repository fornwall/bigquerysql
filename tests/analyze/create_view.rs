use super::{assert_outcomes, assert_product_restrictions, resolved};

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
    assert_product_restrictions(&[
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
    assert_product_restrictions(&[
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

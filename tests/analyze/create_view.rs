use super::{assert_product_restrictions, resolved};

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
fn a_recursive_view_resolves_its_qualified_self_reference() {
    assert!(
        resolved(
            "CREATE MATERIALIZED RECURSIVE VIEW a.b AS \
             SELECT 1 AS n UNION ALL SELECT n + 1 FROM a.b WHERE n < 3"
        )
        .contains("RecursiveRefScan")
    );
}

#[test]
fn a_recursive_view_need_not_reference_itself() {
    let dump = resolved("CREATE RECURSIVE VIEW a.b AS SELECT 1 AS n");
    assert!(dump.contains("\n  recursive\n"), "{dump}");
    assert!(!dump.contains("RecursiveScan"), "{dump}");

    let dump = resolved(
        "CREATE RECURSIVE VIEW a AS \
         (WITH RECURSIVE a AS (SELECT 1 AS n UNION ALL SELECT n + 1 FROM a) \
          SELECT n AS view_n FROM a)",
    );
    assert!(dump.contains("WithScan(recursive)"), "{dump}");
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

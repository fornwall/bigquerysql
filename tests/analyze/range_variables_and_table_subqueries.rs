use super::{assert_analysis_error, assert_upstream_replies_with_evidence, catalog, err, resolved};
use bigquerysql::Error;
use bigquerysql::analyze;

#[test]
fn a_range_variable_outranks_a_column_of_the_same_name() {
    assert_eq!(
        err("SELECT st.a FROM nested st").upstream_string(),
        "ERROR: Name a not found inside st [at 1:11]",
        "the range variable answers `st`, so the *column* `st` is not what `st.a` reads — \
         `SELECT c_struct.x FROM sq_scratch.sweep AS c_struct` → `Name x not found inside \
         c_struct at [1:17]`, dry run 2026-08-02"
    );
}

#[test]
fn a_bare_range_variable_is_the_rows_struct_over_the_columns_it_names() {
    for (sql, want) in [
        ("SELECT t FROM (SELECT 1) AS t", "STRUCT<INT64>"),
        ("SELECT t FROM AllPseudoColumns t", "STRUCT<>"),
        ("SELECT t FROM NoColumns t", "STRUCT<>"),
        (
            "SELECT t FROM PassthroughTableWithPseudoColumn t",
            "STRUCT<b INT64>",
        ),
        (
            "SELECT t FROM DuplicateColumns t",
            "STRUCT<DuplicateColumn INT32, DuplicateColumn STRING>",
        ),
        (
            "SELECT t FROM KeyValue t, t t2",
            "STRUCT<Key INT64, Value STRING>",
        ),
    ] {
        let dump = resolved(sql);
        assert!(
            dump.contains(&format!("[{want}]")),
            "{sql} should have produced {want}, got:\n{dump}"
        );
    }
}

#[test]
fn a_bare_range_variable_is_unreachable_after_grouping_however_much_is_grouped() {
    assert_upstream_replies_with_evidence(
        &[
            (
                "SELECT kv FROM KeyValue kv GROUP BY Key, Value",
                "ERROR: SELECT list expression references table alias kv which is neither grouped \
                 nor aggregated [at 1:8]",
            ),
            (
                "SELECT COUNT(*) FROM KeyValue kv GROUP BY Key HAVING kv IS NOT NULL",
                "ERROR: HAVING clause expression references table alias kv which is neither grouped \
                 nor aggregated [at 1:54]",
            ),
            (
                "SELECT COUNT(*) FROM KeyValue kv GROUP BY Key ORDER BY kv",
                "ERROR: ORDER BY clause expression references table alias kv which is neither \
                 grouped nor aggregated [at 1:56]",
            ),
        ],
        "the service refuses even with every column grouped: `SELECT p FROM \
         sq_scratch.pk_t AS p GROUP BY id, sub, other` → `SELECT list expression references \
         table alias p which is neither grouped nor aggregated at [1:8]`, dry runs \
         2026-08-02",
    );
    assert!(
        resolved("SELECT m FROM UNNEST([1, 2, 3]) m GROUP BY m").contains("AggregateScan"),
        "a *value table* range variable survives grouping when its one column is a key, which \
         is the branch that arm keeps"
    );
    assert!(
        resolved("SELECT kv.Key FROM KeyValue kv GROUP BY kv.Key").contains("AggregateScan"),
        "and a qualified name is a plain grouped column, not the row"
    );
    for sql in [
        "SELECT kv.* FROM KeyValue kv GROUP BY Key, Value",
        "SELECT kv.* FROM KeyValue kv GROUP BY kv.Key, kv.Value",
    ] {
        assert!(
            resolved(sql).contains("AggregateScan"),
            "{sql} should have resolved: dot-star over the alias is not lost to its *own* \
             query's grouping. `SELECT p.* FROM sq_scratch.pk_t AS p GROUP BY id, sub, other` \
             is accepted outright, dry runs 2026-08-02"
        );
    }
}

#[test]
fn a_pattern_variable_is_a_range_variable_that_is_never_the_row_it_stands_for() {
    let clause = |measures: &str, define: &str| {
        format!(
            "SELECT * FROM KeyValue MATCH_RECOGNIZE( ORDER BY Key MEASURES {measures} AS m \
             PATTERN ( a+ ) DEFINE a AS {define} )"
        )
    };
    for (sql, want) in [
        (
            clause("MAX(a)", "Key > 0"),
            "ERROR: Pattern variable a cannot be used as a value table [at 1:67]",
        ),
        (
            clause("FIRST(a)", "Key > 0"),
            "ERROR: Pattern variable a cannot be used as a value table [at 1:69]",
        ),
        (
            clause("a", "Key > 0"),
            "ERROR: Cannot access columns through pattern variables. [at 1:63]",
        ),
        (
            clause("a.Key", "Key > 0"),
            "ERROR: Cannot access columns through pattern variables. [at 1:63]",
        ),
        (
            clause("1", "a IS NULL"),
            "ERROR: Cannot access columns through pattern variables. [at 1:97]",
        ),
        (
            clause("1", "a.Key > 0"),
            "ERROR: Cannot access columns through pattern variables. [at 1:97]",
        ),
        (
            clause("1", "PREV(a) IS NULL"),
            "ERROR: Cannot access columns through pattern variables. [at 1:102]",
        ),
    ] {
        assert_eq!(
            err(&sql).upstream_string(),
            want,
            "{sql}; the live service answers the same two sentences over sq_scratch.pk_t, dry \
             runs 2026-08-02: `MEASURES MAX(a)` → `Pattern variable a cannot be used as a value \
             table at [1:73]`, `MEASURES a` and `DEFINE a AS a IS NULL` → `Cannot access columns \
             through pattern variables. at [1:69]` and `at [1:103]`"
        );
        assert!(
            matches!(err(&sql), Error::Analysis { .. }),
            "{sql} should be an analysis error, never Unsupported"
        );
    }
    assert!(
        resolved(&clause("MAX(a.Key)", "Key > 0")).contains("MatchRecognizeScan"),
        "a qualified reference inside a MEASURES aggregate is the one place a pattern \
         variable's columns are reachable — `... MEASURES MAX(a.id) ...` over sq_scratch.pk_t \
         is accepted outright, dry run 2026-08-02"
    );
}

#[test]
fn a_subquery_alias_is_a_range_variable_and_an_unaliased_subquery_is_not() {
    assert_eq!(
        resolved("SELECT t.a FROM (SELECT 1 AS a) t"),
        resolved("SELECT a FROM (SELECT 1 AS a) t"),
    );
    resolved("SELECT 1 FROM (SELECT 1 AS a), (SELECT 2 AS b)");
}

#[test]
fn a_not_found_name_carries_upstreams_did_you_mean_suggestion_where_upstream_offers_one() {
    for sql in [
        "SELECT key2 FROM (SELECT 1 AS key1)",
        "SELECT key2 FROM (SELECT 1 AS key1) t",
    ] {
        assert_eq!(
            err(sql).upstream_string(),
            "ERROR: Unrecognized name: key2; Did you mean key1? [at 1:8]",
            "{sql}",
        );
    }
}

#[test]
fn a_table_subquery_discards_its_order() {
    let ordered = |sql: &str| match analyze(sql, &catalog())
        .expect("should analyze")
        .into_statement()
    {
        bigquerysql::resolved::Statement::Query(q) => q.query.is_ordered(),
        other => panic!("expected a query statement, got {other:?}"),
    };
    assert!(ordered("SELECT Key FROM KeyValue ORDER BY Key"));
    assert!(ordered("SELECT Key FROM KeyValue ORDER BY Key LIMIT 1"));
    assert!(!ordered(
        "SELECT 1 FROM (SELECT Key FROM KeyValue ORDER BY Key)"
    ));
    assert!(!ordered(
        "SELECT 1 FROM (SELECT Key FROM KeyValue ORDER BY Key LIMIT 1)"
    ));
}

#[test]
fn a_table_subquery_refuses_an_unported_tablesample_after_resolving_its_input() {
    assert_analysis_error(&[
        "SELECT 1 FROM (SELECT nosuchcol FROM KeyValue) TABLESAMPLE SYSTEM (1 PERCENT)",
        "SELECT 1 FROM (SELECT nosuchcol FROM KeyValue) PIVOT(SUM(Key) FOR Key IN (1))",
    ]);
}

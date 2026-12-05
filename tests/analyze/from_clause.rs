use super::{
    ACCEPTED_OUTRIGHT, assert_replies_against, assert_resolves, assert_service_replies,
    assert_upstream_replies, err, resolved,
};
use bigquerysql::{AnalysisKind, Error};

// The parser refuses these, so the analyzer's FROM-query path never sees either clause.
#[test]
fn a_from_query_refuses_a_trailing_order_by_or_limit() {
    assert_upstream_replies(&[
        (
            "FROM t ORDER BY x",
            "ERROR: Syntax error: ORDER BY not supported after FROM query; Consider using pipe operator \
                 `|> ORDER BY` or parentheses around the FROM query [at 1:8]",
        ),
        (
            "FROM t LIMIT 1",
            "ERROR: Syntax error: LIMIT not supported after FROM query; Consider using pipe operator \
                 `|> LIMIT` or parentheses around the FROM query [at 1:8]",
        ),
    ]);
}

#[test]
fn a_select_alias_is_readable_in_having_qualify_and_order_by() {
    assert_resolves(&[
        "SELECT COUNT(*) + 1 AS n FROM (SELECT 1 AS a) GROUP BY a HAVING n > 1",
        "SELECT MIN(c) + 1 AS m FROM (SELECT 1 AS a, 3 AS c) GROUP BY a HAVING m > 1",
        "SELECT IF(MIN(c) > 0,1,2) AS m FROM (SELECT 1 AS a, 3 AS c) GROUP BY a HAVING m > 1",
        "SELECT a FROM UNNEST([STRUCT(1 AS a)]) x GROUP BY x HAVING a > 0",
        "SELECT ROW_NUMBER() OVER () AS r, y FROM (SELECT 1 AS x, 2 AS y) QUALIFY r > 0",
        "SELECT ROW_NUMBER() OVER () AS r, y FROM (SELECT 1 AS x, 2 AS y) ORDER BY r",
    ]);
}

#[test]
fn a_select_alias_is_unreadable_outside_those_clauses() {
    assert_upstream_replies(&[
        (
            "SELECT a + 1 AS z FROM (SELECT 1 AS a, 'x' AS b) WHERE z > 0",
            "ERROR: Unrecognized name: z [at 1:56]",
        ),
        (
            "SELECT a + 1 AS z, z + 1 AS w FROM (SELECT 1 AS a, 'x' AS b)",
            "ERROR: Unrecognized name: z [at 1:20]",
        ),
        (
            "SELECT a AS z, ROW_NUMBER() OVER (ORDER BY z) AS r FROM (SELECT 1 AS a, 'x' AS b)",
            "ERROR: Unrecognized name: z [at 1:44]",
        ),
        (
            "SELECT a AS z, ROW_NUMBER() OVER (PARTITION BY z) AS r FROM (SELECT 1 AS a, 'x' AS b)",
            "ERROR: Unrecognized name: z [at 1:48]",
        ),
        (
            "SELECT a AS z, b AS z FROM (SELECT 1 AS a, 'x' AS b) GROUP BY a, b ORDER BY z",
            "ERROR: Column name z is ambiguous [at 1:77]",
        ),
        (
            "SELECT a AS z, a AS z FROM (SELECT 1 AS a, 'x' AS b) GROUP BY a HAVING z > 1",
            "ERROR: Column name z is ambiguous [at 1:72]",
        ),
        (
            "SELECT a + 1 AS t FROM (SELECT 1 AS a, 'x' AS b) t GROUP BY a ORDER BY t.a",
            "ERROR: Cannot access field a on a value with type INT64 [at 1:74]",
        ),
        (
            "SELECT SUM(a) AS b FROM (SELECT 1 AS a, 'x' AS b) GROUP BY b ORDER BY b",
            "ERROR: Column b contains an aggregation function, which is not allowed in GROUP BY \
             [at 1:60]",
        ),
    ]);
}

#[test]
fn value_table_fields_are_visible_unqualified_and_collide() {
    #[rustfmt::skip]
    assert_upstream_replies(&[
        (
            "SELECT a FROM UNNEST([STRUCT(1 AS a)]) x, (SELECT 1 AS a) y",
            "ERROR: Column name a is ambiguous [at 1:8]",
        ),
        (
            "SELECT a FROM (SELECT 1 AS a) y, UNNEST([STRUCT(1 AS a)]) x",
            "ERROR: Column name a is ambiguous [at 1:8]",
        ),
        (
            "SELECT a FROM UNNEST([STRUCT(1 AS a)]) x, UNNEST([STRUCT(2 AS a)]) y",
            "ERROR: Column name a is ambiguous [at 1:8]",
        ),
        ("SELECT b FROM UNNEST([STRUCT(1 AS a)]) x", "ERROR: Unrecognized name: b [at 1:8]"),
        ("SELECT a FROM UNNEST([1,2,3]) x", "ERROR: Unrecognized name: a [at 1:8]"),
        (
            "SELECT a FROM UNNEST([STRUCT(1 AS a, 2 AS b)]) x GROUP BY b",
            "ERROR: SELECT list expression references column a which is neither grouped nor \
             aggregated [at 1:8]",
        ),
    ]);

    assert_resolves(&[
        "SELECT a.b FROM UNNEST([STRUCT(STRUCT(1 AS b) AS a)]) x",
        "SELECT a FROM UNNEST([STRUCT(1 AS a, 2 AS b)]) x GROUP BY x",
        "SELECT a FROM UNNEST([STRUCT(1 AS a, 2 AS b)]) x GROUP BY x.a",
        "SELECT (SELECT a) FROM UNNEST([STRUCT(1 AS a)]) x",
        "SELECT 1 FROM UNNEST([STRUCT(1 AS a)]) x WHERE a = 1",
        "SELECT SUM(a) FROM UNNEST([STRUCT(1 AS a)]) x",
        "SELECT a FROM UNNEST([STRUCT(1 AS a)]) x ORDER BY a",
        "SELECT a FROM UNNEST([STRUCT(1 AS a)]) a",
        "SELECT 1 AS a FROM UNNEST([STRUCT(2 AS a)]) x ORDER BY a",
    ]);
}

#[test]
fn a_duplicated_value_table_field_is_ambiguous_by_scope() {
    assert_service_replies(&[
        (
            "SELECT x FROM (SELECT AS VALUE STRUCT(1 AS x)) t, (SELECT 2 AS x) u",
            "Column name x is ambiguous at [1:8]",
        ),
        (
            "SELECT x FROM UNNEST([STRUCT(1 AS x)]) t, (SELECT 2 AS x) u",
            "Column name x is ambiguous at [1:8]",
        ),
    ]);
    // The namelist sentence answers the first name after a value table's range variable while it
    // is still a range-variable target; after grouping, `x.a` is a plain field access and the
    // struct's sentence answers.
    assert_upstream_replies(&[
        (
            "SELECT x.a FROM UNNEST([STRUCT(1 AS a, 2 AS a)]) x",
            "ERROR: Name a is ambiguous inside x [at 1:10]",
        ),
        (
            "SELECT x.a FROM (SELECT AS VALUE STRUCT(1 AS a, 2 AS a)) x",
            "ERROR: Name a is ambiguous inside x [at 1:10]",
        ),
        (
            "SELECT (SELECT x.a) FROM UNNEST([STRUCT(1 AS a, 2 AS a)]) x",
            "ERROR: Name a is ambiguous inside x [at 1:18]",
        ),
        (
            "SELECT x.a FROM UNNEST([STRUCT(1 AS a, 2 AS a)]) x GROUP BY x",
            "ERROR: Name a is ambiguous inside x [at 1:10]",
        ),
        (
            "SELECT a FROM UNNEST([STRUCT(1 AS a, 2 AS a)]) x",
            "ERROR: Column name a is ambiguous [at 1:8]",
        ),
        (
            "SELECT x.z FROM UNNEST([STRUCT(1 AS a)]) x",
            "ERROR: Field name z does not exist in STRUCT<a INT64> [at 1:10]",
        ),
        (
            "SELECT x.a.b FROM UNNEST([STRUCT(STRUCT(1 AS b, 2 AS b) AS a)]) x",
            "ERROR: Struct field name b is ambiguous [at 1:12]",
        ),
        (
            "SELECT x.x FROM UNNEST([1]) x",
            "ERROR: Cannot access field x on a value with type INT64 [at 1:10]",
        ),
        (
            "SELECT o.a FROM UNNEST([1]) v WITH OFFSET o",
            "ERROR: Cannot access field a on a value with type INT64 [at 1:10]",
        ),
        (
            "SELECT COUNT(*) FROM UNNEST([STRUCT(1 AS a, 2 AS a)]) x HAVING x.a > 0",
            "ERROR: HAVING clause expression references x.a which is neither grouped nor \
                 aggregated [at 1:64]",
        ),
        (
            "SELECT COUNT(*) AS c FROM UNNEST([STRUCT(1 AS a, 2 AS a)]) x ORDER BY x.a",
            "ERROR: ORDER BY clause expression references x.a which is neither grouped nor \
                 aggregated [at 1:71]",
        ),
        (
            "SELECT COUNT(*) FROM UNNEST([STRUCT(STRUCT(1 AS b) AS a, STRUCT(2 AS b) AS a)]) x \
                 HAVING x.a.b > 0",
            "ERROR: HAVING clause expression references x.a.b which is neither grouped nor \
                 aggregated [at 1:90]",
        ),
        (
            "SELECT COUNT(*) FROM UNNEST([STRUCT(1 AS a, 2 AS a)]) x GROUP BY x HAVING x.a > 0",
            "ERROR: Struct field name a is ambiguous [at 1:77]",
        ),
        (
            "SELECT COUNT(*) FROM UNNEST([STRUCT(1 AS a, 2 AS a)]) x GROUP BY x ORDER BY x.a",
            "ERROR: Struct field name a is ambiguous [at 1:79]",
        ),
        (
            "SELECT COUNT(*) FROM UNNEST([STRUCT(STRUCT(1 AS b) AS a, STRUCT(2 AS b) AS a)]) x \
                 GROUP BY x HAVING x.a.b > 0",
            "ERROR: Struct field name a is ambiguous [at 1:103]",
        ),
        (
            "SELECT COUNT(*) FROM UNNEST([STRUCT(1 AS a, 2 AS a)]) x GROUP BY x \
                 QUALIFY SUM(x.a) OVER () > 0",
            "ERROR: Struct field name a is ambiguous [at 1:82]",
        ),
        (
            "SELECT COUNT(*) FROM UNNEST([STRUCT(1 AS a, 2 AS a)]) x WHERE x.a > 0",
            "ERROR: Name a is ambiguous inside x [at 1:65]",
        ),
        (
            "SELECT COUNT(*) FROM UNNEST([STRUCT(1 AS a, 2 AS a)]) x GROUP BY x.a",
            "ERROR: Name a is ambiguous inside x [at 1:68]",
        ),
        (
            "SELECT COUNT(x.a) FROM UNNEST([STRUCT(1 AS a, 2 AS a)]) x GROUP BY x",
            "ERROR: Name a is ambiguous inside x [at 1:16]",
        ),
        (
            "SELECT ANY_VALUE(x).a FROM UNNEST([STRUCT(1 AS a, 2 AS a)]) x",
            "ERROR: Struct field name a is ambiguous [at 1:21]",
        ),
    ]);

    assert_resolves(&[
        "SELECT x.a FROM UNNEST([STRUCT(1 AS a)]) x",
        "SELECT x.x FROM UNNEST([STRUCT(1 AS x)]) x",
    ]);
}

#[test]
fn select_star_over_a_value_table_expands_to_its_fields() {
    assert_resolves(&[
        "SELECT * EXCEPT (a) FROM UNNEST([STRUCT(1 AS a, 2 AS b)])",
        "SELECT * REPLACE (5 AS a) FROM UNNEST([STRUCT(1 AS a, 2 AS b)])",
        "CREATE TABLE u AS SELECT * FROM UNNEST([STRUCT(1 AS a)])",
        "SELECT * FROM UNNEST([STRUCT(1 AS a)]) x, KeyValue",
        "SELECT * FROM UNNEST([STRUCT(1 AS a)]) x GROUP BY a",
    ]);

    assert_upstream_replies(&[
        (
            "SELECT * EXCEPT (c) FROM UNNEST([STRUCT(1 AS a, 2 AS b)])",
            "ERROR: Column c in SELECT * EXCEPT list does not exist [at 1:18]",
        ),
        (
            "SELECT * REPLACE (5 AS a) FROM UNNEST([STRUCT(1 AS a, 2 AS a)])",
            "ERROR: Column a in SELECT * REPLACE list is ambiguous [at 1:24]",
        ),
        (
            "SELECT a FROM (SELECT * FROM UNNEST([STRUCT(1 AS a)]) x), UNNEST([STRUCT(2 AS a)]) y",
            "ERROR: Column name a is ambiguous [at 1:8]",
        ),
        (
            "SELECT a FROM (SELECT * FROM UNNEST([STRUCT(1 AS a)]) x) t, UNNEST([STRUCT(2 AS a)]) y",
            "ERROR: Column name a is ambiguous [at 1:8]",
        ),
        (
            "SELECT a FROM (SELECT * FROM UNNEST([STRUCT(1 AS a)])) t, UNNEST([STRUCT(2 AS a)]) y",
            "ERROR: Column name a is ambiguous [at 1:8]",
        ),
        (
            "WITH t AS (SELECT * FROM UNNEST([STRUCT(1 AS a)])) SELECT a FROM t, UNNEST([STRUCT(2 AS a)]) y",
            "ERROR: Column name a is ambiguous [at 1:59]",
        ),
        (
            "SELECT * FROM UNNEST([STRUCT(1 AS a)]) x GROUP BY x",
            "ERROR: Star expansion expression references column a which is neither grouped nor \
             aggregated [at 1:8]",
        ),
        (
            "SELECT * FROM UNNEST([STRUCT(1 AS a)]) x GROUP BY x.a",
            "ERROR: Star expansion expression references column a which is neither grouped nor \
             aggregated [at 1:8]",
        ),
    ]);
}

#[test]
fn unnest_takes_exactly_one_unaliased_argument() {
    assert_upstream_replies(&[
        (
            "SELECT 1 FROM UNNEST([1],[2])",
            "ERROR: The UNNEST operator supports exactly one argument [at 1:26]",
        ),
        (
            "SELECT 1 FROM UNNEST([1] AS a)",
            "ERROR: Argument alias is not supported in the UNNEST operator [at 1:26]",
        ),
        (
            "SELECT 1 FROM UNNEST([1], mode => 'PAD')",
            "ERROR: Argument `mode` is not supported [at 1:27]",
        ),
    ]);
}

#[test]
fn array_scan_rejections_match_upstream() {
    assert_upstream_replies(&[
        (
            "SELECT 1 FROM UNNEST(5)",
            "ERROR: Values referenced in UNNEST must be arrays. UNNEST contains expression of \
                 type INT64 [at 1:22]",
        ),
        (
            "SELECT 1 FROM t WITH OFFSET pos",
            "ERROR: WITH OFFSET can only be used with array scans [at 1:15]",
        ),
        (
            "SELECT 1 FROM UNNEST([1]) a RIGHT JOIN UNNEST([2]) b ON TRUE",
            "ERROR: Array scan is not allowed with RIGHT JOIN: UNNEST expression [at 1:40]",
        ),
        (
            "SELECT 1 FROM UNNEST([1]) a JOIN UNNEST([2]) b ON 5",
            "ERROR: JOIN ON clause should return type BOOL, but returns INT64 [at 1:51]",
        ),
    ]);
    assert_resolves(&[
        "SELECT 1 FROM UNNEST([1]) a CROSS JOIN UNNEST([2]) b ON TRUE",
        "SELECT 1 FROM UNNEST([1]) a JOIN UNNEST([2]) b",
    ]);
}

// A duplicate alias is reported at the whole alias, so a written `AS` moves the position.
#[test]
fn a_duplicate_array_scan_alias_is_located_at_the_alias() {
    assert_service_replies(&[
        (
            "SELECT 1 FROM UNNEST([1]) a, UNNEST([2]) a",
            "Duplicate alias a found at [1:42]",
        ),
        (
            "SELECT 1 FROM UNNEST([1]) AS a, UNNEST([2]) AS a",
            "Duplicate alias a found at [1:45]",
        ),
        (
            "SELECT 1 FROM UNNEST([1]) AS a WITH OFFSET AS a",
            "Duplicate alias a found at [1:44]",
        ),
    ]);
}

#[test]
fn a_path_into_a_preceding_scan_is_an_array_scan() {
    assert_eq!(
        resolved("SELECT e FROM (SELECT [1,2] AS arr) AS tt, tt.arr AS e").trim_end(),
        "\
QueryStmt
  output_columns:
    e := $array.e#2 [INT64]
  ProjectScan [$array.e#2]
    ArrayScan [tt.arr#1, $array.e#2]
      element: e#2 := ColumnRef(tt.arr#1) [ARRAY<INT64>]
      ProjectScan [tt.arr#1]
        arr#1 := Literal(Array([Int64(1), Int64(2)])) [ARRAY<INT64>]
        SingleRowScan",
    );

    // Without an alias the element column takes the path's last name.
    assert_eq!(
        resolved("SELECT * FROM (SELECT [1,2] AS arr) AS tt, tt.arr").trim_end(),
        "\
QueryStmt
  output_columns:
    arr := tt.arr#1 [ARRAY<INT64>]
    arr := $array.arr#2 [INT64]
  ProjectScan [tt.arr#1, $array.arr#2]
    ArrayScan [tt.arr#1, $array.arr#2]
      element: arr#2 := ColumnRef(tt.arr#1) [ARRAY<INT64>]
      ProjectScan [tt.arr#1]
        arr#1 := Literal(Array([Int64(1), Int64(2)])) [ARRAY<INT64>]
        SingleRowScan",
    );

    // In the last row the head `s` is a column of an unaliased subquery, not a range variable.
    assert_service_replies(&[
        (
            "SELECT e FROM (SELECT [1,2] AS arr) AS tt LEFT JOIN tt.arr AS e ON true",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT e, o FROM (SELECT [1,2] AS arr) AS tt, tt.arr AS e WITH OFFSET AS o",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT (SELECT SUM(e) FROM tt.arr AS e) FROM (SELECT [1,2] AS arr) AS tt",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT e FROM (SELECT STRUCT([1,2] AS a) AS s) AS tt, tt.s.a AS e",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT e FROM (SELECT STRUCT([1,2] AS a) AS s), s.a AS e",
            ACCEPTED_OUTRIGHT,
        ),
    ]);
}

// A path into a preceding scan never reaches the catalog, so none of its refusals is a
// TableNotFound, which smallquery reports as a 404.
#[test]
fn a_path_into_a_preceding_scan_is_refused_as_a_query_error() {
    for (sql, reply) in [
        (
            "SELECT e, no_such_col FROM (SELECT [1,2] AS arr) AS tt, tt.arr AS e",
            "Unrecognized name: no_such_col at [1:11]",
        ),
        (
            "SELECT e FROM (SELECT 1 AS arr) AS tt, tt.arr AS e",
            "Values referenced in FROM clause must be arrays. tt.arr has type INT64 at [1:40]",
        ),
        (
            "SELECT e FROM (SELECT [1,2] AS arr) AS tt, tt.no_such AS e",
            "Name no_such not found inside tt at [1:47]",
        ),
        (
            "SELECT e FROM (SELECT [1,2] AS arr) AS tt, tt.arr AS tt",
            "Duplicate alias tt found at [1:51]",
        ),
        (
            "SELECT e, o FROM (SELECT [1,2] AS arr) AS tt, tt.arr AS e WITH OFFSET AS e",
            "Duplicate alias e found at [1:71]",
        ),
        (
            "SELECT e FROM (SELECT [1,2] AS arr) AS tt RIGHT JOIN tt.arr AS e ON true",
            "Array scan is not allowed with RIGHT JOIN: tt.arr at [1:54]",
        ),
        (
            "SELECT e FROM (SELECT [1,2] AS arr) AS tt FULL JOIN tt.arr AS e ON true",
            "Array scan is not allowed with FULL JOIN: tt.arr at [1:53]",
        ),
        (
            "SELECT e FROM (SELECT [1,2] AS arr) AS tt NATURAL JOIN tt.arr AS e",
            "Array scan is not allowed with NATURAL JOIN: tt.arr at [1:56]",
        ),
        (
            "SELECT e FROM (SELECT [1,2] AS arr) AS tt, tt.arr AS e TABLESAMPLE SYSTEM (10 PERCENT)",
            "TABLESAMPLE is not allowed with array scans at [1:56]",
        ),
    ] {
        let error = err(sql);
        assert_eq!(error.bigquery_string(), reply, "for `{sql}`");
        assert_ne!(
            error.analysis_kind(),
            Some(AnalysisKind::TableNotFound),
            "for `{sql}`"
        );
    }
    assert_eq!(
        err("SELECT e, no_such_col FROM (SELECT [1,2] AS arr) AS tt, tt.arr AS e").analysis_kind(),
        Some(AnalysisKind::NameNotFound)
    );
}

const IMPLICIT_HEAD_SUBQUERY: &str =
    "(SELECT s.* FROM (SELECT STRUCT(STRUCT([1,2] AS sweep) AS sq_scratch) AS s))";

const EXPLICIT_HEAD_SUBQUERY: &str =
    "(SELECT s.sq_scratch FROM (SELECT STRUCT(STRUCT([1,2] AS sweep) AS sq_scratch) AS s))";

const VALUE_TABLE_SUBQUERY: &str = "(SELECT AS STRUCT STRUCT([1,2] AS sweep) AS sq_scratch) AS vt";

const COLUMN_HEAD_REFUSAL: &str = "Aliases referenced in the from clause must refer to preceding \
     scans, and cannot refer to columns on those scans. sq_scratch refers to a column and must \
     be qualified with a table name.";

const FIELD_HEAD_REFUSAL: &str = "Aliases referenced in the from clause must refer to preceding \
     scans, and cannot refer to columns or fields on those scans. sq_scratch refers to a field \
     and must be qualified with a table name.";

/// Pins each `(sql, refusal, position)` as BigQuery's reply, refused for what the head is
/// rather than as a missing table.
#[track_caller]
fn assert_head_refusals(cases: &[(String, &str, &str)]) {
    for (sql, refusal, at) in cases {
        let error = err(sql);
        assert_eq!(
            error.bigquery_string(),
            format!("{refusal} at [{at}]"),
            "for `{sql}`"
        );
        assert_ne!(
            error.analysis_kind(),
            Some(AnalysisKind::TableNotFound),
            "for `{sql}`"
        );
    }
}

// A star-expanded column is implicit and a value table's field is not a range variable, so
// neither may head a FROM-clause path; written out or reached through an alias, both may.
#[test]
fn an_implicit_column_or_field_cannot_head_an_array_path() {
    assert_head_refusals(&[
        (
            format!("SELECT 1 FROM {IMPLICIT_HEAD_SUBQUERY}, sq_scratch.sweep"),
            COLUMN_HEAD_REFUSAL,
            "1:93",
        ),
        (
            format!("SELECT (SELECT COUNT(*) FROM sq_scratch.sweep) FROM {IMPLICIT_HEAD_SUBQUERY}"),
            COLUMN_HEAD_REFUSAL,
            "1:30",
        ),
        (
            format!("SELECT 1 FROM {IMPLICIT_HEAD_SUBQUERY} LEFT JOIN sq_scratch.sweep ON TRUE"),
            COLUMN_HEAD_REFUSAL,
            "1:102",
        ),
        (
            format!("FROM {IMPLICIT_HEAD_SUBQUERY} |> JOIN sq_scratch.sweep ON TRUE"),
            COLUMN_HEAD_REFUSAL,
            "1:91",
        ),
        (
            format!("SELECT 1 FROM {IMPLICIT_HEAD_SUBQUERY} CROSS JOIN sq_scratch.sweep"),
            COLUMN_HEAD_REFUSAL,
            "1:103",
        ),
        (
            format!(
                "SELECT 1 FROM {IMPLICIT_HEAD_SUBQUERY} WHERE EXISTS(SELECT 1 FROM \
                 sq_scratch.sweep)"
            ),
            COLUMN_HEAD_REFUSAL,
            "1:119",
        ),
        (
            format!("SELECT 1 FROM {IMPLICIT_HEAD_SUBQUERY}, sq_scratch.sweep WITH OFFSET"),
            COLUMN_HEAD_REFUSAL,
            "1:93",
        ),
        (
            format!("SELECT 1 FROM {IMPLICIT_HEAD_SUBQUERY} AS t, sq_scratch.sweep"),
            COLUMN_HEAD_REFUSAL,
            "1:98",
        ),
        (
            format!("FROM {IMPLICIT_HEAD_SUBQUERY} |> WHERE TRUE |> JOIN sq_scratch.sweep ON TRUE"),
            COLUMN_HEAD_REFUSAL,
            "1:105",
        ),
        (
            format!(
                "CREATE VIEW sq_scratch.review_v AS SELECT 1 FROM {IMPLICIT_HEAD_SUBQUERY}, \
                 sq_scratch.sweep"
            ),
            COLUMN_HEAD_REFUSAL,
            "1:128",
        ),
        (
            format!("SELECT 1 FROM {VALUE_TABLE_SUBQUERY}, sq_scratch.sweep"),
            FIELD_HEAD_REFUSAL,
            "1:78",
        ),
        (
            format!("SELECT 1 FROM {VALUE_TABLE_SUBQUERY} CROSS JOIN sq_scratch.sweep"),
            FIELD_HEAD_REFUSAL,
            "1:88",
        ),
    ]);

    assert_service_replies(&[
        (
            format!("SELECT 1 FROM {EXPLICIT_HEAD_SUBQUERY}, sq_scratch.sweep"),
            ACCEPTED_OUTRIGHT,
        ),
        (
            format!("SELECT 1 FROM {VALUE_TABLE_SUBQUERY}, vt.sq_scratch.sweep"),
            ACCEPTED_OUTRIGHT,
        ),
        (
            format!("SELECT 1 FROM {IMPLICIT_HEAD_SUBQUERY} AS t, t.sq_scratch.sweep"),
            ACCEPTED_OUTRIGHT,
        ),
    ]);
}

const RENAMED_HEAD_PIPELINE: &str = "FROM (SELECT s.* FROM (SELECT STRUCT(STRUCT([1,2] AS sweep) AS other) AS s)) \
     |> RENAME other AS sq_scratch |> JOIN sq_scratch.sweep ON TRUE";

const SET_OPERATION_OVER_IMPLICIT_HEADS: &str = "SELECT 1 FROM (SELECT s.* FROM (SELECT STRUCT(STRUCT([1,2] AS sweep) AS sq_scratch) AS s) \
     UNION ALL SELECT s.* FROM (SELECT STRUCT(STRUCT([3] AS sweep) AS sq_scratch) AS s)), \
     sq_scratch.sweep";

const SET_OPERATION_OVER_EXPLICIT_HEADS: &str = "SELECT 1 FROM (SELECT STRUCT([1,2] AS sweep) AS sq_scratch \
     UNION ALL SELECT STRUCT([3] AS sweep)), sq_scratch.sweep";

// Upstream's `NameList::MergeFrom` marks a renamed column explicit and would accept both RENAME
// rows; BigQuery refuses them.
#[test]
fn implicitness_survives_rename_set_operations_and_with() {
    assert_head_refusals(&[
        (
            RENAMED_HEAD_PIPELINE.to_string(),
            COLUMN_HEAD_REFUSAL,
            "1:116",
        ),
        (
            format!(
                "FROM {IMPLICIT_HEAD_SUBQUERY} |> RENAME sq_scratch AS sq_scratch \
                 |> JOIN sq_scratch.sweep ON TRUE"
            ),
            COLUMN_HEAD_REFUSAL,
            "1:126",
        ),
        (
            SET_OPERATION_OVER_IMPLICIT_HEADS.to_string(),
            COLUMN_HEAD_REFUSAL,
            "1:176",
        ),
        (
            format!("WITH q AS {IMPLICIT_HEAD_SUBQUERY} SELECT 1 FROM q, sq_scratch.sweep"),
            COLUMN_HEAD_REFUSAL,
            "1:105",
        ),
    ]);

    // A pipe SET writes a column the query names, set operations and WITH carry their first
    // input's explicitness, and UNNEST resolves an expression rather than a path.
    assert_service_replies(&[
        (
            format!(
                "FROM {IMPLICIT_HEAD_SUBQUERY} |> SET sq_scratch = STRUCT([3,4] AS sweep) \
                 |> JOIN sq_scratch.sweep ON TRUE"
            ),
            ACCEPTED_OUTRIGHT,
        ),
        (
            SET_OPERATION_OVER_EXPLICIT_HEADS.to_string(),
            ACCEPTED_OUTRIGHT,
        ),
        (
            "WITH q AS (SELECT STRUCT([1,2] AS sweep) AS sq_scratch) SELECT 1 FROM q, \
             sq_scratch.sweep"
                .to_string(),
            ACCEPTED_OUTRIGHT,
        ),
        (
            format!("SELECT 1 FROM {IMPLICIT_HEAD_SUBQUERY}, UNNEST(sq_scratch.sweep)"),
            ACCEPTED_OUTRIGHT,
        ),
        (
            format!("SELECT 1 FROM {VALUE_TABLE_SUBQUERY}, UNNEST(sq_scratch.sweep)"),
            ACCEPTED_OUTRIGHT,
        ),
    ]);
}

#[test]
fn a_lateral_operand_is_refused() {
    assert_upstream_replies(&[
        (
            "SELECT * FROM KeyValue AS t, LATERAL (SELECT t.Key AS x)",
            "ERROR: LATERAL join is not supported [at 1:30]",
        ),
        (
            "SELECT * FROM KeyValue AS t JOIN LATERAL (SELECT 1 AS x) ON TRUE",
            "ERROR: LATERAL join is not supported [at 1:34]",
        ),
        (
            "SELECT * FROM KeyValue AS t, LATERAL nosuchtvf(t.Key)",
            "ERROR: LATERAL join is not supported [at 1:30]",
        ),
        (
            "SELECT * FROM LATERAL (SELECT 1 AS x) CROSS JOIN KeyValue",
            "ERROR: LATERAL join is not supported [at 1:15]",
        ),
        (
            "SELECT * FROM LATERAL (SELECT 1 AS x)",
            "ERROR: LATERAL join is not supported [at 1:15]",
        ),
    ]);
}

#[test]
fn group_rows_is_refused_with_upstreams_three_sentences() {
    assert_upstream_replies(&[
        (
            "SELECT * FROM GROUP ROWS",
            "ERROR: GROUP ROWS is not supported in this (sub)query. [at 1:15]",
        ),
        (
            "SELECT ARRAY(SELECT Key FROM GROUP ROWS) FROM KeyValue",
            "ERROR: GROUP ROWS is not supported [at 1:30]",
        ),
        (
            "SELECT ARRAY(SELECT Key FROM (SELECT * FROM GROUP ROWS)) FROM KeyValue",
            "ERROR: GROUP ROWS is not supported in this (sub)query. [at 1:45]",
        ),
        (
            "SELECT ARRAY(SELECT Key FROM KeyValue t, GROUP ROWS) FROM KeyValue",
            "ERROR: GROUP ROWS must be the left-most thing in the FROM clause. [at 1:42]",
        ),
        (
            "SELECT ARRAY(SELECT 1 FROM GROUP ROWS)",
            "ERROR: GROUP ROWS is not supported [at 1:28]",
        ),
        (
            "SELECT ARRAY(SELECT Key FROM GROUP ROWS JOIN KeyValue ON TRUE) FROM KeyValue",
            "ERROR: GROUP ROWS is not supported [at 1:30]",
        ),
        (
            "SELECT ARRAY(SELECT Key FROM (GROUP ROWS JOIN KeyValue ON TRUE)) FROM KeyValue",
            "ERROR: GROUP ROWS is not supported [at 1:31]",
        ),
    ]);
}

// An aliased or unaliased range variable over a value table is the value itself, and the
// value table names no column.
#[test]
fn a_catalog_value_tables_range_variable_is_the_value_itself() {
    use bigquerysql::{Column, SimpleCatalog, SimpleTable, Type, types::StructField};
    let catalog = SimpleCatalog::new()
        .with_table(SimpleTable::new("ints", vec![Column::new("value", Type::Int64)]).value_table())
        .with_table(
            SimpleTable::new(
                "pairs",
                vec![Column::new(
                    "value",
                    Type::Struct(
                        vec![
                            StructField::named("a", Type::Int64),
                            StructField::named("b", Type::String),
                        ]
                        .into(),
                    ),
                )],
            )
            .value_table(),
        )
        .with_table(SimpleTable::new(
            "plain",
            vec![Column::new("a", Type::Int64)],
        ));
    assert_replies_against(
        &catalog,
        &[
            ("SELECT t + 1 AS v FROM ints t", ACCEPTED_OUTRIGHT),
            ("SELECT t.a FROM pairs t", ACCEPTED_OUTRIGHT),
            ("SELECT t FROM plain t", ACCEPTED_OUTRIGHT),
            ("SELECT ints + 1 AS v FROM ints", ACCEPTED_OUTRIGHT),
            ("SELECT a FROM pairs", ACCEPTED_OUTRIGHT),
            (
                "SELECT value FROM ints",
                "ERROR: Unrecognized name: value [at 1:8]",
            ),
        ],
        Error::upstream_string,
    );
    // An ordinary table's range variable is a STRUCT row.
    let ordinary = bigquerysql::analyze("SELECT plain + 1 FROM plain", &catalog)
        .unwrap_err()
        .message()
        .to_string();
    assert!(
        ordinary.starts_with(
            "No matching signature for operator +\n  Argument types: STRUCT<a INT64>, INT64\n"
        ),
        "{ordinary:?}"
    );
}

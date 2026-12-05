use super::{
    assert_analysis_error, assert_resolves, assert_upstream_replies,
    assert_upstream_replies_with_evidence, catalog, err, resolved,
};
use bigquerysql::AnalysisKind;
use bigquerysql::analyze;

#[test]
fn a_standalone_from_query_is_its_from_clauses_scan_with_no_projection() {
    assert_upstream_replies_with_evidence(
        &[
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
        ],
        "the parser owns these two, which is why the analyzer's FROM-query path asserts \
         both clauses are absent rather than resolving them",
    );
}

#[test]
fn a_select_alias_is_readable_after_grouping_unless_the_clause_refuses_what_it_contains() {
    assert_resolves(&[
        "SELECT COUNT(*) + 1 AS n FROM (SELECT 1 AS a) GROUP BY a HAVING n > 1",
        "SELECT MIN(c) + 1 AS m FROM (SELECT 1 AS a, 3 AS c) GROUP BY a HAVING m > 1",
        "SELECT IF(MIN(c) > 0,1,2) AS m FROM (SELECT 1 AS a, 3 AS c) GROUP BY a HAVING m > 1",
        "SELECT a FROM UNNEST([STRUCT(1 AS a)]) x GROUP BY x HAVING a > 0",
    ]);

    assert_resolves(&[
        "SELECT ROW_NUMBER() OVER () AS r, y FROM (SELECT 1 AS x, 2 AS y) QUALIFY r > 0",
        "SELECT ROW_NUMBER() OVER () AS r, y FROM (SELECT 1 AS x, 2 AS y) ORDER BY r",
    ]);
}

#[test]
fn a_select_alias_is_invisible_outside_the_three_clauses_that_install_it() {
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
fn a_value_tables_fields_are_visible_unqualified_and_collide_with_columns() {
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
fn a_value_tables_qualified_field_is_ambiguous_by_its_range_variables_namelist() {
    assert_upstream_replies_with_evidence(
        &[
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
                "SELECT x FROM (SELECT AS VALUE STRUCT(1 AS x)) t, (SELECT 2 AS x) u",
                "ERROR: Column name x is ambiguous [at 1:8]",
            ),
            (
                "SELECT x FROM UNNEST([STRUCT(1 AS x)]) t, (SELECT 2 AS x) u",
                "ERROR: Column name x is ambiguous [at 1:8]",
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
        ],
        "the namelist sentence belongs to the first name after a value table's \
         range variable, and only while that name is still a range-variable target; once \
         grouping has rewritten the alias, `x.a` is a plain field access and the struct's \
         sentence is right. The two `Column name x is ambiguous` rows are the live \
         service's dry-run replies of 2026-07-31; the rest are `googlesql-frontend`'s",
    );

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
fn multiway_unnest_is_rejected_with_the_services_own_sentences() {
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
fn an_unnest_operands_rejections_are_the_services_own() {
    assert_upstream_replies_with_evidence(
        &[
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
            (
                "SELECT 1 FROM UNNEST([1]) a, UNNEST([2]) a",
                "ERROR: Duplicate alias a found [at 1:42]",
            ),
            (
                "SELECT 1 FROM UNNEST([1]) AS a, UNNEST([2]) AS a",
                "ERROR: Duplicate alias a found [at 1:45]",
            ),
            (
                "SELECT 1 FROM UNNEST([1]) AS a WITH OFFSET AS a",
                "ERROR: Duplicate alias a found [at 1:44]",
            ),
        ],
        "the last three are the service's own replies (dry runs 2026-08-04), and what they \
         settle is which node a duplicate alias is reported at: upstream's whole ASTAlias, \
         not its identifier. Written `AS` moves the position left by its own width, so the \
         two spellings have to be pinned together or the difference is invisible",
    );

    for sql in [
        "SELECT 1 FROM UNNEST([1]) a CROSS JOIN UNNEST([2]) b ON TRUE",
        "SELECT 1 FROM UNNEST([1]) a JOIN UNNEST([2]) b",
    ] {
        analyze(sql, &catalog()).unwrap_or_else(|e| panic!("`{sql}` should resolve, got {e:?}"));
    }
}

#[test]
fn a_from_clause_path_starting_from_a_preceding_scan_is_an_array_scan_and_never_a_missing_table() {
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
        "`tt.arr` after a preceding FROM item is a path into that item's array-valued field, \
         never a table name: the service accepts this statement outright (dry run 2026-08-04), \
         so no catalog lookup for `tt.arr` may happen at all"
    );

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
        "with no alias written the element column takes the path's last name — upstream's \
         GetAliasForExpression — where an UNNEST operand with no alias gets an internal one \
         instead, and the service accepts this statement outright (dry run 2026-08-04)"
    );

    for sql in [
        "SELECT e FROM (SELECT [1,2] AS arr) AS tt LEFT JOIN tt.arr AS e ON true",
        "SELECT e, o FROM (SELECT [1,2] AS arr) AS tt, tt.arr AS e WITH OFFSET AS o",
        "SELECT (SELECT SUM(e) FROM tt.arr AS e) FROM (SELECT [1,2] AS arr) AS tt",
        "SELECT e FROM (SELECT STRUCT([1,2] AS a) AS s) AS tt, tt.s.a AS e",
        "SELECT e FROM (SELECT STRUCT([1,2] AS a) AS s), s.a AS e",
    ] {
        analyze(sql, &catalog()).unwrap_or_else(|e| {
            panic!(
                "the service accepts `{sql}` outright (dry runs 2026-08-04), including the \
                 unaliased-subquery row whose head `s` is a *column* and not a range variable — \
                 a dry run answers that one `Not found: Dataset bigquerytest-503519:s`, which is \
                 BigQuery's pre-analysis table-reference fetch and not its resolver. The \
                 discriminator that separates the two layers is \
                 `SELECT e.c_int64 FROM (SELECT STRUCT([1,2] AS sweep) AS sq_scratch), \
                 sq_scratch.sweep AS e`, where `sq_scratch.sweep` is a table that really exists \
                 in the live project so the fetch succeeds: the service still answers `Cannot \
                 access field c_int64 on a value with type INT64 at [1:10]` (dry run \
                 2026-08-04), which is the column having won. Got {e:?}"
            )
        });
    }

    let missing_column = err("SELECT e, no_such_col FROM (SELECT [1,2] AS arr) AS tt, tt.arr AS e");
    assert_eq!(
        missing_column.bigquery_string(),
        "Unrecognized name: no_such_col at [1:11]",
        "the service names the unrecognized column and not the path (dry run 2026-08-04)"
    );
    assert_eq!(
        missing_column.analysis_kind(),
        Some(AnalysisKind::NameNotFound),
        "asking the catalog for `tt.arr` and reporting its miss would classify this \
         TableNotFound, which `smallquery-gcp-api` turns into a 404 `notFound` for a statement \
         whose only fault is a column name — a 400 `invalidQuery` on every surface"
    );

    for (sql, reply) in [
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
        assert_eq!(
            error.bigquery_string(),
            reply,
            "every reply here is the live service's for that exact statement (dry runs \
             2026-08-04). The join labels are the path as written where an UNNEST operand reads \
             `UNNEST expression`. {sql}"
        );
        assert_ne!(
            error.analysis_kind(),
            Some(AnalysisKind::TableNotFound),
            "a path into a preceding scan never reaches the catalog, so none of its refusals is \
             a 404: {sql}"
        );
    }
}

const IMPLICIT_HEAD_SUBQUERY: &str =
    "(SELECT s.* FROM (SELECT STRUCT(STRUCT([1,2] AS sweep) AS sq_scratch) AS s))";

const EXPLICIT_HEAD_SUBQUERY: &str =
    "(SELECT s.sq_scratch FROM (SELECT STRUCT(STRUCT([1,2] AS sweep) AS sq_scratch) AS s))";

const VALUE_TABLE_SUBQUERY: &str = "(SELECT AS STRUCT STRUCT([1,2] AS sweep) AS sq_scratch) AS vt";

const WHY_SQ_SCRATCH_AND_SWEEP: &str = "`sq_scratch` names a dataset and `sq_scratch.sweep` a table that really exist in \
     bigquerytest-503519, so BigQuery's pre-analysis table-reference fetch succeeds and its \
     *resolver* is the layer that answers — a made-up head answers `Not found: Dataset ...` \
     instead and settles nothing. Every reply below is that resolver's, measured by free dry \
     run on 2026-08-05.";

#[test]
fn a_from_clause_array_path_headed_by_an_implicit_column_or_a_value_table_field_is_refused() {
    for (sql, reply) in [
        (
            format!("SELECT 1 FROM {IMPLICIT_HEAD_SUBQUERY}, sq_scratch.sweep"),
            "Aliases referenced in the from clause must refer to preceding scans, and cannot \
             refer to columns on those scans. sq_scratch refers to a column and must be \
             qualified with a table name. at [1:93]",
        ),
        (
            format!("SELECT (SELECT COUNT(*) FROM sq_scratch.sweep) FROM {IMPLICIT_HEAD_SUBQUERY}"),
            "Aliases referenced in the from clause must refer to preceding scans, and cannot \
             refer to columns on those scans. sq_scratch refers to a column and must be \
             qualified with a table name. at [1:30]",
        ),
        (
            format!("SELECT 1 FROM {IMPLICIT_HEAD_SUBQUERY} LEFT JOIN sq_scratch.sweep ON TRUE"),
            "Aliases referenced in the from clause must refer to preceding scans, and cannot \
             refer to columns on those scans. sq_scratch refers to a column and must be \
             qualified with a table name. at [1:102]",
        ),
        (
            format!("FROM {IMPLICIT_HEAD_SUBQUERY} |> JOIN sq_scratch.sweep ON TRUE"),
            "Aliases referenced in the from clause must refer to preceding scans, and cannot \
             refer to columns on those scans. sq_scratch refers to a column and must be \
             qualified with a table name. at [1:91]",
        ),
        (
            format!("SELECT 1 FROM {IMPLICIT_HEAD_SUBQUERY} CROSS JOIN sq_scratch.sweep"),
            "Aliases referenced in the from clause must refer to preceding scans, and cannot \
             refer to columns on those scans. sq_scratch refers to a column and must be \
             qualified with a table name. at [1:103]",
        ),
        (
            format!(
                "SELECT 1 FROM {IMPLICIT_HEAD_SUBQUERY} WHERE EXISTS(SELECT 1 FROM \
                 sq_scratch.sweep)"
            ),
            "Aliases referenced in the from clause must refer to preceding scans, and cannot \
             refer to columns on those scans. sq_scratch refers to a column and must be \
             qualified with a table name. at [1:119]",
        ),
        (
            format!("SELECT 1 FROM {IMPLICIT_HEAD_SUBQUERY}, sq_scratch.sweep WITH OFFSET"),
            "Aliases referenced in the from clause must refer to preceding scans, and cannot \
             refer to columns on those scans. sq_scratch refers to a column and must be \
             qualified with a table name. at [1:93]",
        ),
        (
            format!("SELECT 1 FROM {IMPLICIT_HEAD_SUBQUERY} AS t, sq_scratch.sweep"),
            "Aliases referenced in the from clause must refer to preceding scans, and cannot \
             refer to columns on those scans. sq_scratch refers to a column and must be \
             qualified with a table name. at [1:98]",
        ),
        (
            format!("FROM {IMPLICIT_HEAD_SUBQUERY} |> WHERE TRUE |> JOIN sq_scratch.sweep ON TRUE"),
            "Aliases referenced in the from clause must refer to preceding scans, and cannot \
             refer to columns on those scans. sq_scratch refers to a column and must be \
             qualified with a table name. at [1:105]",
        ),
        (
            format!(
                "CREATE VIEW sq_scratch.review_v AS SELECT 1 FROM {IMPLICIT_HEAD_SUBQUERY}, \
                 sq_scratch.sweep"
            ),
            "Aliases referenced in the from clause must refer to preceding scans, and cannot \
             refer to columns on those scans. sq_scratch refers to a column and must be \
             qualified with a table name. at [1:128]",
        ),
        (
            format!("SELECT 1 FROM {VALUE_TABLE_SUBQUERY}, sq_scratch.sweep"),
            "Aliases referenced in the from clause must refer to preceding scans, and cannot \
             refer to columns or fields on those scans. sq_scratch refers to a field and must \
             be qualified with a table name. at [1:78]",
        ),
        (
            format!("SELECT 1 FROM {VALUE_TABLE_SUBQUERY} CROSS JOIN sq_scratch.sweep"),
            "Aliases referenced in the from clause must refer to preceding scans, and cannot \
             refer to columns or fields on those scans. sq_scratch refers to a field and must \
             be qualified with a table name. at [1:88]",
        ),
    ] {
        let error = err(&sql);
        assert_eq!(
            error.bigquery_string(),
            reply,
            "{WHY_SQ_SCRATCH_AND_SWEEP} The `s.*` rows differ from the accepted \
             `SELECT s.sq_scratch` only in the star, and the value-table rows differ from the \
             accepted `vt.sq_scratch.sweep` only in the missing qualifier — the head name, the \
             array field and the catalog are identical across each pair, so what the sentence \
             turns on is the head's own kind and nothing else. The rows past the first \
             enumerate the syntactic slots one condition now reaches — comma join, LEFT and \
             CROSS JOIN, a scalar subquery's FROM, an EXISTS subquery's FROM, a pipe JOIN with \
             and without a preceding pipe operator, WITH OFFSET, a subquery carrying its own \
             range variable, and a CREATE VIEW body — and each was asked separately, because a \
             rejection is as wide as its condition and not as wide as the query that motivated \
             it. {sql}"
        );
        assert_ne!(
            error.analysis_kind(),
            Some(AnalysisKind::TableNotFound),
            "smallquery-engine's db.rs turns TableNotFound into a 404 `notFound`, and this \
             refusal is a 400 on every surface: the head *was* found, and refused for what it \
             is. {sql}"
        );
    }

    for sql in [
        format!("SELECT 1 FROM {EXPLICIT_HEAD_SUBQUERY}, sq_scratch.sweep"),
        format!("SELECT 1 FROM {VALUE_TABLE_SUBQUERY}, vt.sq_scratch.sweep"),
        format!("SELECT 1 FROM {IMPLICIT_HEAD_SUBQUERY} AS t, t.sq_scratch.sweep"),
    ] {
        analyze(&sql, &catalog()).unwrap_or_else(|e| {
            panic!(
                "{WHY_SQ_SCRATCH_AND_SWEEP} The service accepts this one: a select item \
                     written out is explicit whatever a star expansion of the same column would \
                     be, and the very column the star made implicit is reachable again through \
                     a range variable, whether the range variable is a value table's or a \
                     subquery's alias. `{sql}` answered {e:?}"
            )
        });
    }
}

const RENAMED_HEAD_PIPELINE: &str = "FROM (SELECT s.* FROM (SELECT STRUCT(STRUCT([1,2] AS sweep) AS other) AS s)) \
     |> RENAME other AS sq_scratch |> JOIN sq_scratch.sweep ON TRUE";

const SET_OPERATION_OVER_IMPLICIT_HEADS: &str = "SELECT 1 FROM (SELECT s.* FROM (SELECT STRUCT(STRUCT([1,2] AS sweep) AS sq_scratch) AS s) \
     UNION ALL SELECT s.* FROM (SELECT STRUCT(STRUCT([3] AS sweep) AS sq_scratch) AS s)), \
     sq_scratch.sweep";

const SET_OPERATION_OVER_EXPLICIT_HEADS: &str = "SELECT 1 FROM (SELECT STRUCT([1,2] AS sweep) AS sq_scratch \
     UNION ALL SELECT STRUCT([3] AS sweep)), sq_scratch.sweep";

#[test]
fn the_operators_a_head_columns_explicitness_survives_and_the_ones_that_replace_it() {
    for (sql, reply) in [
        (
            RENAMED_HEAD_PIPELINE.to_string(),
            "Aliases referenced in the from clause must refer to preceding scans, and cannot \
             refer to columns on those scans. sq_scratch refers to a column and must be \
             qualified with a table name. at [1:116]",
        ),
        (
            format!(
                "FROM {IMPLICIT_HEAD_SUBQUERY} |> RENAME sq_scratch AS sq_scratch \
                 |> JOIN sq_scratch.sweep ON TRUE"
            ),
            "Aliases referenced in the from clause must refer to preceding scans, and cannot \
             refer to columns on those scans. sq_scratch refers to a column and must be \
             qualified with a table name. at [1:126]",
        ),
        (
            SET_OPERATION_OVER_IMPLICIT_HEADS.to_string(),
            "Aliases referenced in the from clause must refer to preceding scans, and cannot \
             refer to columns on those scans. sq_scratch refers to a column and must be \
             qualified with a table name. at [1:176]",
        ),
        (
            format!(
                "WITH q AS {IMPLICIT_HEAD_SUBQUERY} SELECT 1 FROM q, \
                 sq_scratch.sweep"
            ),
            "Aliases referenced in the from clause must refer to preceding scans, and cannot \
             refer to columns on those scans. sq_scratch refers to a column and must be \
             qualified with a table name. at [1:105]",
        ),
    ] {
        assert_eq!(
            err(&sql).bigquery_string(),
            reply,
            "{WHY_SQ_SCRATCH_AND_SWEEP} Each row carries an implicit head through one operator \
             and asks whether it is still implicit on the far side: a pipe RENAME onto a fresh \
             name, a pipe RENAME onto its own name, a set operation reading its first input's \
             column, and a WITH reference. The RENAME rows are the load-bearing ones, because \
             upstream disagrees with the service there: `NameList::MergeFrom` writes \
             `is_explicit=true` for a renamed column (name_scope.cc, the `renamed_column` \
             branch) and would accept both, where the service refuses both. Porting that line \
             is what this pin exists to stop. {sql}"
        );
    }

    for sql in [
        format!(
            "FROM {IMPLICIT_HEAD_SUBQUERY} |> SET sq_scratch = STRUCT([3,4] AS sweep) \
             |> JOIN sq_scratch.sweep ON TRUE"
        ),
        SET_OPERATION_OVER_EXPLICIT_HEADS.to_string(),
        "WITH q AS (SELECT STRUCT([1,2] AS sweep) AS sq_scratch) SELECT 1 FROM q, \
         sq_scratch.sweep"
            .to_string(),
        format!("SELECT 1 FROM {IMPLICIT_HEAD_SUBQUERY}, UNNEST(sq_scratch.sweep)"),
        format!("SELECT 1 FROM {VALUE_TABLE_SUBQUERY}, UNNEST(sq_scratch.sweep)"),
    ] {
        analyze(&sql, &catalog()).unwrap_or_else(|e| {
            panic!(
                "{WHY_SQ_SCRATCH_AND_SWEEP} The service accepts this one, and each row says \
                     why a head this gate would otherwise refuse is allowed here: a pipe SET \
                     writes a replacement column the query text names, a set operation and a \
                     WITH reference both carry their first input's explicitness rather than \
                     inventing one, and the two UNNEST rows resolve an *expression* — upstream \
                     reaches the five-arm switch only under `table_ref->path_expr() != nullptr` \
                     (resolver_query.cc), so the same name refused a comma to the left of it is \
                     accepted inside UNNEST. `{sql}` answered {e:?}"
            )
        });
    }
}

#[test]
fn a_lateral_operand_is_rejected_with_the_services_own_sentence() {
    let lateral = [
        "SELECT * FROM KeyValue AS t, LATERAL (SELECT t.Key AS x)",
        "SELECT * FROM KeyValue AS t JOIN LATERAL (SELECT 1 AS x) ON TRUE",
        "SELECT * FROM KeyValue AS t, LATERAL nosuchtvf(t.Key)",
        "SELECT * FROM LATERAL (SELECT 1 AS x) CROSS JOIN KeyValue",
    ];
    assert_analysis_error(&lateral);
    for sql in lateral {
        let msg = err(sql).to_string();
        assert!(
            msg.contains("LATERAL join is not supported"),
            "`{sql}` answered `{msg}`"
        );
    }
    let e = err("SELECT * FROM LATERAL (SELECT 1 AS x)");
    assert_eq!(
        e.upstream_string(),
        "ERROR: LATERAL join is not supported [at 1:15]"
    );
}

#[test]
fn group_rows_is_refused_with_all_three_of_upstreams_sentences() {
    let cases = [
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
    ];
    for (sql, expected) in cases {
        assert_eq!(err(sql).upstream_string(), expected, "for `{sql}`");
    }
}

#[test]
fn a_catalog_value_tables_range_variable_is_the_value_itself() {
    use bigquerysql::{Column, SimpleCatalog, SimpleTable, StructField, Type};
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
    for sql in [
        "SELECT t + 1 AS v FROM ints t",
        "SELECT t.a FROM pairs t",
        "SELECT t FROM plain t",
    ] {
        assert!(
            analyze(sql, &catalog).is_ok(),
            "`{sql}`: over `CREATE TABLE FUNCTION sq_scratch.tc_vt_scalar() AS (SELECT AS VALUE \
             1)` real_bigquery executed `SELECT t + 1 AS v FROM sq_scratch.tc_vt_scalar() t` to \
             2 (2026-11-07): an aliased range variable is the value itself"
        );
    }
    for sql in ["SELECT ints + 1 AS v FROM ints", "SELECT a FROM pairs"] {
        assert!(
            analyze(sql, &catalog).is_ok(),
            "`{sql}`: an unaliased table name is its own range variable, which a table function \
             call lacks and a WITH table has. real_bigquery accepts `WITH ints AS (SELECT AS \
             VALUE 1) SELECT ints + 1 AS v FROM ints` and `WITH pairs AS (SELECT AS VALUE \
             STRUCT(1 AS a, 'x' AS b)) SELECT a FROM pairs` (dry runs, 2026-11-07)"
        );
    }
    assert_eq!(
        analyze("SELECT value FROM ints", &catalog)
            .unwrap_err()
            .upstream_string(),
        "ERROR: Unrecognized name: value [at 1:8]",
        "real_bigquery names no column of a value table: `WITH ints AS (SELECT AS VALUE 1 AS \
         value) SELECT value FROM ints` answers `Unrecognized name: value at [1:50]` (dry run, \
         2026-11-07)"
    );
    let ordinary = analyze("SELECT plain + 1 FROM plain", &catalog)
        .unwrap_err()
        .message()
        .to_string();
    assert!(
        ordinary.starts_with(
            "No matching signature for operator +\n  Argument types: STRUCT<a INT64>, INT64\n"
        ),
        "the control: an ordinary table's range variable is a STRUCT row, and real_bigquery \
         answered `WITH plain AS (SELECT 1 AS a) SELECT plain + 1 AS v FROM plain` with this \
         sentence (dry run, 2026-11-07); got {ordinary:?}"
    );
}

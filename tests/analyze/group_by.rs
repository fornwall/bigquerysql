use super::{assert_resolves, assert_upstream_replies, err, resolved};
use bigquerysql::{AnalysisKind, Error};

#[track_caller]
fn assert_aggregates(sqls: &[&str]) {
    for sql in sqls {
        assert!(
            resolved(sql).contains("AggregateScan"),
            "{sql} should have resolved"
        );
    }
}

#[test]
fn select_distinct_groups_by_the_projected_output() {
    assert_eq!(
        resolved("SELECT ALL x FROM t").trim_end(),
        resolved("SELECT x FROM t").trim_end(),
    );
    let one = resolved("SELECT DISTINCT x FROM t");
    assert!(one.contains("AggregateScan [$distinct.x#"));
    assert!(one.contains("x#") && one.contains(":= ColumnRef("));

    let two = resolved("SELECT DISTINCT x, label FROM t");
    assert!(two.contains("AggregateScan [$distinct.x#"));
    assert!(two.contains("$distinct.label#"));

    assert_eq!(
        err("SELECT DISTINCT 1").bigquery_string(),
        "Query without FROM clause cannot use SELECT DISTINCT at [1:1]",
    );
}

#[test]
fn grouping_constructs_build_grouping_set_nodes() {
    assert!(resolved("SELECT x FROM t GROUP BY ALL").contains("AggregateScan"));
    assert!(
        resolved("SELECT x + RAND() AS z, x, COUNT(*) FROM t GROUP BY ALL")
            .contains("AggregateScan")
    );
    assert_eq!(
        err("SELECT x + RAND() AS z, label, COUNT(*) FROM t GROUP BY ALL").bigquery_string(),
        "Column `z`, which is included in the grouping list by GROUP BY ALL, contains a volatile \
         expression which must be explicitly listed as a group by key. To include this expression \
         in GROUP BY, explicitly enumerate group by columns at [1:8]",
    );
    assert!(resolved("SELECT x FROM t GROUP BY ROLLUP(x)").contains("grouping sets: ROLLUP"));
    assert!(resolved("SELECT x FROM t GROUP BY CUBE(x)").contains("grouping sets: CUBE"));
    assert!(
        resolved("SELECT x FROM t GROUP BY GROUPING SETS(x, ())").contains("grouping sets: SET")
    );
    assert!(resolved("SELECT COUNT(*) FROM t GROUP BY ()").contains("AggregateScan"));
    let grouping = resolved("SELECT x, GROUPING(x) FROM t GROUP BY ROLLUP(x)");
    assert!(grouping.contains("grouping_call:"));
    assert!(grouping.contains("GROUPING($groupby.x"));
    assert_eq!(
        err("SELECT GROUPING(label) FROM t GROUP BY ROLLUP(x)").upstream_string(),
        "ERROR: GROUPING must have an argument that exists within the group-by expression list. \
         [at 1:8]",
    );

    for sql in [
        "SELECT ARRAY_AGG(x IGNORE NULLS) FROM t",
        "SELECT ARRAY_AGG(x) FROM t",
        "SELECT STRING_AGG(label) FROM t",
    ] {
        assert!(
            resolved(sql).contains("AggregateScan"),
            "{sql} should resolve through the aggregate catalog"
        );
    }
    assert!(resolved("SELECT ANY_VALUE(x HAVING MAX label) FROM t").contains("HAVING MAX"));
    assert_eq!(
        err("SELECT x FROM t GROUP BY x, ROLLUP(x)").bigquery_string(),
        "The GROUP BY clause only supports ROLLUP when there are no other grouping elements at [1:29]",
    );
}

#[test]
fn grouping_matches_its_argument_against_how_a_group_by_ordinal_or_alias_was_written() {
    for sql in [
        "SELECT x+1 AS x1, GROUPING(x+1) FROM t GROUP BY 1 ORDER BY x1",
        "SELECT x+1 AS x1, GROUPING(x+1) FROM t GROUP BY x1 ORDER BY x1",
        "SELECT x+1 AS x1, GROUPING(x+1) FROM t GROUP BY 1 ORDER BY GROUPING(x+1), GROUPING(x1)",
        "SELECT x+1 AS x1, GROUPING(x+1) FROM t GROUP BY GROUPING SETS(1, x+1, x1) ORDER BY x1",
        "SELECT x+1 AS x1, GROUPING(x+1) FROM t GROUP BY ROLLUP(1, x+1, label) \
         ORDER BY GROUPING(x+1)",
        "SELECT x+1 AS x1, GROUPING(x+1) FROM t GROUP BY CUBE(1, x1, label) ORDER BY GROUPING(x1)",
    ] {
        assert!(
            resolved(sql).contains("grouping_call: $grouping_call1"),
            "the service accepts `{sql}` (dry run, 2026-08-04)"
        );
    }

    assert_eq!(
        err("SELECT x+1 AS x1, GROUPING(x+2) FROM t GROUP BY 1 ORDER BY x1").bigquery_string(),
        "GROUPING must have an argument that exists within the group-by expression list. at [1:19]",
        "what the service answers for the same query with `a` for `x` (dry run, 2026-08-04)"
    );
    assert_eq!(
        err("SELECT x+1 AS x1, GROUPING(x1) FROM t GROUP BY 1").bigquery_string(),
        "Unrecognized name: x1 at [1:28]",
        "the select list cannot see its own alias, which the service answers the same way",
    );
}

#[test]
fn grouping_without_a_group_by_key_is_refused_where_the_call_was_written() {
    const SENTENCE: &str =
        "GROUPING must have an argument that exists within the group-by expression list.";
    for (sql, at) in [
        ("SELECT GROUPING(x) FROM t", "[1:8]"),
        ("SELECT GROUPING(1) FROM t", "[1:8]"),
        ("SELECT GROUPING(x) FROM t GROUP BY ()", "[1:8]"),
        ("SELECT COUNT(*) AS n, GROUPING(x) FROM t", "[1:23]"),
        (
            "FROM t |> AGGREGATE COUNT(*) AS n, GROUPING(x) AS g",
            "[1:36]",
        ),
        (
            "SELECT (SELECT GROUPING(y) FROM UNNEST([1]) AS y) AS c",
            "[1:16]",
        ),
    ] {
        assert_eq!(
            err(sql).bigquery_string(),
            format!("{SENTENCE} at {at}"),
            "the service answers this sentence, at the call, for the same shape written over \
             UNNEST (dry run, 2026-09-15); the goldens pin those statements verbatim"
        );
    }

    for sql in [
        "SELECT COUNT(*) AS n FROM t ORDER BY GROUPING(x)",
        "SELECT COUNT(*) AS n FROM t HAVING GROUPING(x) = 0",
    ] {
        assert_eq!(
            err(sql).analysis_kind(),
            Some(AnalysisKind::InvalidClauseArgument),
            "the service refuses this shape too, but answers internal error 80038528 rather \
             than a sentence (dry run over UNNEST, 2026-09-15), so only the refusal is pinned"
        );
    }

    assert_eq!(
        err("SELECT * FROM (SELECT 1 AS a, 2 AS b) PIVOT(GROUPING(b) FOR a IN (1))")
            .bigquery_string(),
        "PIVOT expression must be an aggregate function call at [1:45]",
        "a PIVOT expression has no group-by list for GROUPING to name, and the service answers \
         its PIVOT shape sentence rather than the GROUPING one (dry run, 2026-09-15)"
    );

    assert_resolves(&[
        "SELECT GROUPING(x) FROM t GROUP BY x",
        "SELECT x, GROUPING(x) FROM t GROUP BY ALL",
        "FROM t |> AGGREGATE COUNT(*) AS n, GROUPING(x) AS g GROUP BY x",
    ]);
}

#[test]
fn a_grouping_call_answers_its_own_refusals_before_the_deferred_group_by_one() {
    for (sql, message) in [
        (
            "SELECT SAFE.GROUPING(x) FROM t",
            "Function `GROUPING` does not support SAFE error mode",
        ),
        (
            "SELECT GROUPING(DISTINCT x) FROM t",
            "Aggregate function GROUPING does not support DISTINCT in arguments",
        ),
        (
            "SELECT GROUPING(x) OVER () FROM t",
            "Aggregate function GROUPING does not support an OVER clause",
        ),
        (
            "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon=1.0) GROUPING(x) FROM t",
            "GROUPING function is not supported in differential privacy queries",
        ),
        (
            "CREATE AGGREGATE FUNCTION d.f(x INT64) AS (GROUPING(x))",
            "GROUPING function is not supported in SQL function body.",
        ),
    ] {
        assert_eq!(
            err(sql).message(),
            message,
            "a rule that fires while the call itself resolves outranks the group-by key check, \
             which can only be settled once the whole aggregation is finished"
        );
    }
}

#[test]
fn a_field_path_written_twice_in_group_by_is_one_grouping_key() {
    for (sql, key) in [
        (
            "SELECT COUNT(*) AS n FROM KeyValue GROUP BY Key, Key",
            "group_by: Key#4 := ColumnRef(KeyValue.Key#1) [INT64]",
        ),
        (
            "SELECT COUNT(*) AS n FROM nested GROUP BY st.a, st.a",
            "group_by: a#4 := GetStructField(ColumnRef(nested.st#2) \
             [STRUCT<a INT64, b STRING>], 0) [INT64]",
        ),
        (
            "SELECT COUNT(*) AS n FROM protos GROUP BY p.key, p.key",
            "group_by: key#3 := GetProtoField(ColumnRef(protos.p#1) \
             [`pkg.TestMessage`], key) [INT64]",
        ),
        (
            "SELECT COUNT(*) AS n FROM protos GROUP BY p.(pkg.ext), p.(pkg.ext)",
            "group_by: $groupbycol1#3 := GetProtoField(ColumnRef(protos.p#1) \
             [`pkg.TestMessage`], ext) [STRING]",
        ),
        (
            "CREATE TABLE FUNCTION tf(n INT64) AS \
             SELECT COUNT(*) AS c FROM KeyValue GROUP BY n, n",
            "group_by: n#4 := ArgumentRef(n) [INT64]",
        ),
    ] {
        let dump = resolved(sql);
        assert!(dump.contains(key), "{sql}\n{dump}");
        assert_eq!(
            dump.matches("group_by:").count(),
            1,
            "a path written twice is one grouping key whatever the container: {sql}\n{dump}",
        );
    }
}

#[test]
fn a_function_argument_is_never_the_same_expression_for_group_by() {
    let sql = "CREATE TABLE FUNCTION tf(n INT64) AS \
               SELECT ARRAY_AGG(DISTINCT n ORDER BY n) AS c FROM KeyValue";
    let e = err(sql);
    assert!(
        matches!(
            &e,
            Error::Analysis { message, position, .. }
                if message
                    == "An aggregate function that has both DISTINCT and ORDER BY arguments \
                        can only ORDER BY expressions that are arguments to the function"
                    && position.is_some_and(|p| p.column == 75)
        ),
        "two occurrences of one function argument never match for GROUP BY. Real BigQuery \
         answers `CREATE TABLE FUNCTION sq_scratch.zz_argref_tf(n INT64) AS SELECT \
         ARRAY_AGG(DISTINCT n ORDER BY n) AS c FROM UNNEST([1,2])` with `An aggregate function \
         that has both DISTINCT and ORDER BY arguments can only ORDER BY expressions that are \
         arguments to the function at [1:96]` (dry run, 2026-08-06): {e:?}",
    );
}

#[test]
fn the_group_by_column_takes_the_select_alias_and_the_ordinal_resolves_to_it() {
    let by_ordinal = resolved("SELECT Key AS k FROM KeyValue GROUP BY 1");
    let by_alias = resolved("SELECT Key AS k FROM KeyValue GROUP BY k");
    assert_eq!(by_ordinal, by_alias);
    assert_eq!(
        by_ordinal.trim_end(),
        "\
QueryStmt
  output_columns:
    k := $groupby.k#3 [INT64]
  ProjectScan [$groupby.k#3]
    AggregateScan [$groupby.k#3]
      group_by: k#3 := ColumnRef(KeyValue.Key#1) [INT64]
      TableScan(KeyValue) [KeyValue.Key#1] column_index_list=[0]",
    );
}

#[test]
fn an_analytic_select_item_cannot_be_a_group_by_key() {
    assert_upstream_replies(&[
        (
            "SELECT ROW_NUMBER() OVER () AS r FROM (SELECT 1 AS x, 2 AS y) GROUP BY r",
            "ERROR: Column r contains an analytic function, which is not allowed in GROUP BY \
             [at 1:72]",
        ),
        (
            "SELECT ROW_NUMBER() OVER () AS r FROM (SELECT 1 AS x, 2 AS y) GROUP BY 1",
            "ERROR: Column 1 contains an analytic function, which is not allowed in GROUP BY \
             [at 1:72]",
        ),
        (
            "SELECT SUM(x) OVER () AS r FROM (SELECT 1 AS x, 2 AS y) GROUP BY r",
            "ERROR: Column r contains an analytic function, which is not allowed in GROUP BY \
             [at 1:66]",
        ),
        (
            "SELECT ROW_NUMBER() OVER () AS r, SUM(x) FROM (SELECT 1 AS x, 2 AS y) GROUP BY 2",
            "ERROR: Column 2 contains an aggregation function, which is not allowed in GROUP BY \
             [at 1:80]",
        ),
        (
            "SELECT SUM(x) + ROW_NUMBER() OVER () AS r FROM (SELECT 1 AS x, 2 AS y) GROUP BY r",
            "ERROR: Column r contains an aggregation function, which is not allowed in GROUP BY \
             [at 1:81]",
        ),
        (
            "SELECT SUM(x) AS s FROM (SELECT 1 AS x, 2 AS y) GROUP BY s.a",
            "ERROR: Column s contains an aggregation function, which is not allowed in GROUP BY \
             [at 1:58]",
        ),
    ]);
    assert_resolves(&[
        "SELECT ROW_NUMBER() OVER () AS r FROM (SELECT 1 AS x, 2 AS y)",
        "SELECT ROW_NUMBER() OVER () AS r FROM (SELECT 1 AS x, 2 AS y) ORDER BY r",
        "SELECT x AS r FROM (SELECT 1 AS x, 2 AS y) GROUP BY r",
    ]);
}

#[test]
fn a_group_by_modifier_is_reported_at_the_query_level_group_by_item_first() {
    assert_upstream_replies(&[
        (
            "SELECT SUM(SUM(x) GROUP BY y) AS s FROM (SELECT 1 AS x, 2 AS y) GROUP BY s",
            "ERROR: Column s contains a GROUP BY modifier, which is not allowed in GROUP BY \
             [at 1:74]",
        ),
        (
            "SELECT SUM(x GROUP BY y) OVER () AS r FROM (SELECT 1 AS x, 2 AS y) GROUP BY r",
            "ERROR: Column r contains a GROUP BY modifier, which is not allowed in GROUP BY \
             [at 1:77]",
        ),
        (
            "SELECT SUM(x GROUP BY y) OVER () AS r FROM (SELECT 1 AS x, 2 AS y) GROUP BY 1",
            "ERROR: Column 1 contains a GROUP BY modifier, which is not allowed in GROUP BY \
             [at 1:77]",
        ),
    ]);
}

#[test]
fn the_aggregation_rejections_are_upstreams() {
    assert_upstream_replies(&[
        (
            "SELECT Key, Value FROM KeyValue GROUP BY Key",
            "ERROR: SELECT list expression references column Value which is neither grouped nor \
             aggregated [at 1:13]",
        ),
        (
            "SELECT kv.Value FROM KeyValue kv GROUP BY kv.Key",
            "ERROR: SELECT list expression references kv.Value which is neither grouped nor \
             aggregated [at 1:8]",
        ),
        (
            "SELECT Key FROM KeyValue GROUP BY Key HAVING Value > 'x'",
            "ERROR: HAVING clause expression references column Value which is neither grouped \
             nor aggregated [at 1:46]",
        ),
        (
            "SELECT * FROM KeyValue GROUP BY Key",
            "ERROR: Star expansion expression references column Value which is neither grouped \
             nor aggregated [at 1:8]",
        ),
        (
            "SELECT (Key + 1) + 2 FROM KeyValue GROUP BY Key + 1",
            "ERROR: SELECT list expression references column Key which is neither grouped nor \
             aggregated [at 1:9]",
        ),
        (
            "SELECT Key FROM KeyValue WHERE COUNT(*) > 1",
            "ERROR: Aggregate function COUNT(*) not allowed in WHERE clause [at 1:32]",
        ),
        (
            "SELECT COUNT(*)",
            "ERROR: Aggregate function COUNT(*) not allowed in SELECT without FROM clause \
             [at 1:8]",
        ),
        (
            "SELECT SUM(1)",
            "ERROR: Aggregate function SUM not allowed in SELECT without FROM clause [at 1:8]",
        ),
        (
            "SELECT COUNT(*) FROM KeyValue GROUP BY COUNT(*)",
            "ERROR: Aggregate function COUNT(*) not allowed in GROUP BY [at 1:40]",
        ),
        (
            "SELECT SUM(COUNT(*)) FROM KeyValue",
            "ERROR: Multi-level aggregation requires the enclosing aggregate function to have \
             one or more GROUP BY modifiers. [at 1:8]",
        ),
        (
            "SELECT Key FROM KeyValue GROUP BY 5",
            "ERROR: GROUP BY is out of SELECT column number range: 5 [at 1:35]",
        ),
        (
            "SELECT Key FROM KeyValue GROUP BY TRUE",
            "ERROR: Cannot GROUP BY literal values [at 1:35]",
        ),
        (
            "SELECT COUNT(*) c FROM KeyValue GROUP BY 1",
            "ERROR: Column 1 contains an aggregation function, which is not allowed in GROUP BY \
             [at 1:42]",
        ),
        (
            "SELECT 1 + SUM(Key) kZz FROM KeyValue GROUP BY kzZ",
            "ERROR: Column kzZ contains an aggregation function, which is not allowed in GROUP \
             BY [at 1:48]",
        ),
        (
            "SELECT Key, Key FROM KeyValue GROUP BY Key",
            "ERROR: Name Key in GROUP BY clause is ambiguous; it may refer to multiple columns \
             in the SELECT-list [at 1:40]",
        ),
        (
            "SELECT Key FROM KeyValue HAVING Key > 1",
            "ERROR: The HAVING clause requires GROUP BY or aggregation to be present [at 1:33]",
        ),
        (
            "SELECT 1 FROM KeyValue HAVING COUNT(*) > 1",
            "ERROR: The HAVING clause only allows aggregation if GROUP BY or SELECT list \
             aggregation is present [at 1:31]",
        ),
        (
            "SELECT Key FROM KeyValue GROUP BY Key HAVING 1",
            "ERROR: HAVING clause should return type BOOL, but returns INT64 [at 1:46]",
        ),
        (
            "SELECT COUNT(DISTINCT *) FROM KeyValue",
            "ERROR: COUNT(*) cannot be used with DISTINCT [at 1:8]",
        ),
        (
            "SELECT SUM(Value) FROM KeyValue",
            "ERROR: No matching signature for aggregate function SUM\n  \
             Argument types: STRING\n  \
             Signature: SUM(INT64)\n    \
             Argument 1: Unable to coerce type STRING to expected type INT64\n  \
             Signature: SUM(FLOAT64)\n    \
             Argument 1: Unable to coerce type STRING to expected type FLOAT64\n  \
             Signature: SUM(NUMERIC)\n    \
             Argument 1: Unable to coerce type STRING to expected type NUMERIC\n  \
             Signature: SUM(BIGNUMERIC)\n    \
             Argument 1: Unable to coerce type STRING to expected type BIGNUMERIC\n  \
             Signature: SUM(INTERVAL)\n    \
             Argument 1: Unable to coerce type STRING to expected type INTERVAL [at 1:8]",
        ),
        (
            "SELECT 1 GROUP BY 1",
            "ERROR: Query without FROM clause cannot have a GROUP BY clause [at 1:10]",
        ),
        (
            "SELECT 1 HAVING TRUE",
            "ERROR: Query without FROM clause cannot have a HAVING clause [at 1:10]",
        ),
    ]);
}

#[test]
fn a_volatile_grouping_key_matches_nothing() {
    assert_upstream_replies(&[(
        "SELECT k * RAND() FROM (SELECT 1 k) GROUP BY k * RAND()",
        "ERROR: SELECT list expression references column k which is neither grouped nor \
         aggregated [at 1:8]",
    )]);
    assert_aggregates(&[
        "SELECT CAST(k AS STRING) FROM (SELECT 1 k) GROUP BY CAST(k AS STRING)",
        "SELECT k IN (1,2) FROM (SELECT 1 k) GROUP BY k IN (1,2)",
        "SELECT [k] FROM (SELECT 1 k) GROUP BY [k]",
    ]);
}

#[test]
fn a_struct_group_by_key_is_bigquerys_own_refusal() {
    assert_upstream_replies(&[
        (
            "SELECT 1 FROM t GROUP BY STRUCT(x AS f)",
            "ERROR: Struct constructors are not supported within group by keys of type STRUCT.",
        ),
        (
            "SELECT 1 FROM t GROUP BY (x, x)",
            "ERROR: Struct constructors are not supported within group by keys of type STRUCT.",
        ),
        (
            "SELECT 1 FROM t GROUP BY IF(TRUE, STRUCT(x AS f), NULL)",
            "ERROR: Struct constructors are not supported within group by keys of type STRUCT.",
        ),
        (
            "SELECT 1 FROM t GROUP BY CAST(NULL AS STRUCT<f INT64>)",
            "ERROR: Struct literals are not supported within group by keys of type STRUCT.",
        ),
    ]);
    assert_aggregates(&[
        "SELECT 1 FROM nested GROUP BY st",
        "SELECT 1 FROM nested GROUP BY st.a",
        "SELECT 1 FROM t GROUP BY [STRUCT(x AS f)]",
        "SELECT 1 FROM t GROUP BY CAST(NULL AS ARRAY<STRUCT<f INT64>>)",
        "SELECT 1 FROM t GROUP BY STRUCT(x AS f).f",
    ]);

    assert_eq!(
        err("SELECT STRUCT(1 AS f) AS s FROM (SELECT 1 x) GROUP BY 1").upstream_string(),
        "ERROR: Struct literals are not supported within group by keys of type STRUCT.",
        "the service's own words for it (dry run, 2026-08-04)"
    );
    assert!(
        resolved(
            "SELECT STRUCT(1 AS f) AS s, COUNT(*) AS n FROM (SELECT 1 x) GROUP BY 1 \
             HAVING COUNT(*) > 0"
        )
        .contains("AggregateScan"),
        "the same GROUP BY 1 with a tail clause is accepted outright (dry run, 2026-08-04)"
    );
}

#[test]
fn distinct_needs_a_groupable_argument_in_two_layers() {
    assert_upstream_replies(&[
        (
            "SELECT COUNT(DISTINCT json_col) FROM JSONTable",
            "ERROR: Aggregate functions with DISTINCT cannot be used with arguments of type \
             JSON [at 1:8]",
        ),
        (
            "SELECT COUNT(DISTINCT geo1) FROM GeographyTable",
            "ERROR: Aggregate functions with DISTINCT cannot be used with arguments of type \
             GEOGRAPHY [at 1:8]",
        ),
        (
            "SELECT COUNT(DISTINCT [json_col]) FROM JSONTable",
            "ERROR: Aggregate functions with DISTINCT cannot be used with arguments of type \
             ARRAY containing JSON [at 1:8]",
        ),
        (
            "SELECT COUNT(DISTINCT arr) FROM nested",
            "ERROR: Aggregate functions with DISTINCT cannot be used with arguments of type ARRAY",
        ),
        (
            "SELECT COUNT(DISTINCT st) FROM nested",
            "ERROR: Aggregate functions with DISTINCT cannot be used with arguments of type STRUCT",
        ),
        (
            "SELECT COUNT(DISTINCT json_col) OVER () FROM JSONTable",
            "ERROR: Analytic aggregate functions with DISTINCT cannot be used with arguments of \
             type JSON [at 1:8]",
        ),
        (
            "SELECT COUNT(DISTINCT arr) OVER () FROM nested",
            "ERROR: Analytic aggregate functions with DISTINCT cannot be used with arguments of \
             type ARRAY",
        ),
    ]);
    for sql in [
        "SELECT COUNT(DISTINCT arr) FROM nested",
        "SELECT COUNT(DISTINCT st) FROM nested",
        "SELECT COUNT(DISTINCT arr) OVER () FROM nested",
    ] {
        let error = err(sql);
        assert_eq!(
            error.analysis_kind(),
            Some(AnalysisKind::ProductRestriction),
            "for `{sql}`"
        );
        assert_eq!(error.span(), None, "for `{sql}`");
    }
    assert!(
        err("SELECT MIN(DISTINCT st) FROM nested")
            .upstream_string()
            .starts_with("ERROR: MIN is not defined for arguments of type STRUCT<"),
    );
    assert_aggregates(&[
        "SELECT COUNT(DISTINCT x) FROM t",
        "SELECT COUNT(arr) FROM nested",
        "SELECT COUNT(st) FROM nested",
        "SELECT COUNT(json_col) FROM JSONTable",
    ]);
}

#[test]
fn distinct_is_refused_on_the_binary_stats_family() {
    assert_upstream_replies(&[
        (
            "SELECT CORR(DISTINCT x, x) FROM UNNEST([1.0, 2.0]) AS x",
            "ERROR: DISTINCT is not allowed for function CORR [at 1:8]",
        ),
        (
            "SELECT COVAR_POP(DISTINCT x, x) FROM UNNEST([1.0, 2.0]) AS x",
            "ERROR: DISTINCT is not allowed for function COVAR_POP [at 1:8]",
        ),
        (
            "SELECT corr(DISTINCT x, x) FROM UNNEST([1.0, 2.0]) AS x",
            "ERROR: DISTINCT is not allowed for function CORR [at 1:8]",
        ),
        (
            "SELECT CORR(DISTINCT nosuchcol, x) FROM UNNEST([1.0, 2.0]) AS x",
            "ERROR: DISTINCT is not allowed for function CORR [at 1:8]",
        ),
        (
            "SELECT CORR(DISTINCT x, x IGNORE NULLS) FROM UNNEST([1.0]) AS x",
            "ERROR: DISTINCT is not allowed for function CORR [at 1:8]",
        ),
        (
            "SELECT CORR(DISTINCT x, x) OVER () FROM UNNEST([1.0, 2.0]) AS x",
            "ERROR: DISTINCT is not allowed for function CORR [at 1:8]",
        ),
        (
            "SELECT SAFE.CORR(DISTINCT x, x) FROM UNNEST([1.0]) AS x",
            "ERROR: DISTINCT is not allowed for function SAFE [at 1:8]",
        ),
        (
            "SELECT 1 FROM UNNEST([1.0]) AS x WHERE CORR(DISTINCT x, x) = 1.0",
            "ERROR: DISTINCT is not allowed for function CORR [at 1:40]",
        ),
        (
            "SELECT 1 FROM UNNEST([1.0]) AS x WHERE CORR(DISTINCT x, x) OVER () = 1.0",
            "ERROR: Analytic function not allowed in WHERE clause [at 1:40]",
        ),
        (
            "SELECT 1 FROM UNNEST([1.0]) AS x GROUP BY CORR(DISTINCT x, x)",
            "ERROR: DISTINCT is not allowed for function CORR [at 1:43]",
        ),
    ]);
    assert_aggregates(&[
        "SELECT CORR(x, x) FROM UNNEST([1.0, 2.0]) AS x",
        "SELECT COVAR_POP(x, x) FROM UNNEST([1.0, 2.0]) AS x",
        "SELECT STDDEV(DISTINCT x) FROM UNNEST([1.0]) AS x",
        "SELECT ANY_VALUE(DISTINCT x) FROM UNNEST([1.0]) AS x",
        "SELECT COUNT(DISTINCT x) FROM UNNEST([1.0]) AS x",
    ]);
    assert!(
        matches!(
            err("SELECT sq_scratch.corr(DISTINCT 1, 1)"),
            Error::Analysis { .. }
        ),
        "a qualified name must not reach the binary-stats family",
    );
}

#[test]
fn distinct_is_refused_where_the_registration_says_it_is_not_supported() {
    assert_upstream_replies(&[
        (
            "SELECT PERCENTILE_CONT(DISTINCT x, 0) OVER () FROM UNNEST([1, 2]) AS x",
            "ERROR: DISTINCT is not allowed for analytic function percentile_cont [at 1:8]",
        ),
        (
            "SELECT FIRST_VALUE(DISTINCT x) OVER (ORDER BY x) FROM UNNEST([1, 2]) AS x",
            "ERROR: DISTINCT is not allowed for analytic function first_value [at 1:8]",
        ),
        (
            "SELECT NTILE(DISTINCT 2) OVER (ORDER BY x) FROM UNNEST([1, 2]) AS x",
            "ERROR: DISTINCT is not allowed for analytic function ntile [at 1:8]",
        ),
        (
            "SELECT ROW_NUMBER(DISTINCT) OVER (ORDER BY x) FROM UNNEST([1, 2]) AS x",
            "ERROR: DISTINCT function call with no arguments not possible [at 1:8]",
        ),
    ]);
    for sql in [
        "SELECT PERCENTILE_CONT(x, 0) OVER () FROM UNNEST([1, 2]) AS x",
        "SELECT SUM(DISTINCT x) OVER () FROM UNNEST([1, 2]) AS x",
    ] {
        assert!(
            resolved(sql).contains("AnalyticScan"),
            "{sql} should have resolved"
        );
    }
    for sql in [
        "SELECT PERCENTILE_CONT(DISTINCT x, 0) FROM UNNEST([1, 2]) AS x",
        "SELECT PERCENTILE_DISC(DISTINCT x, 0) FROM UNNEST([1, 2]) AS x",
    ] {
        assert!(
            matches!(err(sql), Error::Unsupported { .. }),
            "{sql}: the aggregate spelling remains outside the catalog",
        );
    }
}

#[test]
fn count_and_any_value_take_a_composite_argument() {
    assert_aggregates(&[
        "SELECT ANY_VALUE(arr) FROM nested",
        "SELECT ANY_VALUE(st) FROM nested",
    ]);
    assert!(
        resolved("SELECT ANY_VALUE(st) FROM nested").contains("STRUCT<a INT64, b STRING>"),
        "ANY_VALUE should carry the struct type through"
    );
}

#[test]
fn order_by_falls_back_to_a_grouped_expression_and_having_does_not() {
    assert_upstream_replies(&[
        (
            "SELECT 1 FROM (SELECT 1 k) GROUP BY k+1 ORDER BY k+2",
            "ERROR: ORDER BY clause expression references column k which is neither grouped nor \
             aggregated [at 1:50]",
        ),
        (
            "SELECT 1 FROM (SELECT 1 k) GROUP BY k*RAND() ORDER BY k*RAND()",
            "ERROR: ORDER BY clause expression references column k which is neither grouped nor \
             aggregated [at 1:55]",
        ),
        (
            "SELECT 1 FROM (SELECT 1 k) GROUP BY k+1 HAVING k+1 > 0",
            "ERROR: HAVING clause expression references column k which is neither grouped nor \
             aggregated [at 1:48]",
        ),
    ]);
}

#[test]
fn a_grouped_field_path_makes_its_extensions_readable() {
    const T: &str = "FROM (SELECT STRUCT(STRUCT(STRUCT(1 AS d) AS c) AS b) AS a) T";
    assert_eq!(
        resolved(&format!("SELECT T.a.b.c, T.a.b.c.d {T} GROUP BY T.a.b.c")).trim_end(),
        "\
QueryStmt
  output_columns:
    c := $groupby.c#2 [STRUCT<d INT64>]
    d := $query.d#3 [INT64]
  ProjectScan [$groupby.c#2, $query.d#3]
    d#3 := GetStructField(ColumnRef($groupby.c#2) [STRUCT<d INT64>], 0) [INT64]
    AggregateScan [$groupby.c#2]
      group_by: c#2 := GetStructField(GetStructField(ColumnRef(T.a#1) \
[STRUCT<b STRUCT<c STRUCT<d INT64>>>], 0) [STRUCT<c STRUCT<d INT64>>], 0) [STRUCT<d INT64>]
      ProjectScan [T.a#1]
        a#1 := Literal(Struct([Struct([Struct([Int64(1)])])])) [STRUCT<b STRUCT<c STRUCT<d INT64>>>]
        SingleRowScan",
    );
    for (sql, want) in [
        (
            format!("SELECT T.a.b {T} GROUP BY T.a.b.c"),
            "ERROR: SELECT list expression references T.a.b which is neither grouped nor \
             aggregated [at 1:8]",
        ),
        (
            "SELECT a.b, z FROM (SELECT STRUCT(1 AS b) a, 2 z) GROUP BY z".to_string(),
            "ERROR: SELECT list expression references a.b which is neither grouped nor \
             aggregated [at 1:8]",
        ),
        (
            "SELECT a, z FROM (SELECT STRUCT(1 AS b) a, 2 z) GROUP BY z".to_string(),
            "ERROR: SELECT list expression references column a which is neither grouped nor \
             aggregated [at 1:8]",
        ),
    ] {
        assert_eq!(err(&sql).upstream_string(), want, "{sql}");
    }
}

#[test]
fn grouping_by_a_select_alias_keeps_the_items_field_path() {
    assert!(
        resolved("SELECT a.b AS c FROM (SELECT STRUCT(1 AS b) a) GROUP BY 1 ORDER BY a.b")
            .contains("order_by: ColumnRef($groupby.c#3) [INT64] ASC"),
    );

    assert!(
        resolved(
            "SELECT (SELECT o.s.a AS c FROM t GROUP BY c ORDER BY o.s.a LIMIT 1) \
             FROM (SELECT STRUCT(1 AS a) s) o"
        )
        .contains(
            "$orderbycol1#6 := GetStructField(ColumnRef(o.s#1, correlated) [STRUCT<a INT64>], 0)"
        ),
    );
}

#[test]
fn a_select_alias_is_visible_inside_a_having_aggregate() {
    for sql in [
        "SELECT SUM(k) AS s FROM (SELECT 1 k) HAVING SUM(s) > 5",
        "SELECT sum(Key) AS Key FROM KeyValue HAVING sum(Key) > 5",
    ] {
        assert_eq!(
            err(sql).upstream_string(),
            "ERROR: Aggregations of aggregations are not allowed [at 1:49]",
            "{sql}"
        );
    }
}

#[test]
fn the_aggregate_result_types_are_upstreams_registrations() {
    for (sql, want) in [
        ("SELECT SUM(Key) AS v FROM KeyValue", "INT64"),
        ("SELECT AVG(Key) AS v FROM KeyValue", "FLOAT64"),
        ("SELECT MIN(Key) AS v FROM KeyValue", "INT64"),
        ("SELECT MIN(Value) AS v FROM KeyValue", "STRING"),
        ("SELECT MAX(Value) AS v FROM KeyValue", "STRING"),
        ("SELECT COUNT(Value) AS v FROM KeyValue", "INT64"),
        ("SELECT COUNT(*) AS v FROM KeyValue", "INT64"),
        ("SELECT ANY_VALUE(Value) AS v FROM KeyValue", "STRING"),
        ("SELECT COUNTIF(Key > 0) AS v FROM KeyValue", "INT64"),
        ("SELECT LOGICAL_AND(Key > 0) AS v FROM KeyValue", "BOOL"),
        ("SELECT LOGICAL_OR(Key > 0) AS v FROM KeyValue", "BOOL"),
    ] {
        let dump = resolved(sql);
        let line = dump
            .lines()
            .find(|l| l.trim_start().starts_with("v := "))
            .unwrap_or_else(|| panic!("no output column line for `{sql}` in\n{dump}"));
        assert!(line.ends_with(&format!("[{want}]")), "{sql}: {line}");
    }
}

fn grouping_set_refusal(sql: &str) -> Option<String> {
    let error = bigquerysql::analyze(sql, &super::catalog()).err()?;
    assert_eq!(error.position(), None, "`{sql}`: {error:?}");
    Some(error.bigquery_string())
}

fn grouping_columns(n: usize) -> String {
    (0..n)
        .map(|i| format!("c{i}"))
        .collect::<Vec<_>>()
        .join(",")
}

fn counting_over(width: usize) -> String {
    let list = (0..width)
        .map(|i| format!("1 AS c{i}"))
        .collect::<Vec<_>>()
        .join(",");
    format!("SELECT COUNT(*) AS n FROM (SELECT {list})")
}

#[test]
fn a_rollup_or_cube_is_counted_expanded_after_the_distinct_column_limit() {
    let sets = |n| format!("At most 4096 grouping sets are allowed, but {n} were provided");
    let columns = |n| {
        format!("At most 50 distinct columns are allowed in grouping sets, but {n} were provided")
    };
    let c = grouping_columns;
    for (width, group_by, refused) in [
        (51, format!("CUBE({})", c(12)), None),
        (51, format!("CUBE({})", c(13)), Some(sets(8192))),
        (51, format!("CUBE({})", c(14)), Some(sets(16384))),
        (
            51,
            format!("CUBE({})", ["c0"; 13].join(",")),
            Some(sets(8192)),
        ),
        (51, "CUBE(c0,c0)".to_owned(), None),
        (51, format!("ROLLUP({})", c(50)), None),
        (
            51,
            format!("GROUPING SETS(CUBE({}), c12)", c(12)),
            Some(sets(4097)),
        ),
        (
            51,
            format!("GROUPING SETS(CUBE({0}), CUBE({0}))", c(12)),
            Some(sets(8192)),
        ),
        (51, format!("GROUPING SETS(ROLLUP({}), c12)", c(12)), None),
        (70, format!("CUBE({})", c(51)), Some(columns(51))),
        (70, format!("CUBE({})", c(64)), Some(columns(64))),
        (70, format!("ROLLUP({})", c(51)), Some(columns(51))),
        (70, format!("GROUPING SETS({})", c(50)), None),
        (70, format!("GROUPING SETS({})", c(51)), Some(columns(51))),
    ] {
        let sql = format!("{} GROUP BY {group_by}", counting_over(width));
        assert_eq!(
            grouping_set_refusal(&sql),
            refused,
            "dry runs 2026-08-21: CUBE of n counts 2^n sets even with repeats, ROLLUP of n \
             counts n+1, and the column limit is read first. `{sql}`"
        );
    }
}

#[test]
fn a_list_of_plain_grouping_sets_is_counted_as_written() {
    let sql = |n| {
        let sets = vec!["c0"; n].join(",");
        format!("{} GROUP BY GROUPING SETS({sets})", counting_over(1))
    };
    assert_eq!(grouping_set_refusal(&sql(4096)), None);
    assert_eq!(
        grouping_set_refusal(&sql(4097)).as_deref(),
        Some("At most 4096 grouping sets are allowed, but 4097 were provided"),
        "dry runs 2026-08-21: duplicates are not collapsed"
    );
}

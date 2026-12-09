use super::{
    ACCEPTED, assert_outcomes, assert_outcomes_with, assert_resolves, catalog, rejected, resolved,
    resolved_with,
};
use bigquerysql::ErrorKind;
use bigquerysql::analyze_with;
use bigquerysql::dialect::ErrorExt as _;
use bigquerysql::{AnalysisKind, AnalyzeOptions, QueryParameters, Type, resolved as r};

#[test]
fn order_by_keys_separate_ordinals_errors_and_ambiguity() {
    let by_ordinal = "\
QueryStmt
  output_columns:
    x := t.x#1 [INT64]
  OrderByScan [t.x#1]
    order_by: ColumnRef(t.x#1) [INT64] ASC
    TableScan(t) [t.x#1] column_index_list=[0]";
    assert_eq!(
        resolved("SELECT x FROM t ORDER BY 1").trim_end(),
        by_ordinal
    );
    assert_eq!(
        resolved("SELECT x FROM t ORDER BY (1)").trim_end(),
        by_ordinal
    );
    assert_outcomes(&[
        (
            "SELECT Key AS k, Key AS k FROM KeyValue ORDER BY k",
            "Column name k is ambiguous at [1:50]",
        ),
        (
            "SELECT x FROM t ORDER BY nonesuch",
            "Unrecognized name: nonesuch at [1:26]",
        ),
        (
            "SELECT x FROM t ORDER BY 1.0",
            "Cannot ORDER BY literal values at [1:26]",
        ),
        (
            "SELECT x, x FROM t ORDER BY x",
            "Column name x is ambiguous at [1:29]",
        ),
        (
            "SELECT * FROM t ORDER BY 3",
            "ORDER BY is out of SELECT column number range: 3 at [1:26]",
        ),
    ]);
    assert_outcomes(&[
        (
            "SELECT x FROM t ORDER BY 0",
            "ORDER BY column number item is out of range. Column numbers must be greater than or \
             equal to one. Found : 0 at [1:26]",
        ),
        (
            "SELECT x FROM t ORDER BY -1",
            "ORDER BY column number item is out of range. Column numbers must be greater than or \
             equal to one. Found : -1 at [1:26]",
        ),
    ]);
    assert!(
        resolved("SELECT x FROM t ORDER BY CAST(NULL AS INT64)")
            .contains("$orderbycol1#3 := Literal(Null, has_explicit_type) [INT64]")
    );
}

#[test]
fn a_name_carried_by_two_from_columns_is_ambiguous() {
    assert_outcomes(&[("SELECT c FROM dup", "Column name c is ambiguous at [1:8]")]);
    assert!(
        resolved("SELECT * FROM dup")
            .contains("TableScan(dup) [dup.c#1, dup.c#2] column_index_list=[0, 1]")
    );
}

#[test]
fn a_limit_count_must_be_a_non_negative_integer_constant() {
    assert_outcomes(&[
        (
            "SELECT 1 LIMIT 1.5",
            "LIMIT expects an integer literal or parameter at [1:16]",
        ),
        (
            "SELECT 1 LIMIT 1 OFFSET 1.5",
            "OFFSET expects an integer literal or parameter at [1:25]",
        ),
        ("SELECT x FROM t LIMIT x", "Unrecognized name: x at [1:23]"),
        (
            "SELECT 1 LIMIT CAST(-1 AS INT64)",
            "LIMIT expects a non-negative integer literal or parameter at [1:16]",
        ),
        (
            "SELECT 1 LIMIT CAST(LENGTH('a') AS INT64)",
            "LIMIT expects an integer literal or parameter at [1:16]",
        ),
        (
            "SELECT 1 LIMIT CAST(1 AS STRING)",
            "LIMIT expects an integer literal or parameter at [1:16]",
        ),
        (
            "SELECT 1 LIMIT CAST(1 AS FLOAT64)",
            "LIMIT expects an integer literal or parameter at [1:16]",
        ),
    ]);
    assert_outcomes(&[
        (
            "SELECT 1 LIMIT CAST(NULL AS STRING)",
            "LIMIT expects an integer literal or parameter at [1:16]",
        ),
        ("SELECT 1 LIMIT NULL", "LIMIT must not be null at [1:16]"),
        (
            "SELECT 1 LIMIT CAST(NULL AS INT64)",
            "LIMIT must not be null at [1:16]",
        ),
        (
            "SELECT 1 LIMIT 1 OFFSET NULL",
            "OFFSET must not be null at [1:25]",
        ),
        (
            "SELECT 1 LIMIT 1 OFFSET CAST(NULL AS INT64)",
            "OFFSET must not be null at [1:25]",
        ),
    ]);
    assert_outcomes(&[
        (
            "SELECT 1 LIMIT CAST(CAST(1e15 AS STRING) AS INT64)",
            "LIMIT expects an integer literal or parameter at [1:16]",
        ),
        (
            "SELECT 1 LIMIT CAST('abc' AS INT64)",
            "LIMIT expects an integer literal or parameter at [1:16]",
        ),
        (
            "SELECT 1 LIMIT CAST(CAST(DATE '2020-01-01' AS STRING) AS INT64)",
            "LIMIT expects an integer literal or parameter at [1:16]",
        ),
    ]);
    // ASSERT_ROWS_MODIFIED shares LIMIT's operand check but not FEATURE_LIMIT_OFFSET_EXPRESSIONS
    let error = rejected("INSERT INTO t (x) VALUES (1) ASSERT_ROWS_MODIFIED CAST(1 AS STRING)");
    assert_eq!(
        error.upstream_string(),
        "ERROR: ASSERT_ROWS_MODIFIED expects an integer literal or parameter [at 1:51]",
    );
    assert_eq!(
        error.kind(),
        ErrorKind::Analysis(AnalysisKind::InvalidClauseArgument)
    );

    for sql in [
        "SELECT 1 LIMIT CAST(1 AS INT64)",
        "SELECT 1 LIMIT 1 OFFSET CAST(2 AS INT64)",
        "SELECT 1 LIMIT CAST(CAST(1 AS INT64) AS INT64)",
        "SELECT 1 LIMIT CAST(NUMERIC '2' AS INT64)",
        "SELECT 1 LIMIT CAST(CAST(2.0 AS STRING) AS INT64)",
        "SELECT 1 LIMIT CAST(CAST(2.0 AS NUMERIC) AS INT64)",
    ] {
        assert!(resolved(sql).contains("has_explicit_type"), "for `{sql}`");
    }
    assert!(
        resolved("SELECT 1 LIMIT CAST(CAST(CAST(2.0 AS FLOAT64) AS NUMERIC) AS INT64)")
            .contains("Literal(Int64(2), has_explicit_type)")
    );
}

#[test]
fn a_limit_or_offset_operand_may_be_a_query_parameter() {
    let options = AnalyzeOptions::default().with_query_parameters(QueryParameters::named([
        ("n", Type::Int64),
        ("s", Type::String),
    ]));
    assert_outcomes_with(
        &catalog(),
        &options,
        &[
            ("SELECT 1 LIMIT @n", ACCEPTED),
            ("SELECT 1 LIMIT 1 OFFSET @n", ACCEPTED),
            ("SELECT 1 LIMIT @n OFFSET @n", ACCEPTED),
            (
                "SELECT 1 LIMIT @s",
                "LIMIT expects an integer literal or parameter at [1:16]",
            ),
        ],
    );
}

#[test]
fn a_composed_query_limit_keeps_parameters_and_columns() {
    let options = AnalyzeOptions::default().with_query_parameters(QueryParameters::named([
        ("n", Type::Int64),
        ("skip", Type::Int64),
    ]));
    for sql in [
        "(SELECT x FROM t) ORDER BY -x LIMIT @n OFFSET @skip",
        "(SELECT x FROM t) AS q ORDER BY q.x LIMIT @n OFFSET @skip",
        "SELECT x FROM t UNION ALL SELECT x FROM t ORDER BY -x LIMIT @n OFFSET @skip",
    ] {
        let analysis = analyze_with(sql, &catalog(), &options).expect(sql);
        super::assert_well_formed(sql, analysis.statement());
        let r::Statement::Query(query) = analysis.statement() else {
            panic!("a composed query remains a query statement");
        };
        let r::Scan::LimitOffset(limit) = &query.query else {
            panic!("the outer limit wraps the ordered query");
        };
        assert!(limit.is_ordered, "{sql}");
        assert_eq!(query.output_columns.len(), 1, "{sql}");
        assert_eq!(limit.column_list, [query.output_columns[0].column.clone()]);
        assert!(matches!(
            &limit.limit,
            r::Expr::Parameter { binding: r::ParameterBinding::Name(name), ty, .. }
                if name == "n" && *ty == Type::Int64
        ));
        assert!(matches!(
            &limit.offset,
            Some(r::Expr::Parameter { binding: r::ParameterBinding::Name(name), ty, .. })
                if name == "skip" && *ty == Type::Int64
        ));
    }
}

#[test]
fn a_placement_refusal_names_its_clause() {
    assert_outcomes(&[
        (
            "SELECT 1 LIMIT SUM(1)",
            "Aggregate function SUM not allowed in LIMIT OFFSET at [1:16]",
        ),
        (
            "SELECT 1 LIMIT 1 OFFSET ROW_NUMBER() OVER ()",
            "Analytic function not allowed in LIMIT OFFSET at [1:25]",
        ),
        (
            "SELECT 1 FROM (SELECT 1 AS x, 2 AS y) a JOIN (SELECT 1 AS x) b ON SUM(a.x) = b.x",
            "Aggregate function SUM not allowed in JOIN ON clause at [1:67]",
        ),
        (
            "SELECT 1 FROM (SELECT 1 AS x, 2 AS y) a JOIN (SELECT 1 AS x) b \
             ON ROW_NUMBER() OVER () = 1",
            "Analytic function not allowed in JOIN ON clause at [1:67]",
        ),
        (
            "SELECT 1 FROM UNNEST([1]) AS x JOIN UNNEST([1]) AS y ON SUM(x) = y",
            "Aggregate function SUM not allowed in ON clause at [1:57]",
        ),
        (
            "SELECT 1 FROM UNNEST([SUM(1)])",
            "Aggregate function SUM not allowed in UNNEST at [1:23]",
        ),
        (
            "SELECT 1 FROM UNNEST([ROW_NUMBER() OVER ()])",
            "Analytic function not allowed in UNNEST at [1:23]",
        ),
    ]);
}

#[test]
fn a_limit_operand_refusal_names_limit_or_offset() {
    assert_outcomes(&[
        (
            "SELECT 1 LIMIT 'a'",
            "LIMIT expects an integer literal or parameter at [1:16]",
        ),
        (
            "SELECT 1 LIMIT 1 OFFSET 'a'",
            "OFFSET expects an integer literal or parameter at [1:25]",
        ),
        (
            "SELECT 1 LIMIT -1",
            "LIMIT expects a non-negative integer literal or parameter at [1:16]",
        ),
    ]);
}

#[test]
fn a_cast_parameter_sizes_limit_and_tablesample_alike() {
    let declared = |ty: Type| {
        AnalyzeOptions::default().with_query_parameters(QueryParameters::named([("p", ty)]))
    };
    assert_outcomes_with(
        &catalog(),
        &declared(Type::Int64),
        &[
            ("SELECT 1 AS x LIMIT CAST(@p AS INT64)", ACCEPTED),
            (
                "SELECT * FROM (SELECT 1 AS x) TABLESAMPLE RESERVOIR (CAST(@p AS INT64) ROWS)",
                "Unsupported sampling method RESERVOIR for TABLESAMPLE.",
            ),
            (
                "SELECT * FROM (SELECT 1 AS x) TABLESAMPLE SYSTEM (1 PERCENT) \
                 REPEATABLE(CAST(@p AS INT64))",
                "REPEATABLE clause is unsupported.",
            ),
        ],
    );
    assert_outcomes_with(
        &catalog(),
        &declared(Type::String),
        &[
            (
                "SELECT 1 AS x LIMIT CAST(@p AS INT64)",
                "LIMIT expects an integer literal or parameter at [1:21]",
            ),
            (
                "SELECT * FROM (SELECT 1 AS x) TABLESAMPLE RESERVOIR (CAST(@p AS INT64) ROWS)",
                "ROWS expects an integer literal or parameter at [1:54]",
            ),
            (
                "SELECT * FROM (SELECT 1 AS x) TABLESAMPLE SYSTEM (1 PERCENT) \
                 REPEATABLE(CAST(@p AS INT64))",
                "REPEATABLE expects an integer literal or parameter at [1:73]",
            ),
        ],
    );
}

#[test]
fn ordering_by_a_composite_value_follows_its_orderability() {
    assert_outcomes(&[
        (
            "SELECT st FROM nested ORDER BY st",
            "ORDER BY does not support expressions of type STRUCT<a INT64, b STRING> at [1:32]",
        ),
        (
            "SELECT arr FROM nested ORDER BY arr",
            "ORDER BY does not support expressions of type ARRAY<INT64> at [1:33]",
        ),
        (
            "SELECT st FROM nested ORDER BY 1",
            "ORDER BY does not support expressions of type STRUCT<a INT64, b STRING> at [1:32]",
        ),
        (
            "SELECT x FROM t ORDER BY [1, 2]",
            "Cannot ORDER BY literal values at [1:26]",
        ),
        (
            "SELECT x FROM t ORDER BY (1, 2)",
            "Cannot ORDER BY literal values at [1:26]",
        ),
    ]);
}

#[test]
fn an_aggregate_order_by_refuses_a_literal() {
    // the classification a query-level ORDER BY uses: an untyped literal that is not a positive
    // INT64 is refused at the ordering expression
    assert_outcomes(&[
        (
            "SELECT ARRAY_AGG(x ORDER BY 'abc') FROM UNNEST([1,2]) AS x",
            "Cannot ORDER BY literal values at [1:29]",
        ),
        (
            "SELECT ARRAY_AGG(x ORDER BY '2020-01-01') FROM UNNEST([1,2]) AS x",
            "Cannot ORDER BY literal values at [1:29]",
        ),
        (
            "SELECT ARRAY_AGG(x ORDER BY NULL) FROM UNNEST([1,2]) AS x",
            "Cannot ORDER BY literal values at [1:29]",
        ),
        (
            "SELECT ARRAY_AGG(x ORDER BY TRUE) FROM UNNEST([1,2]) AS x",
            "Cannot ORDER BY literal values at [1:29]",
        ),
        (
            "SELECT ARRAY_AGG(x ORDER BY 1.5) FROM UNNEST([1,2]) AS x",
            "Cannot ORDER BY literal values at [1:29]",
        ),
        (
            "SELECT ARRAY_AGG(x ORDER BY 3.0) FROM UNNEST([1,2]) AS x",
            "Cannot ORDER BY literal values at [1:29]",
        ),
        (
            "SELECT ARRAY_AGG(x ORDER BY b'abc') FROM UNNEST([1,2]) AS x",
            "Cannot ORDER BY literal values at [1:29]",
        ),
        (
            "SELECT ARRAY_AGG(x ORDER BY r'abc') FROM UNNEST([1,2]) AS x",
            "Cannot ORDER BY literal values at [1:29]",
        ),
        (
            "SELECT ARRAY_AGG(x ORDER BY [1,2]) FROM UNNEST([1,2]) AS x",
            "Cannot ORDER BY literal values at [1:29]",
        ),
        (
            "SELECT ARRAY_AGG(x ORDER BY STRUCT(1)) FROM UNNEST([1,2]) AS x",
            "Cannot ORDER BY literal values at [1:29]",
        ),
        (
            "SELECT ARRAY_AGG(x ORDER BY ('abc')) FROM UNNEST([1,2]) AS x",
            "Cannot ORDER BY literal values at [1:29]",
        ),
        (
            "SELECT ARRAY_AGG(x ORDER BY 'abc' DESC) FROM UNNEST([1,2]) AS x",
            "Cannot ORDER BY literal values at [1:29]",
        ),
        (
            "SELECT ARRAY_AGG(x ORDER BY 'abc' NULLS FIRST) FROM UNNEST([1,2]) AS x",
            "Cannot ORDER BY literal values at [1:29]",
        ),
        (
            "SELECT ARRAY_AGG(x ORDER BY 'abc' DESC NULLS LAST) FROM UNNEST([1,2]) AS x",
            "Cannot ORDER BY literal values at [1:29]",
        ),
        (
            "SELECT ARRAY_AGG(x ORDER BY 'abc' LIMIT 1) FROM UNNEST([1,2]) AS x",
            "Cannot ORDER BY literal values at [1:29]",
        ),
        (
            "SELECT ARRAY_AGG(x IGNORE NULLS ORDER BY 'abc') FROM UNNEST([1,2]) AS x",
            "Cannot ORDER BY literal values at [1:42]",
        ),
        (
            "SELECT ARRAY_AGG(DISTINCT x ORDER BY 'abc') FROM UNNEST([1,2]) AS x",
            "Cannot ORDER BY literal values at [1:38]",
        ),
        (
            "SELECT STRING_AGG(s ORDER BY 'abc') FROM UNNEST(['a','b']) AS s",
            "Cannot ORDER BY literal values at [1:30]",
        ),
        (
            "SELECT STRING_AGG(s, ',' ORDER BY 'abc') FROM UNNEST(['a','b']) AS s",
            "Cannot ORDER BY literal values at [1:35]",
        ),
        (
            "SELECT STRING_AGG(DISTINCT s ORDER BY 'abc') FROM UNNEST(['a','b']) AS s",
            "Cannot ORDER BY literal values at [1:39]",
        ),
        (
            "SELECT ARRAY_CONCAT_AGG(a ORDER BY 'abc') FROM UNNEST([STRUCT([1] AS a)])",
            "Cannot ORDER BY literal values at [1:36]",
        ),
        (
            "SELECT ARRAY_CONCAT_AGG(a ORDER BY NULL) FROM UNNEST([STRUCT([1] AS a)])",
            "Cannot ORDER BY literal values at [1:36]",
        ),
        (
            "SELECT ARRAY_AGG(x ORDER BY x, 'abc') FROM UNNEST([1,2]) AS x",
            "Cannot ORDER BY literal values at [1:32]",
        ),
        (
            "SELECT ARRAY_AGG(x ORDER BY 'abc', x) FROM UNNEST([1,2]) AS x",
            "Cannot ORDER BY literal values at [1:29]",
        ),
        (
            "SELECT ARRAY_AGG(x ORDER BY 'abc', 1) FROM UNNEST([1,2]) AS x",
            "Cannot ORDER BY literal values at [1:29]",
        ),
        (
            "SELECT ARRAY_AGG(x ORDER BY 1, 'abc') FROM UNNEST([1,2]) AS x",
            "Cannot ORDER BY literal values at [1:32]",
        ),
        (
            "SELECT ARRAY_AGG(x ORDER BY 'abc' DESC, 0) FROM UNNEST([1,2]) AS x",
            "Cannot ORDER BY literal values at [1:29]",
        ),
        (
            "SELECT (SELECT ARRAY_AGG(y ORDER BY 'abc') FROM UNNEST([1,2]) AS y) FROM UNNEST([1]) AS x",
            "Cannot ORDER BY literal values at [1:37]",
        ),
        (
            "SELECT ARRAY_AGG(x ORDER BY 'abc') FROM UNNEST([1,2]) AS x GROUP BY ()",
            "Cannot ORDER BY literal values at [1:29]",
        ),
        (
            "SELECT ARRAY_AGG(x ORDER BY 'abc') FROM UNNEST([1,2]) AS x HAVING TRUE",
            "Cannot ORDER BY literal values at [1:29]",
        ),
        (
            "SELECT ARRAY_AGG(x ORDER BY 'abc') FROM UNNEST([1,2]) AS x UNION ALL SELECT ARRAY_AGG(y) FROM UNNEST([3]) AS y",
            "Cannot ORDER BY literal values at [1:29]",
        ),
        (
            "CREATE OR REPLACE VIEW sq_scratch.v AS SELECT ARRAY_AGG(x ORDER BY 'abc') AS a FROM UNNEST([1,2]) AS x",
            "Cannot ORDER BY literal values at [1:68]",
        ),
    ]);
}

#[test]
fn an_aggregate_order_by_range_checks_an_ordinal_first() {
    // the range check names the ordering expression; the later index refusal names the call's
    // ORDER BY
    assert_outcomes(&[
        (
            "SELECT ARRAY_AGG(x ORDER BY 1) FROM UNNEST([1,2]) AS x",
            "Aggregate functions do not allow ORDER BY by index in arguments at [1:20]",
        ),
        (
            "SELECT ARRAY_AGG(x ORDER BY 2) FROM UNNEST([1,2]) AS x",
            "Aggregate functions do not allow ORDER BY by index in arguments at [1:20]",
        ),
        (
            "SELECT ARRAY_AGG(x ORDER BY 1 DESC) FROM UNNEST([1,2]) AS x",
            "Aggregate functions do not allow ORDER BY by index in arguments at [1:20]",
        ),
        (
            "SELECT ARRAY_AGG(x ORDER BY (1)) FROM UNNEST([1,2]) AS x",
            "Aggregate functions do not allow ORDER BY by index in arguments at [1:20]",
        ),
        (
            "SELECT ARRAY_AGG(x ORDER BY 9223372036854775807) FROM UNNEST([1,2]) AS x",
            "Aggregate functions do not allow ORDER BY by index in arguments at [1:20]",
        ),
        (
            "SELECT ARRAY_AGG(DISTINCT x ORDER BY 1) FROM UNNEST([1,2]) AS x",
            "Aggregate functions do not allow ORDER BY by index in arguments at [1:29]",
        ),
        (
            "SELECT STRING_AGG(s ORDER BY 1) FROM UNNEST(['a','b']) AS s",
            "Aggregate functions do not allow ORDER BY by index in arguments at [1:21]",
        ),
        (
            "SELECT ARRAY_CONCAT_AGG(a ORDER BY 1) FROM UNNEST([STRUCT([1] AS a)])",
            "Aggregate functions do not allow ORDER BY by index in arguments at [1:27]",
        ),
        (
            "SELECT ARRAY_AGG(x ORDER BY JSON '1', 1) FROM UNNEST([1,2]) AS x",
            "Aggregate functions do not allow ORDER BY by index in arguments at [1:20]",
        ),
        (
            "SELECT ARRAY_AGG(x ORDER BY 1, JSON '1') FROM UNNEST([1,2]) AS x",
            "Aggregate functions do not allow ORDER BY by index in arguments at [1:20]",
        ),
        (
            "SELECT ARRAY_AGG(x ORDER BY 0) FROM UNNEST([1,2]) AS x",
            "ORDER BY column number item is out of range. Column numbers must be greater than or equal to one. Found : 0 at [1:29]",
        ),
        (
            "SELECT ARRAY_AGG(x ORDER BY -1) FROM UNNEST([1,2]) AS x",
            "ORDER BY column number item is out of range. Column numbers must be greater than or equal to one. Found : -1 at [1:29]",
        ),
        (
            "SELECT ARRAY_AGG(x ORDER BY ((0))) FROM UNNEST([1,2]) AS x",
            "ORDER BY column number item is out of range. Column numbers must be greater than or equal to one. Found : 0 at [1:29]",
        ),
        (
            "SELECT ARRAY_AGG(DISTINCT x ORDER BY 0) FROM UNNEST([1,2]) AS x",
            "ORDER BY column number item is out of range. Column numbers must be greater than or equal to one. Found : 0 at [1:38]",
        ),
        (
            "SELECT ARRAY_AGG(x ORDER BY 0, 'abc') FROM UNNEST([1,2]) AS x",
            "ORDER BY column number item is out of range. Column numbers must be greater than or equal to one. Found : 0 at [1:29]",
        ),
    ]);
}

#[test]
fn an_aggregate_order_by_is_checked_pass_by_pass() {
    // whole-clause rules, then literals and ranges, then an index, then DISTINCT, then COLLATE and
    // orderability per item
    assert_outcomes(&[
        (
            "SELECT SUM(x ORDER BY 'abc') FROM UNNEST([1,2]) AS x",
            "Aggregate function SUM does not support ORDER BY in arguments at [1:14]",
        ),
        (
            "SELECT COUNTIF(x > 0 ORDER BY 'abc') FROM UNNEST([1,2]) AS x",
            "Aggregate function COUNTIF does not support ORDER BY in arguments at [1:22]",
        ),
        (
            "SELECT ARRAY_AGG(x ORDER BY 'abc') OVER () FROM UNNEST([1,2]) AS x",
            "ORDER BY in arguments is not supported on analytic functions at [1:20]",
        ),
        (
            "SELECT ARRAY_AGG(x ORDER BY 'abc') OVER (ORDER BY x) FROM UNNEST([1,2]) AS x",
            "ORDER BY in arguments is not supported on analytic functions at [1:20]",
        ),
        (
            "SELECT ARRAY_AGG(x ORDER BY 'abc' COLLATE 'und:ci') FROM UNNEST([1,2]) AS x",
            "Cannot ORDER BY literal values at [1:29]",
        ),
        (
            "SELECT ARRAY_AGG(x ORDER BY x COLLATE 'und:ci', 'abc') FROM UNNEST([1,2]) AS x",
            "Cannot ORDER BY literal values at [1:49]",
        ),
        (
            "SELECT ARRAY_AGG(x ORDER BY 'abc', x COLLATE 'und:ci') FROM UNNEST([1,2]) AS x",
            "Cannot ORDER BY literal values at [1:29]",
        ),
        (
            "SELECT ARRAY_AGG(x ORDER BY x COLLATE 'und:ci') FROM UNNEST([1,2]) AS x",
            "COLLATE is not supported at [1:31]",
        ),
        (
            "SELECT ARRAY_AGG(x ORDER BY JSON '1' COLLATE 'und:ci') FROM UNNEST([1,2]) AS x",
            "COLLATE is not supported at [1:38]",
        ),
        (
            "SELECT ARRAY_AGG(DISTINCT x ORDER BY x COLLATE 'und:ci') FROM UNNEST([1,2]) AS x",
            "COLLATE is not supported at [1:40]",
        ),
        (
            "SELECT ARRAY_AGG(x ORDER BY JSON '1') FROM UNNEST([1,2]) AS x",
            "ORDER BY does not support expressions of type JSON at [1:29]",
        ),
        (
            "SELECT ARRAY_AGG(x ORDER BY x, JSON '1') FROM UNNEST([1,2]) AS x",
            "ORDER BY does not support expressions of type JSON at [1:32]",
        ),
        (
            "SELECT ARRAY_AGG(DISTINCT x ORDER BY y, 1) FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
            "Aggregate functions do not allow ORDER BY by index in arguments at [1:29]",
        ),
        (
            "SELECT ARRAY_AGG(DISTINCT x ORDER BY 1, y) FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
            "Aggregate functions do not allow ORDER BY by index in arguments at [1:29]",
        ),
        (
            "SELECT ARRAY_AGG(DISTINCT x ORDER BY y, 'abc') FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
            "Cannot ORDER BY literal values at [1:41]",
        ),
        (
            "SELECT ARRAY_AGG(DISTINCT x ORDER BY y) FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
            "An aggregate function that has both DISTINCT and ORDER BY arguments can only ORDER BY expressions that are arguments to the function at [1:38]",
        ),
        (
            "SELECT STRING_AGG(DISTINCT s ORDER BY s COLLATE 'und:ci', t) FROM UNNEST([STRUCT('a' AS s, 'b' AS t)])",
            "An aggregate function that has both DISTINCT and ORDER BY arguments can only ORDER BY expressions that are arguments to the function at [1:59]",
        ),
        (
            "SELECT STRING_AGG(DISTINCT s ORDER BY t, s COLLATE 'und:ci') FROM UNNEST([STRUCT('a' AS s, 'b' AS t)])",
            "An aggregate function that has both DISTINCT and ORDER BY arguments can only ORDER BY expressions that are arguments to the function at [1:39]",
        ),
        (
            "SELECT ARRAY_AGG(DISTINCT x ORDER BY y, JSON '1') FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
            "An aggregate function that has both DISTINCT and ORDER BY arguments can only ORDER BY expressions that are arguments to the function at [1:38]",
        ),
        (
            "SELECT ARRAY_AGG(x ORDER BY x, x COLLATE 'und:ci', JSON '1') FROM UNNEST([1,2]) AS x",
            "COLLATE is not supported at [1:34]",
        ),
        (
            "SELECT ARRAY_AGG(x ORDER BY x, JSON '1', x COLLATE 'und:ci') FROM UNNEST([1,2]) AS x",
            "ORDER BY does not support expressions of type JSON at [1:32]",
        ),
    ]);
}

#[test]
fn a_query_order_by_refuses_a_literal_in_every_shape() {
    assert_outcomes(&[
        (
            "SELECT x FROM UNNEST([1,2]) AS x ORDER BY NULL",
            "Cannot ORDER BY literal values at [1:43]",
        ),
        (
            "SELECT x FROM UNNEST([1,2]) AS x ORDER BY TRUE",
            "Cannot ORDER BY literal values at [1:43]",
        ),
        (
            "SELECT x FROM UNNEST([1,2]) AS x ORDER BY STRUCT(1)",
            "Cannot ORDER BY literal values at [1:43]",
        ),
        (
            "SELECT x FROM UNNEST([1,2]) AS x ORDER BY 'abc' COLLATE 'und:ci'",
            "Cannot ORDER BY literal values at [1:43]",
        ),
        (
            "SELECT x FROM UNNEST([1,2]) AS x ORDER BY 0",
            "ORDER BY column number item is out of range. Column numbers must be greater than or equal to one. Found : 0 at [1:43]",
        ),
        (
            "SELECT COUNT(*) FROM UNNEST([1,2]) AS x ORDER BY 'abc'",
            "Cannot ORDER BY literal values at [1:50]",
        ),
        (
            "SELECT x FROM UNNEST([1,2]) AS x GROUP BY x ORDER BY 'abc'",
            "Cannot ORDER BY literal values at [1:54]",
        ),
        (
            "SELECT DISTINCT x FROM UNNEST([1,2]) AS x ORDER BY 'abc'",
            "Cannot ORDER BY literal values at [1:52]",
        ),
        (
            "SELECT 1 AS x UNION ALL SELECT 2 ORDER BY 'abc'",
            "Cannot ORDER BY literal values at [1:43]",
        ),
        (
            "SELECT * FROM (SELECT x FROM UNNEST([1,2]) AS x ORDER BY 'abc')",
            "Cannot ORDER BY literal values at [1:58]",
        ),
        (
            "WITH t AS (SELECT x FROM UNNEST([1,2]) AS x ORDER BY 'abc') SELECT * FROM t",
            "Cannot ORDER BY literal values at [1:54]",
        ),
    ]);
}

#[test]
fn a_typed_literal_ordinal_or_window_ordering_is_legal() {
    // a window ORDER BY or PARTITION BY has no literal rule at all
    assert_resolves(&[
        "SELECT ARRAY_AGG(x ORDER BY x) FROM UNNEST([1,2]) AS x",
        "SELECT ARRAY_AGG(x ORDER BY DATE '2020-01-01') FROM UNNEST([1,2]) AS x",
        "SELECT ARRAY_AGG(x ORDER BY DATETIME '2020-01-01') FROM UNNEST([1,2]) AS x",
        "SELECT ARRAY_AGG(x ORDER BY NUMERIC '1') FROM UNNEST([1,2]) AS x",
        "SELECT ARRAY_AGG(x ORDER BY INTERVAL 1 DAY) FROM UNNEST([1,2]) AS x",
        "SELECT ARRAY_AGG(x ORDER BY CAST(1 AS INT64)) FROM UNNEST([1,2]) AS x",
        "SELECT ARRAY_AGG(x ORDER BY CAST('abc' AS STRING)) FROM UNNEST([1,2]) AS x",
        "SELECT ARRAY_AGG(x ORDER BY CAST(NULL AS INT64)) FROM UNNEST([1,2]) AS x",
        "SELECT ARRAY_AGG(x ORDER BY 1+1) FROM UNNEST([1,2]) AS x",
        "SELECT ARRAY_AGG(x ORDER BY x + 0) FROM UNNEST([1,2]) AS x",
        "SELECT ARRAY_AGG(x ORDER BY 'a' || 'b') FROM UNNEST([1,2]) AS x",
        "SELECT ARRAY_AGG(x ORDER BY NOT TRUE) FROM UNNEST([1,2]) AS x",
        "SELECT ARRAY_AGG(x ORDER BY IF(TRUE, 1, 2)) FROM UNNEST([1,2]) AS x",
        "SELECT ARRAY_AGG(x ORDER BY CURRENT_DATE()) FROM UNNEST([1,2]) AS x",
        "SELECT ARRAY_AGG(x ORDER BY (SELECT 1)) FROM UNNEST([1,2]) AS x",
        "SELECT SUM(x) OVER (ORDER BY 'abc') FROM UNNEST([1,2]) AS x",
        "SELECT SUM(x) OVER (ORDER BY NULL) FROM UNNEST([1,2]) AS x",
        "SELECT SUM(x) OVER (ORDER BY 1) FROM UNNEST([1,2]) AS x",
        "SELECT SUM(x) OVER (ORDER BY 'abc' DESC) FROM UNNEST([1,2]) AS x",
        "SELECT SUM(x) OVER (PARTITION BY 'abc') FROM UNNEST([1,2]) AS x",
        "SELECT SUM(x) OVER (PARTITION BY 1) FROM UNNEST([1,2]) AS x",
        "SELECT SUM(x) OVER (PARTITION BY 'a' ORDER BY 'abc') FROM UNNEST([1,2]) AS x",
        "SELECT SUM(x) OVER w FROM UNNEST([1,2]) AS x WINDOW w AS (ORDER BY 'abc')",
        "SELECT x FROM UNNEST([1,2]) AS x QUALIFY ROW_NUMBER() OVER (ORDER BY 'abc') = 1",
        "SELECT x FROM UNNEST([1,2]) AS x ORDER BY 1",
        "SELECT DISTINCT x FROM UNNEST([1,2]) AS x ORDER BY 1",
        "SELECT 1 AS x UNION ALL SELECT 2 ORDER BY 1",
    ]);
    let string_p = AnalyzeOptions::default()
        .with_query_parameters(QueryParameters::named([("p", Type::String)]));
    for sql in [
        "SELECT ARRAY_AGG(x ORDER BY @p) FROM UNNEST([1,2]) AS x",
        "SELECT x FROM UNNEST([1,2]) AS x ORDER BY @p",
    ] {
        assert!(
            resolved_with(sql, &string_p).contains("Parameter(@p)"),
            "for `{sql}`"
        );
    }
}

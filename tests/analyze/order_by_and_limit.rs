use super::{
    assert_analysis_error, assert_analysis_messages, assert_service_replies, catalog, err, resolved,
};
use bigquerysql::analyze_with;
use bigquerysql::{AnalysisKind, AnalyzeOptions, Error, QueryParameters, Type, resolved as r};

#[test]
fn order_by_key_boundaries_separate_ordinals_errors_and_ambiguity() {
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
    assert_analysis_error(&["SELECT Key AS k, Key AS k FROM KeyValue ORDER BY k"]);
    assert_analysis_error(&["SELECT x FROM t ORDER BY nonesuch"]);
    assert_analysis_error(&[
        "SELECT x FROM t ORDER BY 1.0",
        "SELECT x FROM t ORDER BY 'foo'",
        "SELECT x FROM t ORDER BY NULL",
    ]);
    for sql in ["SELECT x FROM t ORDER BY 0", "SELECT x FROM t ORDER BY -1"] {
        let e = err(sql);
        assert!(
            matches!(&e, Error::Analysis { message, .. }
                if message.starts_with("ORDER BY column number item is out of range.")),
            "{sql}: {e:?}"
        );
    }
    assert!(
        resolved("SELECT x FROM t ORDER BY CAST(NULL AS INT64)")
            .contains("$orderbycol1#3 := Literal(Null, has_explicit_type) [INT64]")
    );
    assert_analysis_error(&["SELECT x, x FROM t ORDER BY x"]);
}

#[test]
fn an_ordinal_past_the_select_list_is_rejected_rather_than_called_unported() {
    assert_analysis_error(&["SELECT * FROM t ORDER BY 3"]);
}

#[test]
fn a_name_carried_by_two_from_columns_is_ambiguous() {
    let e = err("SELECT c FROM dup");
    assert!(
        matches!(&e, Error::Analysis { message, .. } if message == "Column name c is ambiguous"),
        "{e:?}"
    );
    assert!(
        resolved("SELECT * FROM dup")
            .contains("TableScan(dup) [dup.c#1, dup.c#2] column_index_list=[0, 1]")
    );
}

#[test]
fn a_limit_count_must_be_a_non_negative_integer_constant() {
    assert_analysis_error(&["SELECT 1 LIMIT 1.5"]);
    assert_analysis_error(&["SELECT 1 LIMIT 1 OFFSET 1.5"]);
    assert_analysis_error(&["SELECT x FROM t LIMIT x"]);

    assert_analysis_messages(&[
        (
            "SELECT 1 LIMIT CAST(NULL AS STRING)",
            "LIMIT expects an integer literal or parameter",
        ),
        ("SELECT 1 LIMIT NULL", "LIMIT must not be null"),
        (
            "SELECT 1 LIMIT CAST(NULL AS INT64)",
            "LIMIT must not be null",
        ),
        ("SELECT 1 LIMIT 1 OFFSET NULL", "OFFSET must not be null"),
        (
            "SELECT 1 LIMIT 1 OFFSET CAST(NULL AS INT64)",
            "OFFSET must not be null",
        ),
    ]);

    for sql in [
        "SELECT 1 LIMIT CAST(1 AS INT64)",
        "SELECT 1 LIMIT 1 OFFSET CAST(2 AS INT64)",
        "SELECT 1 LIMIT CAST(CAST(1 AS INT64) AS INT64)",
    ] {
        assert!(
            resolved(sql).contains("has_explicit_type"),
            "{sql}: the cast should have folded into an explicitly typed literal"
        );
    }
    let error = err("INSERT INTO t (x) VALUES (1) ASSERT_ROWS_MODIFIED CAST(1 AS STRING)");
    assert_eq!(
        error.upstream_string(),
        "ERROR: ASSERT_ROWS_MODIFIED expects an integer literal or parameter [at 1:51]",
        "one resolve_limit_operand serves all three clauses, but only LIMIT and OFFSET are \
         gated on FEATURE_LIMIT_OFFSET_EXPRESSIONS, so enabling it must leave this answer alone",
    );
    assert_eq!(
        error.analysis_kind(),
        Some(AnalysisKind::InvalidClauseArgument)
    );

    assert_analysis_error(&["SELECT 1 LIMIT CAST(-1 AS INT64)"]);
    assert_analysis_error(&[
        "SELECT 1 LIMIT CAST(LENGTH('a') AS INT64)",
        "SELECT 1 LIMIT CAST(1 AS STRING)",
        "SELECT 1 LIMIT CAST(1 AS FLOAT64)",
    ]);

    assert!(
        resolved("SELECT 1 LIMIT CAST(NUMERIC '2' AS INT64)").contains("has_explicit_type"),
        "the decimal cast should have folded into an explicitly typed literal"
    );

    assert!(
        resolved("SELECT 1 LIMIT CAST(CAST(2.0 AS STRING) AS INT64)").contains("has_explicit_type"),
        "the double cast should have folded into an explicitly typed literal"
    );
    for sql in [
        "SELECT 1 LIMIT CAST(CAST(1e15 AS STRING) AS INT64)",
        "SELECT 1 LIMIT CAST('abc' AS INT64)",
        "SELECT 1 LIMIT CAST(CAST(DATE '2020-01-01' AS STRING) AS INT64)",
    ] {
        assert_eq!(
            err(sql).upstream_string(),
            "ERROR: LIMIT expects an integer literal or parameter [at 1:16]",
            "for `{sql}`"
        );
    }

    assert!(
        resolved("SELECT 1 LIMIT CAST(CAST(2.0 AS NUMERIC) AS INT64)")
            .contains("has_explicit_type"),
        "the decimal cast over a float literal should have folded into an \
         explicitly typed literal"
    );
    assert!(
        resolved("SELECT 1 LIMIT CAST(CAST(CAST(2.0 AS FLOAT64) AS NUMERIC) AS INT64)")
            .contains("Literal(Int64(2), has_explicit_type)"),
        "the double should have folded through NUMERIC to an INT64 literal"
    );
}

#[test]
fn a_limit_or_offset_operand_may_be_a_query_parameter() {
    let options = AnalyzeOptions::default().with_query_parameters(QueryParameters::named([
        ("n", Type::Int64),
        ("s", Type::String),
    ]));
    let analyze = |sql: &str| analyze_with(sql, &catalog(), &options);

    assert!(
        analyze("SELECT 1 LIMIT @n").is_ok(),
        "`LIMIT expects an integer literal or parameter` names the parameter itself as \
         accepted, and BigQuery runs `LIMIT @n` (the compliance corpus's `param_limit_*` cases)",
    );
    assert!(analyze("SELECT 1 LIMIT 1 OFFSET @n").is_ok(), "OFFSET too");
    assert!(analyze("SELECT 1 LIMIT @n OFFSET @n").is_ok(), "and both");

    assert_eq!(
        analyze("SELECT 1 LIMIT @s")
            .expect_err("a parameter of the wrong type is still refused")
            .upstream_string(),
        "ERROR: LIMIT expects an integer literal or parameter [at 1:16]",
    );
}

#[test]
fn composed_query_limits_retain_parameter_types_and_output_columns() {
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
fn a_placement_refusal_names_its_clause_outside_where_and_the_select_list() {
    assert_service_replies(&[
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
fn a_limit_operands_own_validation_still_names_limit_or_offset() {
    assert_service_replies(&[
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
    let evidence = "real_bigquery jobs.insert dry runs 2026-10-14 against bigquerytest-503519 \
                    declaring @p; an INT64 one also executed `SELECT x FROM UNNEST([1, 2, 3]) \
                    AS x ORDER BY x LIMIT CAST(@p AS INT64)` to two rows";
    let declared = |ty: Type| {
        AnalyzeOptions::default().with_query_parameters(QueryParameters::named([("p", ty)]))
    };
    super::assert_replies_with(
        &catalog(),
        &declared(Type::Int64),
        &[
            (
                "SELECT 1 AS x LIMIT CAST(@p AS INT64)",
                super::ACCEPTED_OUTRIGHT,
            ),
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
        evidence,
        super::reply::service,
    );
    super::assert_replies_with(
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
        evidence,
        super::reply::service,
    );
}

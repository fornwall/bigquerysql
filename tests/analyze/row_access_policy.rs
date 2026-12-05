use super::{assert_upstream_replies, catalog, err, resolved, udf_stub::StubFunction};
use bigquerysql::{
    AnalysisKind, AnalyzeOptions, Column, Error, QueryParameters, SimpleCatalog, SimpleTable, Type,
    catalog::{UserDefinedArgumentInfo, UserDefinedArgumentType, UserDefinedFunctionSignature},
    resolved as r,
    resolved::ArgumentCardinality,
};
use bigquerysql::{analyze, analyze_with};

#[test]
fn the_row_access_policy_syntax_bigquery_refuses_raises_upstreams_own_gate() {
    assert_upstream_replies(&[
        (
            "CREATE ROW POLICY p1 ON KeyValue GRANT TO ('a') FILTER USING (Key = 1)",
            "ERROR: Expected keyword ACCESS between ROW and POLICY [at 1:1]",
        ),
        (
            "DROP ALL ROW POLICIES ON bar",
            "ERROR: Expected keyword ACCESS between ROW and POLICY [at 1:1]",
        ),
        (
            "CREATE ROW ACCESS POLICY p1 ON KeyValue TO 'a' FILTER USING (Key = 1)",
            "ERROR: Expected keyword GRANT before TO [at 1:41]",
        ),
        (
            "CREATE ROW ACCESS POLICY p1 ON KeyValue GRANT TO ('a') USING (Key = 1)",
            "ERROR: Expected keyword FILTER before USING [at 1:56]",
        ),
        (
            "CREATE ROW ACCESS POLICY ON KeyValue FILTER USING (Key = 1)",
            "ERROR: Omitting the GRANT TO clause is not supported for unnamed row access \
             policies [at 1:1]",
        ),
        (
            "CREATE OR REPLACE ROW ACCESS POLICY IF NOT EXISTS p1 ON KeyValue GRANT TO ('a') \
             FILTER USING (Key = 1)",
            "ERROR: CREATE ROW ACCESS POLICY cannot have both OR REPLACE and IF NOT EXISTS \
             [at 1:1]",
        ),
        (
            "CREATE OR REPLACE ROW ACCESS POLICY ON KeyValue GRANT TO ('a') \
             FILTER USING (Key = 1)",
            "ERROR: CREATE ROW ACCESS POLICY with CREATE_OR_REPLACE but policy name not \
             specified [at 1:1]",
        ),
        (
            "CREATE ROW ACCESS POLICY IF NOT EXISTS ON KeyValue GRANT TO ('a') \
             FILTER USING (Key = 1)",
            "ERROR: CREATE ROW ACCESS POLICY with CREATE_IF_NOT_EXISTS but policy name not \
             specified [at 1:1]",
        ),
        (
            "CREATE ROW ACCESS POLICY p1 ON no_such_table GRANT TO ('a') FILTER USING (Key = 1)",
            "ERROR: Table not found: no_such_table [at 1:32]",
        ),
        (
            "CREATE ROW ACCESS POLICY p1 ON KeyValue GRANT TO ('a') FILTER USING (k = 1)",
            "ERROR: Unrecognized name: k [at 1:70]",
        ),
        (
            "CREATE ROW ACCESS POLICY p1 ON KeyValue GRANT TO ('a') FILTER USING (Key)",
            "ERROR: USING clause should return type BOOL, but returns INT64 [at 1:70]",
        ),
        (
            "CREATE ROW ACCESS POLICY p1 ON KeyValue GRANT TO ('a') \
             FILTER USING (count(*) = 1)",
            "ERROR: Aggregate function COUNT(*) not allowed in CREATE ROW ACCESS POLICY \
             statement [at 1:70]",
        ),
    ]);
    for sql in [
        "CREATE ROW ACCESS POLICY ON KeyValue FILTER USING (Key = 1)",
        "CREATE OR REPLACE ROW ACCESS POLICY ON KeyValue GRANT TO ('a') FILTER USING (Key = 1)",
        "CREATE ROW ACCESS POLICY IF NOT EXISTS ON KeyValue GRANT TO ('a') FILTER USING (Key = 1)",
    ] {
        assert_ne!(
            err(sql).upstream_string(),
            "ERROR: Missing policy id",
            "each of these draws one of upstream's positioned gates above, and the service \
             answers its own unpositioned `Missing policy id` to all three (dry runs 2026-08-02) \
             before it looks the table up — an order no pass over a resolved tree can take",
        );
    }
}

#[test]
fn a_predicate_the_unparser_cannot_render_is_the_frontier_and_not_a_wrong_string() {
    let unrendered = |sql: &str| match err(sql) {
        Error::Unsupported { feature } => feature,
        other => panic!("expected Unsupported for `{sql}`, got {other:?}"),
    };
    assert!(
        unrendered(
            "CREATE ROW ACCESS POLICY p1 ON KeyValue GRANT TO ('a') \
             FILTER USING (Key BETWEEN 1 AND 2)"
        )
        .starts_with("rendering `Key BETWEEN 1 AND 2` back to SQL"),
        "predicate_str is upstream's unparser output byte for byte, so a shape this port cannot \
         render has to be refused rather than approximated",
    );
    assert!(
        unrendered(
            "CREATE ROW ACCESS POLICY p1 ON KeyValue GRANT TO ('a') FILTER USING (Key IN (1, 2))"
        )
        .starts_with("rendering `Key IN (1, 2)` back to SQL"),
    );
}

#[test]
fn a_name_component_ending_in_a_separator_word_past_the_column_limit_breaks_before_its_dot() {
    let catalog = SimpleCatalog::new()
        .with_table(SimpleTable::new(
            "CREATED_BY",
            vec![Column::new("x", Type::Int64)],
        ))
        .with_function(StubFunction::new(
            ["CREATED_BY", "f"],
            vec![UserDefinedFunctionSignature {
                arguments: vec![UserDefinedArgumentInfo {
                    name: None,
                    ty: UserDefinedArgumentType::Concrete(Type::Int64),
                    cardinality: ArgumentCardinality::Required,
                    is_not_aggregate: false,
                }],
                result_type: Type::Int64,
            }],
        ));
    let predicate_str = |padding: usize, name: &str| {
        let sql = format!(
            "CREATE ROW ACCESS POLICY p ON CREATED_BY GRANT TO ('user:a@b.c') \
             FILTER USING (LENGTH('{}') = {name})",
            "a".repeat(padding),
        );
        match analyze(&sql, &catalog)
            .unwrap_or_else(|error| panic!("`{sql}` should analyze: {error:?}"))
            .into_statement()
        {
            r::Statement::CreateRowAccessPolicy(c) => c.predicate_str,
            other => panic!("expected a row access policy for `{sql}`, got {other:?}"),
        }
    };

    for (padding, name, want_after_padding) in [
        (76, "CREATED_BY.x", "') = CREATED_BY.x"),
        (77, "CREATED_BY.x", "') = CREATED_BY\n.x"),
        (84, "CREATED_BY.x", "') = CREATED_BY\n.x"),
        (76, "CREATED_BY.f(x)", "') = CREATED_BY.f(x)"),
        (77, "CREATED_BY.f(x)", "') = CREATED_BY\n.f(x)"),
        (84, "CREATED_BY.f(x)", "') = CREATED_BY\n.f(x)"),
    ] {
        assert_eq!(
            predicate_str(padding, name),
            format!("LENGTH('{}{want_after_padding}", "a".repeat(padding)),
            "`{name}` after {padding} padding bytes: upstream's unparser prints each name \
             component and each `.` as its own token, and once a line reaches 100 columns it \
             breaks after a token whose trailing word is AND, OR, ON, IN or BY — the `BY` of \
             `CREATED_BY` included. Every row here was measured against `googlesql-frontend` \
             on 2026-10-15",
        );
    }
}

#[test]
fn a_redundant_parenthesis_is_one_flag_upstream_prints_once_or_not_at_all() {
    let predicate_str = |predicate: &str| {
        let sql = format!(
            "CREATE ROW ACCESS POLICY p1 ON KeyValue GRANT TO ('a') FILTER USING ({predicate})"
        );
        match analyze(&sql, &catalog())
            .expect("should analyze")
            .into_statement()
        {
            r::Statement::CreateRowAccessPolicy(c) => c.predicate_str,
            other => panic!("expected a row access policy for `{sql}`, got {other:?}"),
        }
    };

    for (predicate, want) in [
        ("Key = (1)", "Key = 1"),
        ("Key = ((1))", "Key = 1"),
        ("Value = ('x')", "Value = 'x'"),
        ("(NULL)", "NULL"),
        ("(TRUE)", "TRUE"),
        ("(Key) = 1", "(Key) = 1"),
        ("((Key)) = 1", "(Key) = 1"),
        ("Key = (1 + 2)", "Key = (1 + 2)"),
        ("Key = ((1 + 2))", "Key = (1 + 2)"),
        ("(Key = 1)", "(Key = 1)"),
        ("((Key = 1))", "(Key = 1)"),
        ("Key = (-1)", "Key = (-1)"),
        (
            "(Key = 1) AND ((Value = 'a'))",
            "(Key = 1) AND (Value = 'a')",
        ),
    ] {
        assert_eq!(
            predicate_str(predicate),
            want,
            "for `{predicate}`: parenthesization is one flag per expression node rather than a \
             nesting, so any number of parentheses prints as at most one pair, and a leaf prints \
             none at all. Every row here was measured against `googlesql-frontend` on 2026-08-02",
        );
    }

    let parameter = AnalyzeOptions::default()
        .with_query_parameters(QueryParameters::named([("p", Type::Bool)]));
    let with_parameter = match analyze_with(
        "CREATE ROW ACCESS POLICY p1 ON KeyValue GRANT TO ('a') FILTER USING ((@p))",
        &catalog(),
        &parameter,
    )
    .expect("should analyze")
    .into_statement()
    {
        r::Statement::CreateRowAccessPolicy(c) => c.predicate_str,
        other => panic!("expected a row access policy, got {other:?}"),
    };
    assert_eq!(
        with_parameter, "@p",
        "`(@test_param_bool)` unparses as `@test_param_bool`, measured the same way",
    );
}

#[test]
fn a_predicate_too_deep_for_the_parser_never_reaches_the_unparser() {
    crate::stack_budget::on_the_parser_stack_budget(|| {
        let policy = |depth: usize| {
            format!(
                "CREATE ROW ACCESS POLICY p1 ON KeyValue GRANT TO ('a') FILTER USING ({}Key = 1{})",
                "(".repeat(depth),
                ")".repeat(depth),
            )
        };
        assert!(
            analyze(&policy(100), &catalog()).is_ok(),
            "a hundred parentheses are inside the parser's own recursion budget",
        );
        assert!(
            matches!(
                analyze(&policy(5_000), &catalog()),
                Err(Error::Parse { .. })
            ),
            "the unparser walks the same parse tree the parser already bounded, so it needs no \
             depth guard of its own",
        );

        let spined = |terms: usize| {
            format!(
                "CREATE ROW ACCESS POLICY p1 ON KeyValue GRANT TO ('a') FILTER USING (Key = {})",
                vec!["1"; terms].join("+"),
            )
        };
        assert!(analyze(&spined(50), &catalog()).is_ok());
        let deep = analyze(&spined(50_000), &catalog()).unwrap_err();
        assert_eq!(
            deep.upstream_string(),
            "ERROR: Out of stack space due to deeply nested query expression during query \
             resolution",
            "a left-associative `+` chain builds a left spine the parser's recursion budget \
             never sees; the analyzer's `expr_depth` is the guard the unparser stands behind",
        );
    });
}

#[test]
fn the_row_access_policy_surface_the_service_lacks_raises_the_sentence_it_lacks_it_with() {
    for (sql, want) in [
        (
            "ALTER ROW ACCESS POLICY p1 ON KeyValue RENAME TO p2",
            "ERROR: Statement not supported: AlterRowAccessPolicyStatement [at 1:1]",
        ),
        (
            "ALTER ROW ACCESS POLICY p1 ON KeyValue REVOKE FROM ALL",
            "ERROR: Statement not supported: AlterRowAccessPolicyStatement [at 1:1]",
        ),
        (
            "ALTER ROW ACCESS POLICY p1 ON no_such_table RENAME TO p2",
            "ERROR: Statement not supported: AlterRowAccessPolicyStatement [at 1:1]",
        ),
        (
            "ALTER ALL ROW ACCESS POLICIES ON KeyValue REVOKE FROM ALL",
            "ERROR: Statement not supported: AlterAllRowAccessPoliciesStatement [at 1:1]",
        ),
    ] {
        let e = err(sql);
        assert_eq!(
            e.upstream_string(),
            want,
            "the service answers that sentence for every form measured against \
             bigquerytest-503519 on 2026-08-02 — GRANT TO, FILTER USING, REVOKE FROM, REVOKE \
             FROM ALL, RENAME TO, IF EXISTS, several actions at once, and a target table that \
             does not exist. It carries a position, which makes it a resolver gate rather than \
             the porting frontier an `Unsupported` would claim",
        );
        assert!(
            matches!(&e, Error::Analysis { kind, .. } if *kind == AnalysisKind::ProductRestriction),
            "{sql}: {e:?}",
        );
    }
}

#[test]
fn an_unnamed_row_access_policy_resolves_here_and_the_service_refuses_it() {
    assert_eq!(
        resolved("CREATE ROW ACCESS POLICY ON KeyValue GRANT TO ('a') FILTER USING (Key = 1)"),
        "\
CreateRowAccessPolicyStmt ON KeyValue
  grantee: Literal(String(\"a\")) [STRING]
  table_scan:
    TableScan(KeyValue) [KeyValue.Key#1] column_index_list=[0]
  predicate: $equal(ColumnRef(KeyValue.Key#1) [INT64], Literal(Int64(1)) [INT64]) [BOOL]
  predicate_str: Key = 1
",
        "a divergence kept on record rather than closed: `CREATE ROW ACCESS POLICY ON \
         sq_scratch.rap_kv GRANT TO ('user:a@b.com') FILTER USING (key = 321)` answers `Missing \
         policy id` (2026-08-02), and so does the same statement over a table that does not \
         exist — so the service decides it before name resolution",
    );
}

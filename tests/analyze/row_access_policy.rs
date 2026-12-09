use super::{
    ACCEPTED, assert_divergences, assert_outcomes, catalog, rejected, resolved,
    udf_stub::StubFunction,
};
use bigquerysql::ErrorKind;
use bigquerysql::dialect::ErrorExt as _;
use bigquerysql::{
    AnalysisKind, AnalyzeOptions, Catalog, Column, QueryParameters, SimpleCatalog, SimpleTable,
    Type,
    catalog::{UserDefinedArgumentInfo, UserDefinedArgumentType, UserDefinedFunctionSignature},
    resolved as r,
    resolved::ArgumentCardinality,
};
use bigquerysql::{analyze, analyze_with};

fn predicate_str(sql: &str, catalog: &dyn Catalog, options: &AnalyzeOptions) -> String {
    match analyze_with(sql, catalog, options)
        .unwrap_or_else(|error| panic!("`{sql}` should analyze: {error:?}"))
        .into_statement()
    {
        r::Statement::CreateRowAccessPolicy(c) => c.predicate_str,
        other => panic!("expected a row access policy for `{sql}`, got {other:?}"),
    }
}

#[test]
fn malformed_row_access_policies_raise_upstreams_gates() {
    assert_outcomes(&[
        (
            "CREATE ROW POLICY p1 ON KeyValue GRANT TO ('a') FILTER USING (Key = 1)",
            "Expected keyword ACCESS between ROW and POLICY at [1:1]",
        ),
        (
            "DROP ALL ROW POLICIES ON bar",
            "Expected keyword ACCESS between ROW and POLICY at [1:1]",
        ),
        (
            "CREATE ROW ACCESS POLICY p1 ON KeyValue TO 'a' FILTER USING (Key = 1)",
            "Expected keyword GRANT before TO at [1:41]",
        ),
        (
            "CREATE ROW ACCESS POLICY p1 ON KeyValue GRANT TO ('a') USING (Key = 1)",
            "Expected keyword FILTER before USING at [1:56]",
        ),
        (
            "CREATE OR REPLACE ROW ACCESS POLICY IF NOT EXISTS p1 ON KeyValue GRANT TO ('a') \
             FILTER USING (Key = 1)",
            "CREATE ROW ACCESS POLICY cannot have both OR REPLACE and IF NOT EXISTS at [1:1]",
        ),
        (
            "CREATE ROW ACCESS POLICY p1 ON no_such_table GRANT TO ('a') FILTER USING (Key = 1)",
            "Table not found: no_such_table at [1:32]",
        ),
        (
            "CREATE ROW ACCESS POLICY p1 ON KeyValue GRANT TO ('a') FILTER USING (k = 1)",
            "Unrecognized name: k at [1:70]",
        ),
        (
            "CREATE ROW ACCESS POLICY p1 ON KeyValue GRANT TO ('a') FILTER USING (Key)",
            "USING clause should return type BOOL, but returns INT64 at [1:70]",
        ),
        (
            "CREATE ROW ACCESS POLICY p1 ON KeyValue GRANT TO ('a') \
             FILTER USING (count(*) = 1)",
            "Aggregate function COUNT(*) not allowed in CREATE ROW ACCESS POLICY \
             statement at [1:70]",
        ),
    ]);
}

#[test]
fn an_unnamed_row_access_policy_diverges_from_bigquery() {
    // BigQuery answers `Missing policy id` to every unnamed policy, before it looks the table
    // up: an order no pass over a resolved tree can take.
    assert_divergences(&[
        (
            "CREATE ROW ACCESS POLICY ON KeyValue FILTER USING (Key = 1)",
            "Omitting the GRANT TO clause is not supported for unnamed row access policies \
             at [1:1]",
            "Missing policy id",
        ),
        (
            "CREATE OR REPLACE ROW ACCESS POLICY ON KeyValue GRANT TO ('a') \
             FILTER USING (Key = 1)",
            "CREATE ROW ACCESS POLICY with CREATE_OR_REPLACE but policy name not specified \
             at [1:1]",
            "Missing policy id",
        ),
        (
            "CREATE ROW ACCESS POLICY IF NOT EXISTS ON KeyValue GRANT TO ('a') \
             FILTER USING (Key = 1)",
            "CREATE ROW ACCESS POLICY with CREATE_IF_NOT_EXISTS but policy name not specified \
             at [1:1]",
            "Missing policy id",
        ),
        (
            "CREATE ROW ACCESS POLICY ON KeyValue GRANT TO ('a') FILTER USING (Key = 1)",
            ACCEPTED,
            "Missing policy id",
        ),
    ]);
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
    );
}

#[test]
fn a_predicate_the_unparser_cannot_render_is_unsupported() {
    for (predicate, feature) in [
        (
            "Key BETWEEN 1 AND 2",
            "rendering `Key BETWEEN 1 AND 2` back to SQL",
        ),
        ("Key IN (1, 2)", "rendering `Key IN (1, 2)` back to SQL"),
    ] {
        let sql = format!(
            "CREATE ROW ACCESS POLICY p1 ON KeyValue GRANT TO ('a') FILTER USING ({predicate})"
        );
        let error = rejected(&sql);
        assert!(
            error.kind() == ErrorKind::Unsupported && error.message().starts_with(feature),
            "for `{sql}`: {error:?}"
        );
    }
}

#[test]
fn the_predicate_breaks_a_long_line_after_a_name_ending_in_by() {
    // googlesql-frontend breaks a line past 100 columns after a token whose trailing word is AND,
    // OR, ON, IN or BY, and prints each name component and `.` as its own token.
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
    for (padding, name, want_after_padding) in [
        (76, "CREATED_BY.x", "') = CREATED_BY.x"),
        (77, "CREATED_BY.x", "') = CREATED_BY\n.x"),
        (84, "CREATED_BY.x", "') = CREATED_BY\n.x"),
        (76, "CREATED_BY.f(x)", "') = CREATED_BY.f(x)"),
        (77, "CREATED_BY.f(x)", "') = CREATED_BY\n.f(x)"),
        (84, "CREATED_BY.f(x)", "') = CREATED_BY\n.f(x)"),
    ] {
        let padding = "a".repeat(padding);
        let sql = format!(
            "CREATE ROW ACCESS POLICY p ON CREATED_BY GRANT TO ('user:a@b.c') \
             FILTER USING (LENGTH('{padding}') = {name})",
        );
        assert_eq!(
            predicate_str(&sql, &catalog, &AnalyzeOptions::default()),
            format!("LENGTH('{padding}{want_after_padding}"),
            "for `{sql}`",
        );
    }
}

#[test]
fn the_predicate_prints_at_most_one_pair_of_redundant_parentheses() {
    // Parenthesization is one flag per expression node, and a leaf prints none.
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
        let sql = format!(
            "CREATE ROW ACCESS POLICY p1 ON KeyValue GRANT TO ('a') FILTER USING ({predicate})"
        );
        assert_eq!(
            predicate_str(&sql, &catalog(), &AnalyzeOptions::default()),
            want,
            "for `{sql}`"
        );
    }
    let parameter = AnalyzeOptions::default()
        .with_query_parameters(QueryParameters::named([("p", Type::Bool)]));
    assert_eq!(
        predicate_str(
            "CREATE ROW ACCESS POLICY p1 ON KeyValue GRANT TO ('a') FILTER USING ((@p))",
            &catalog(),
            &parameter,
        ),
        "@p",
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
        assert!(analyze(&policy(100), &catalog()).is_ok());
        assert_eq!(
            analyze(&policy(5_000), &catalog())
                .map_err(|error| error.kind())
                .err(),
            Some(ErrorKind::Parse)
        );

        // A left-associative `+` chain escapes the parser's recursion budget; the analyzer's
        // expression depth guards the unparser.
        let spined = |terms: usize| {
            format!(
                "CREATE ROW ACCESS POLICY p1 ON KeyValue GRANT TO ('a') FILTER USING (Key = {})",
                vec!["1"; terms].join("+"),
            )
        };
        assert!(analyze(&spined(50), &catalog()).is_ok());
        assert_eq!(
            analyze(&spined(50_000), &catalog())
                .unwrap_err()
                .upstream_string(),
            "ERROR: Out of stack space due to deeply nested query expression during query \
             resolution",
        );
    });
}

#[test]
fn alter_row_access_policy_is_refused_at_the_statement() {
    let cases = [
        (
            "ALTER ROW ACCESS POLICY p1 ON KeyValue RENAME TO p2",
            "Statement not supported: AlterRowAccessPolicyStatement at [1:1]",
        ),
        (
            "ALTER ROW ACCESS POLICY p1 ON KeyValue REVOKE FROM ALL",
            "Statement not supported: AlterRowAccessPolicyStatement at [1:1]",
        ),
        (
            "ALTER ROW ACCESS POLICY p1 ON no_such_table RENAME TO p2",
            "Statement not supported: AlterRowAccessPolicyStatement at [1:1]",
        ),
        (
            "ALTER ALL ROW ACCESS POLICIES ON KeyValue REVOKE FROM ALL",
            "Statement not supported: AlterAllRowAccessPoliciesStatement at [1:1]",
        ),
    ];
    assert_outcomes(&cases);
    for (sql, _) in cases {
        assert_eq!(
            rejected(sql).kind(),
            ErrorKind::Analysis(AnalysisKind::ProductRestriction),
            "for `{sql}`"
        );
    }
}

#[test]
fn a_grantee_parameter_of_a_non_string_type_is_refused() {
    let declared = AnalyzeOptions::default()
        .with_query_parameters(QueryParameters::named([("p", Type::Int64)]));
    assert_eq!(
        analyze_with(
            "CREATE ROW ACCESS POLICY p1 ON KeyValue GRANT TO (@p) FILTER USING (Key = 1)",
            &catalog(),
            &declared,
        )
        .unwrap_err()
        .upstream_string(),
        "ERROR: Query parameters in the GRANTEE list must be STRING type [at 1:51]",
    );
}

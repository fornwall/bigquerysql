use super::{catalog, upstream, upstream_dump};
use bigquerysql as fe;
use bigquerysql::{AnalyzeOptions, QueryParameters, Type};
#[test]
fn row_access_policy_statements_render_in_upstreams_fields() {
    assert_eq!(
        upstream(
            "CREATE ROW ACCESS POLICY p1 ON KeyValue GRANT TO (\"foo@google.com\") \
             FILTER USING (Key = 321)"
        ),
        "\
CreateRowAccessPolicyStmt
+-name=\"p1\"
+-target_name_path=KeyValue
+-grantee_expr_list=
| +-Literal(type=STRING, value=\"foo@google.com\")
+-table_scan=
| +-TableScan(column_list=[KeyValue.Key#1], table=KeyValue, column_index_list=[0])
+-predicate=
| +-FunctionCall(GoogleSQL:$equal(INT64, INT64) -> BOOL)
|   +-ColumnRef(type=INT64, column=KeyValue.Key#1)
|   +-Literal(type=INT64, value=321)
+-predicate_str=\"Key = 321\"
",
    );
    assert_eq!(
        upstream(
            "CREATE OR REPLACE ROW ACCESS POLICY p1 ON KeyValue GRANT TO (\"a\", \"b\") \
             FILTER USING (abs(Key) = 321)"
        ),
        "\
CreateRowAccessPolicyStmt
+-create_mode=CREATE_OR_REPLACE
+-name=\"p1\"
+-target_name_path=KeyValue
+-grantee_expr_list=
| +-Literal(type=STRING, value=\"a\")
| +-Literal(type=STRING, value=\"b\")
+-table_scan=
| +-TableScan(column_list=[KeyValue.Key#1], table=KeyValue, column_index_list=[0])
+-predicate=
| +-FunctionCall(GoogleSQL:$equal(INT64, INT64) -> BOOL)
|   +-FunctionCall(GoogleSQL:abs(INT64) -> INT64)
|   | +-ColumnRef(type=INT64, column=KeyValue.Key#1)
|   +-Literal(type=INT64, value=321)
+-predicate_str=\"abs(Key) = 321\"
",
    );
    assert_eq!(
        upstream(
            "CREATE ROW ACCESS POLICY IF NOT EXISTS p1 ON KeyValue GRANT TO (\"a\") \
             FILTER USING (NULL)"
        ),
        "\
CreateRowAccessPolicyStmt
+-create_mode=CREATE_IF_NOT_EXISTS
+-name=\"p1\"
+-target_name_path=KeyValue
+-grantee_expr_list=
| +-Literal(type=STRING, value=\"a\")
+-table_scan=
| +-TableScan(table=KeyValue)
+-predicate=
| +-Literal(type=BOOL, value=NULL)
+-predicate_str=\"NULL\"
",
    );
    assert_eq!(
        upstream(
            "CREATE ROW ACCESS POLICY p1 ON KeyValue GRANT TO (\"a\") \
             FILTER USING (Key = +321 and KeyValue.Value = 'abc')"
        ),
        "\
CreateRowAccessPolicyStmt
+-name=\"p1\"
+-target_name_path=KeyValue
+-grantee_expr_list=
| +-Literal(type=STRING, value=\"a\")
+-table_scan=
| +-TableScan(column_list=KeyValue.[Key#1, Value#2], table=KeyValue, column_index_list=[0, 1])
+-predicate=
| +-FunctionCall(GoogleSQL:$and(BOOL, repeated(1) BOOL) -> BOOL)
|   +-FunctionCall(GoogleSQL:$equal(INT64, INT64) -> BOOL)
|   | +-ColumnRef(type=INT64, column=KeyValue.Key#1)
|   | +-Literal(type=INT64, value=321)
|   +-FunctionCall(GoogleSQL:$equal(STRING, STRING) -> BOOL)
|     +-ColumnRef(type=STRING, column=KeyValue.Value#2)
|     +-Literal(type=STRING, value=\"abc\")
+-predicate_str=\"Key = +321 AND KeyValue.Value = 'abc'\"
",
        "`predicate_str` is `parser/unparser.cc` over the *parse* tree, so it keeps the unary \
         plus and the literal's own quoting that the resolved tree has already folded away, and \
         upper-cases the operator keyword",
    );
    assert_eq!(
        upstream("DROP ROW ACCESS POLICY foo ON bar"),
        "DropRowAccessPolicyStmt(name=\"foo\", target_name_path=bar)\n",
    );
    assert_eq!(
        upstream("DROP ROW ACCESS POLICY IF EXISTS `IF EXISTS foo` ON bar"),
        "DropRowAccessPolicyStmt(is_if_exists=TRUE, name=\"IF EXISTS foo\", target_name_path=bar)\n",
    );
    assert_eq!(
        upstream("DROP ALL ROW ACCESS POLICIES ON namespace.`all table`"),
        "DropRowAccessPolicyStmt(is_drop_all=TRUE, target_name_path=namespace.`all table`)\n",
        "neither DROP form resolves the target table, so a name the catalog lacks is a tree \
         rather than an error — which is upstream's shape and not the service's, whose reply to \
         `DROP ROW ACCESS POLICY p1 ON sq_scratch.no_such_table` is `Not found: Table \
         bigquerytest-503519:sq_scratch.no_such_table` (2026-08-02)",
    );
}

#[test]
fn a_query_parameter_reaches_the_grantee_list() {
    let string_p = AnalyzeOptions::default()
        .with_query_parameters(QueryParameters::named([("p", Type::String)]));
    let stmt = fe::analyze_with(
        "CREATE ROW ACCESS POLICY p1 ON KeyValue GRANT TO (@p) FILTER USING (Key = 1)",
        &catalog(),
        &string_p,
    )
    .expect("should analyze")
    .into_statement();
    assert_eq!(
        upstream_dump::upstream_debug_string(&stmt),
        "\
CreateRowAccessPolicyStmt
+-name=\"p1\"
+-target_name_path=KeyValue
+-grantee_expr_list=
| +-Parameter(type=STRING, name=\"p\")
+-table_scan=
| +-TableScan(column_list=[KeyValue.Key#1], table=KeyValue, column_index_list=[0])
+-predicate=
| +-FunctionCall(GoogleSQL:$equal(INT64, INT64) -> BOOL)
|   +-ColumnRef(type=INT64, column=KeyValue.Key#1)
|   +-Literal(type=INT64, value=1)
+-predicate_str=\"Key = 1\"
",
        "FEATURE_PARAMETERS_IN_GRANTEE_LIST is on for BigQuery: `CREATE ROW ACCESS POLICY p1 ON \
         sq_scratch.rap_kv GRANT TO (@@project_id) FILTER USING (key = 321)` is accepted \
         outright by the service (2026-08-02), where the feature-off branch of \
         resolver_stmt.cc's AddGranteeToList answers `The GRANTEE list only supports string \
         literals, not system variables`",
    );
    let wrong_type = AnalyzeOptions::default()
        .with_query_parameters(QueryParameters::named([("p", Type::Int64)]));
    assert_eq!(
        fe::analyze_with(
            "CREATE ROW ACCESS POLICY p1 ON KeyValue GRANT TO (@p) FILTER USING (Key = 1)",
            &catalog(),
            &wrong_type,
        )
        .unwrap_err()
        .upstream_string(),
        "ERROR: Query parameters in the GRANTEE list must be STRING type [at 1:51]",
    );
}

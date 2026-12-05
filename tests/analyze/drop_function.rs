use super::{
    assert_upstream_replies, assert_upstream_replies_with_evidence, catalog, err, resolved,
};
use bigquerysql::Error;
use bigquerysql::analyze;

#[test]
fn a_drop_function_resolves_its_name_and_its_optional_argument_types() {
    assert_eq!(
        resolved("DROP FUNCTION ds.f()"),
        "DropFunctionStmt ds.f()\n",
        "an empty parameter list is a written signature, distinct from writing none: real \
         BigQuery answers `DROP FUNCTION sq_scratch.sq_dropfn_scalar()` with `No matching \
         signature found ...` where the bare name drops the INT64 overload (bigquerytest-503519, \
         dry runs 2026-08-10)",
    );
    assert_eq!(
        resolved("DROP FUNCTION ds.f(x INT64, INT64 NOT AGGREGATE, a INT64 DEFAULT 1, x INT64)"),
        "DropFunctionStmt ds.f(INT64, INT64, INT64, INT64)\n",
        "an argument's name, its NOT AGGREGATE marker and its DEFAULT value are all read and \
         dropped, and a repeated name is no error: upstream stores every argument name as the \
         empty string (googlesql/analyzer/resolver_stmt.cc:7833), and real BigQuery accepts \
         `DROP FUNCTION sq_scratch.sq_nf(s STRING, INT64 NOT AGGREGATE)`, \
         `DROP FUNCTION sq_scratch.sq_nf(a INT64, a INT64)` and \
         `DROP FUNCTION sq_scratch.sq_nf(a INT64 DEFAULT 1)`, each answering its \
         `Not found: Routine` (bigquerytest-503519, dry runs 2026-08-10)",
    );
}

#[test]
fn the_argument_refusals_are_the_services_own_sentences_and_positions() {
    assert_upstream_replies(&[
        (
            "DROP FUNCTION ds.f(STRING(10))",
            "ERROR: Parameterized types are not supported in function arguments [at 1:26]",
        ),
        (
            "DROP FUNCTION ds.f(STRING COLLATE 'und:ci')",
            "ERROR: Type with collation name is not supported in function arguments [at 1:27]",
        ),
        (
            "DROP FUNCTION ds.f(INT64 AS type_alias)",
            "ERROR: Non-templated arguments in DROP FUNCTION do not support type aliases \
             [at 1:26]",
        ),
        (
            "DROP FUNCTION ds.f(a ANY TYPE)",
            "ERROR: Templated arguments in DROP FUNCTION are not supported yet [at 1:22]",
        ),
        (
            "DROP FUNCTION ds.f(a ANY TYPE AS type_alias)",
            "ERROR: Templated arguments with type aliases are not supported yet [at 1:31]",
        ),
        (
            "DROP FUNCTION ds.f(ANY STRING)",
            "ERROR: Templated arguments with ANY STRING are not supported [at 1:20]",
        ),
        (
            "DROP FUNCTION ds.f(INT32)",
            "ERROR: Type not found: INT32 [at 1:20]",
        ),
    ]);
}

#[test]
fn the_service_answers_each_refusal_at_the_same_column() {
    assert_upstream_replies_with_evidence(
        &[
            (
                "DROP FUNCTION sq_scratch.f(abcdefgh STRING(10))",
                "ERROR: Parameterized types are not supported in function arguments [at 1:43]",
            ),
            (
                "DROP FUNCTION sq_scratch.f(abcdefgh STRING COLLATE 'und:ci')",
                "ERROR: Type with collation name is not supported in function arguments [at 1:44]",
            ),
            (
                "DROP FUNCTION sq_scratch.f(abcdefgh INT64 AS type_alias)",
                "ERROR: Non-templated arguments in DROP FUNCTION do not support type aliases \
                 [at 1:43]",
            ),
            (
                "DROP FUNCTION sq_scratch.f(abcdefgh ANY TYPE)",
                "ERROR: Templated arguments in DROP FUNCTION are not supported yet [at 1:37]",
            ),
            (
                "DROP FUNCTION sq_scratch.f(INT64, abcdefgh ANY TYPE)",
                "ERROR: Templated arguments in DROP FUNCTION are not supported yet [at 1:44]",
            ),
            (
                "DROP FUNCTION sq_scratch.f(abcdefgh ANY STRING)",
                "ERROR: Templated arguments with ANY STRING are not supported [at 1:37]",
            ),
            (
                "DROP FUNCTION sq_scratch.f(abcdefgh ANY PROTO)",
                "ERROR: Templated arguments other than ANY TYPE or ANY TABLE in DROP FUNCTION are \
                 not supported yet [at 1:37]",
            ),
            (
                "DROP FUNCTION sq_scratch.f(a ANY TYPE)",
                "ERROR: Templated arguments in DROP FUNCTION are not supported yet [at 1:30]",
            ),
            (
                "DROP FUNCTION sq_scratch.f(a ANY TYPE AS type_alias)",
                "ERROR: Templated arguments with type aliases are not supported yet [at 1:39]",
            ),
            (
                "DROP FUNCTION sq_scratch.f(ANY STRING)",
                "ERROR: Templated arguments with ANY STRING are not supported [at 1:28]",
            ),
        ],
        "the same statements were asked of bigquerytest-503519 on 2026-08-10 (dry runs), \
         which answered each of these sentences at exactly this column — the sibling test \
         above only fixes this port against itself, while these lines are the service's \
         transcript. The `abcdefgh` rows are what tells the *parameter's* start from its \
         *type's*: the service points every one of these at the type, so a one-letter \
         argument name proves nothing about which it names",
    );
}

#[test]
fn a_table_argument_is_the_porting_frontier_because_the_service_crashes_on_one() {
    let frontier = |sql: &str| match analyze(sql, &catalog()) {
        Err(Error::Unsupported { feature }) => feature,
        other => panic!("expected Unsupported for `{sql}`, got {other:?}"),
    };
    for sql in [
        "DROP FUNCTION ds.f(x ANY TABLE)",
        "DROP FUNCTION ds.f(x TABLE<z INT64>)",
    ] {
        assert!(
            frontier(sql).contains("21631273"),
            "upstream resolves a table argument in DROP FUNCTION \
             (googlesql/analyzer/resolver_stmt.cc:7804), but real BigQuery answers both \
             spellings `An internal error occurred ... Error: 21631273` \
             (bigquerytest-503519, dry runs 2026-08-10) — an internal error states no \
             behaviour to port, so this stays the frontier rather than becoming a resolved \
             tree nothing measured: {sql}",
        );
    }
}

#[test]
fn drop_table_function_has_its_own_resolved_node_and_refuses_a_signature() {
    assert_eq!(
        err("DROP TABLE FUNCTION ds.f()").upstream_string(),
        "ERROR: Syntax error: Parameters are not supported for DROP TABLE FUNCTION because table \
         functions don't support overloading [at 1:25]",
        "BigQuery gives DROP TABLE FUNCTION its own resolved node, and a written signature is a \
         positioned resolver refusal (bigquerytest-503519, dry run 2026-08-21)",
    );
}

use super::{assert_upstream_replies, err, resolved};

#[test]
fn a_drop_function_resolves_its_name_and_its_optional_argument_types() {
    // An empty parameter list is a written signature, distinct from writing none.
    assert_eq!(
        resolved("DROP FUNCTION ds.f()"),
        "DropFunctionStmt ds.f()\n"
    );
    // Argument names, NOT AGGREGATE and DEFAULT are read and dropped; a repeated name is no error.
    assert_eq!(
        resolved("DROP FUNCTION ds.f(x INT64, INT64 NOT AGGREGATE, a INT64 DEFAULT 1, x INT64)"),
        "DropFunctionStmt ds.f(INT64, INT64, INT64, INT64)\n",
    );
}

#[test]
fn drop_function_argument_refusals_point_at_the_type() {
    // The `abcdefgh` rows tell the type's start from the parameter's.
    assert_upstream_replies(&[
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
        (
            "DROP FUNCTION ds.f(INT32)",
            "ERROR: Type not found: INT32 [at 1:20]",
        ),
    ]);
}

#[test]
fn a_drop_function_table_argument_is_unsupported() {
    // BigQuery answers both with internal error 21631273, which states no behavior to model.
    for sql in [
        "DROP FUNCTION ds.f(x ANY TABLE)",
        "DROP FUNCTION ds.f(x TABLE<z INT64>)",
    ] {
        let error = err(sql);
        assert!(
            error.is_unsupported() && error.to_string().contains("21631273"),
            "for `{sql}`: {error:?}"
        );
    }
}

#[test]
fn drop_table_function_refuses_a_signature() {
    assert_upstream_replies(&[(
        "DROP TABLE FUNCTION ds.f()",
        "ERROR: Syntax error: Parameters are not supported for DROP TABLE FUNCTION because table \
         functions don't support overloading [at 1:25]",
    )]);
}

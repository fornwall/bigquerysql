use super::rejected;
use bigquerysql::ErrorKind;

#[test]
fn a_drop_function_table_argument_is_unsupported() {
    // BigQuery answers both with internal error 21631273, which states no behavior to model.
    for sql in [
        "DROP FUNCTION ds.f(x ANY TABLE)",
        "DROP FUNCTION ds.f(x TABLE<z INT64>)",
    ] {
        let error = rejected(sql);
        assert!(
            error.kind() == ErrorKind::Unsupported && error.to_string().contains("21631273"),
            "for `{sql}`: {error:?}"
        );
    }
}

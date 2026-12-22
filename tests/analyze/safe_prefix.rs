use super::resolved;

#[track_caller]
fn assert_safe_error_mode(sqls: &[&str]) {
    for sql in sqls {
        let tree = resolved(sql);
        assert!(
            tree.contains("error_mode=SafeErrorMode"),
            "for `{sql}`:\n{tree}"
        );
    }
}

#[test]
fn safe_ascii_is_refused_for_the_bytes_overload_alone() {
    assert_safe_error_mode(&["SELECT SAFE.ASCII('a')"]);
}

#[test]
fn safe_is_refused_on_builtins_bigquery_restricts() {
    assert_safe_error_mode(&[
        "SELECT SAFE.ABS(x) FROM t",
        "SELECT SAFE.SUBSTR(label, 1) FROM t",
        "SELECT SAFE.SUBSTRING(label, 1) FROM t",
        "SELECT SAFE.CEILING(x) FROM t",
        "SELECT SAFE.CEIL(x) FROM t",
        "SELECT SAFE.POWER(x, 2) FROM t",
        "SELECT SAFE.POW(x, 2) FROM t",
        "SELECT SAFE.DIV(x, 2) FROM t",
        "SELECT SAFE.CONCAT(label, 'a') FROM t",
        "SELECT SAFE.FROM_BASE64('YQ==')",
        "SELECT SAFE.FROM_BASE32('MFRGG===')",
        "SELECT SAFE.PARSE_DATE('%Y-%m-%d', label) FROM t",
    ]);
}

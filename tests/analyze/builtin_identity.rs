use super::{catalog, tree};
use bigquerysql::resolved::visit::Node;
use bigquerysql::resolved::{self as r, ErrorMode};
use bigquerysql::resolved::{BuiltinFunction, Function};

/// The builtin and error mode of the only scalar call in `sql`.
fn only_builtin_call(sql: &str) -> (BuiltinFunction, ErrorMode) {
    let statement = super::analyzed(sql);
    let calls: Vec<_> = Node::Statement(&statement)
        .descendants()
        .filter_map(|node| match node.as_expr()? {
            r::Expr::FunctionCall {
                function: Function::Builtin(builtin),
                error_mode,
                ..
            } => Some((*builtin, *error_mode)),
            _ => None,
        })
        .collect();
    let [call] = calls[..] else {
        panic!("`{sql}` has {} builtin calls", calls.len());
    };
    call
}

fn builtin(name: &str) -> BuiltinFunction {
    BuiltinFunction::lookup(&[name]).unwrap_or_else(|| panic!("no builtin `{name}`"))
}

#[test]
fn aliases_and_case_resolve_to_one_builtin() {
    for (sql, name) in [
        ("SELECT PoWeR(2.0, 3.0)", "pow"),
        ("SELECT CEILING(2.0)", "ceil"),
        ("SELECT Character_Length('abc')", "char_length"),
        ("SELECT OCTET_LENGTH('abc')", "byte_length"),
    ] {
        let (resolved, mode) = only_builtin_call(sql);
        assert_eq!(resolved.name(), name, "for `{sql}`");
        assert_eq!(mode, ErrorMode::DefaultErrorMode, "for `{sql}`");
    }
    assert_eq!(builtin("POWER"), builtin("pow"));
    assert_eq!(builtin("ceiling"), builtin("ceil"));
    assert_eq!(builtin("character_length"), builtin("char_length"));
    assert_eq!(builtin("octet_length"), builtin("byte_length"));
}

#[test]
fn safe_changes_the_error_mode_and_not_the_builtin() {
    assert_eq!(
        only_builtin_call("SELECT POWER(2.0, 3.0)"),
        (builtin("pow"), ErrorMode::DefaultErrorMode)
    );
    assert_eq!(
        only_builtin_call("SELECT SAFE.POWER(2.0, 3.0)"),
        (builtin("pow"), ErrorMode::SafeErrorMode)
    );
}

#[test]
fn supports_distinct_agrees_with_what_analysis_accepts() {
    for (name, sql, error) in [
        (
            "count",
            "SELECT COUNT(DISTINCT x) FROM UNNEST([1]) AS x",
            None,
        ),
        (
            "stddev_samp",
            "SELECT STDDEV_SAMP(DISTINCT x) FROM UNNEST([1.0]) AS x",
            None,
        ),
        (
            "corr",
            "SELECT CORR(DISTINCT x, x) FROM UNNEST([1.0]) AS x",
            Some("DISTINCT is not allowed for function CORR at [1:8]"),
        ),
        (
            "grouping",
            "SELECT GROUPING(DISTINCT x) FROM UNNEST([1]) AS x GROUP BY x",
            Some("Aggregate function GROUPING does not support DISTINCT in arguments at [1:8]"),
        ),
        (
            "upper",
            "SELECT UPPER(DISTINCT 'a')",
            Some("Non-aggregate function UPPER cannot be called with DISTINCT at [1:8]"),
        ),
        (
            "lag",
            "SELECT LAG(DISTINCT x) OVER (ORDER BY x) FROM UNNEST([1]) AS x",
            Some("DISTINCT is not allowed for analytic function lag at [1:8]"),
        ),
    ] {
        assert_eq!(builtin(name).supports_distinct(), error.is_none(), "{name}");
        let found = tree(&catalog(), sql).err().map(|error| error.to_string());
        assert_eq!(found.as_deref(), error);
    }
}

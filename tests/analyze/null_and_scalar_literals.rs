use super::{assert_analysis_error, resolved};

#[test]
fn null_coerces_to_bool_in_logical_op() {
    assert!(
        resolved("SELECT NULL OR NULL AS b")
            .contains("$or(Literal(Null) [BOOL], Literal(Null) [BOOL]) [BOOL]")
    );
}

#[test]
fn null_case_branch_takes_sibling_type() {
    assert!(
        resolved("SELECT CASE WHEN x > 0 THEN NULL ELSE NULL END AS c FROM t")
            .contains("c := $query.c#3 [INT64]")
    );
}

#[test]
fn safe_prefix_becomes_an_error_mode_on_the_call() {
    assert!(
        resolved("SELECT SAFE.SUBSTR(label, 1) AS n FROM t")
            .contains("substr({SAFE_ERROR_MODE} ColumnRef(t.label#2) [STRING]")
    );
    assert_eq!(
        resolved("SELECT saFE.SUBSTR(label, 1) AS n FROM t"),
        resolved("SELECT SAFE.SUBSTR(label, 1) AS n FROM t")
    );
    assert_analysis_error(&[
        "SELECT safe.safe.length(label) FROM t",
        "SELECT safe.net.parse_ip(label) FROM t",
    ]);
    assert_analysis_error(&["SELECT safe(label) FROM t"]);
}

#[test]
fn literal_null_operand_is_rejected_by_scalar_operators() {
    assert_analysis_error(&[
        "SELECT 1 + NULL",
        "SELECT NULL - 1",
        "SELECT 2 * NULL",
        "SELECT 2 / NULL",
        "SELECT x = NULL FROM t",
        "SELECT NULL = 6",
        "SELECT x < NULL FROM t",
        "SELECT label LIKE NULL FROM t",
        "SELECT x & NULL FROM t",
        "SELECT x | NULL FROM t",
        "SELECT x ^ NULL FROM t",
        "SELECT -NULL",
        "SELECT +NULL",
        "SELECT ~NULL",
        "SELECT NOT NULL",
    ]);
}

#[test]
fn is_predicate_accepts_bare_null_operand() {
    assert!(
        resolved("SELECT NULL IS NULL AS b").contains("$is_null(Literal(Null) [INT64]) [BOOL]")
    );
    assert!(resolved("SELECT NULL IS TRUE AS b").contains("$is_true(Literal(Null) [BOOL]) [BOOL]"));
}

#[test]
fn between_and_in_coerce_bare_null() {
    assert!(
        resolved("SELECT label BETWEEN 'a' AND NULL AS b FROM t")
            .contains("$between(ColumnRef(t.label#2) [STRING], Literal(String(\"a\")) [STRING], Literal(Null) [STRING]) [BOOL]")
    );
    assert!(resolved("SELECT NULL BETWEEN NULL AND NULL AS b").contains(
        "$between(Literal(Null) [INT64], Literal(Null) [INT64], Literal(Null) [INT64]) [BOOL]"
    ));
    assert!(
        resolved("SELECT label IN ('a', NULL) AS m FROM t")
            .contains("$in(ColumnRef(t.label#2) [STRING], Literal(String(\"a\")) [STRING], Literal(Null) [STRING]) [BOOL]")
    );
}

#[test]
fn where_null_coerces_to_bool() {
    assert!(resolved("SELECT x FROM t WHERE NULL").contains("predicate: Literal(Null) [BOOL]"));
}

#[test]
fn shift_operators_accept_bare_null() {
    assert!(
        resolved("SELECT x << NULL FROM t").contains(
            "$bitwise_left_shift(ColumnRef(t.x#1) [INT64], Literal(Null) [INT64]) [INT64]"
        )
    );
    assert!(
        resolved("SELECT x >> NULL FROM t").contains(
            "$bitwise_right_shift(ColumnRef(t.x#1) [INT64], Literal(Null) [INT64]) [INT64]"
        )
    );
}

#[test]
fn the_concat_operator_requires_matching_string_or_bytes_operands() {
    assert!(
        resolved(r#"SELECT b"a" || b"b" AS v"#)
            .contains("concat(Literal(Bytes([97])) [BYTES], Literal(Bytes([98])) [BYTES]) [BYTES]")
    );

    assert_analysis_error(&[
        r#"SELECT label || b"y" FROM t"#,
        r#"SELECT x || b"y" FROM t"#,
    ]);

    assert_analysis_error(&["SELECT label || NULL FROM t", "SELECT NULL || b'a' || 'c'"]);

    assert!(resolved("SELECT arr || arr FROM nested").contains("array_concat("));

    for sql in ["SELECT [] || [1]", "SELECT [1] || []", "SELECT [] || []"] {
        assert!(
            resolved(sql).contains("[ARRAY<INT64>]"),
            "{sql} should resolve to ARRAY<INT64>"
        );
    }

    assert_analysis_error(&[
        "SELECT [1] || 'a'",
        "SELECT [1] || 1",
        "SELECT arr || 'a' FROM nested",
        "SELECT [1] || ['a']",
        "SELECT [1] || [1.5]",
    ]);
}

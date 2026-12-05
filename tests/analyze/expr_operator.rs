use super::{assert_analysis_error, resolved};

#[test]
fn both_not_equal_spellings_lower_to_the_same_builtin() {
    assert_eq!(
        resolved("SELECT x <> 0 AS d FROM t"),
        resolved("SELECT x != 0 AS d FROM t"),
    );
}

#[test]
fn is_unknown_lowers_to_is_null_over_an_explicitly_typed_bool_operand() {
    assert!(
        resolved("SELECT TRUE IS NULL").contains("$is_null(Literal(Bool(true)) [BOOL]) [BOOL]")
    );
    assert!(resolved("SELECT NULL IS NULL").contains("$is_null(Literal(Null) [INT64]) [BOOL]"));
    assert!(resolved("SELECT (x > 0) IS UNKNOWN FROM t").contains(
        "$is_null($greater(ColumnRef(t.x#1) [INT64], Literal(Int64(0)) [INT64]) [BOOL]) [BOOL]"
    ));
    assert_analysis_error(&[
        "SELECT x IS UNKNOWN FROM t",
        "SELECT arr IS UNKNOWN FROM nested",
        "SELECT 'a' IS NOT UNKNOWN",
    ]);
}

#[test]
fn is_true_requires_bool_operand() {
    assert_analysis_error(&["SELECT x IS TRUE FROM t"]);
    assert!(resolved("SELECT (x > 0) IS TRUE FROM t").contains("$is_true"));
    assert!(resolved("SELECT NULL IS FALSE").contains("$is_false(Literal(Null) [BOOL]) [BOOL]"));
}

#[test]
fn between_lowers_to_a_three_argument_between_builtin() {
    assert!(resolved("SELECT x NOT BETWEEN 1 AND 10 FROM t").contains("$not($between("));
    assert_analysis_error(&["SELECT x BETWEEN 1 AND label FROM t"]);
}

#[test]
fn is_distinct_from_lowers_to_its_own_null_safe_builtins() {
    assert!(resolved("SELECT x IS NOT DISTINCT FROM 0 FROM t").contains("$is_not_distinct_from("));
    assert!(resolved("SELECT x IS DISTINCT FROM NULL FROM t").contains("$is_distinct_from("));
    assert!(resolved("SELECT NULL IS NOT DISTINCT FROM NULL").contains("$is_not_distinct_from("));
    assert_analysis_error(&["SELECT x IS DISTINCT FROM label FROM t"]);
}

#[test]
fn in_list_lowers_to_a_variadic_in_builtin() {
    assert!(resolved("SELECT x NOT IN (1, 2) FROM t").contains("$not($in("));
    assert_analysis_error(&["SELECT x IN (1, label) FROM t"]);
}

#[test]
fn like_lowers_to_a_like_builtin_over_string_operands() {
    assert!(resolved("SELECT label NOT LIKE 'a%' FROM t").contains("$not($like("));
    assert_analysis_error(&["SELECT x LIKE 'a' FROM t"]);
}

#[test]
fn bitwise_operators_lower_to_builtins_returning_the_operand_type() {
    assert!(resolved("SELECT 3 & 5 FROM t").contains("$bitwise_and(Literal(Int64(3))"));
    assert!(resolved("SELECT 3 ^ 5 FROM t").contains("$bitwise_xor("));
    assert!(resolved("SELECT x >> 1 FROM t").contains("$bitwise_right_shift("));

    assert_analysis_error(&["SELECT label & 1 FROM t"]);
    assert_analysis_error(&["SELECT ~label FROM t"]);
    assert_analysis_error(&["SELECT x << label FROM t"]);
}

#[test]
fn searched_case_lowers_to_case_no_value_over_bool_conditions() {
    assert_analysis_error(&["SELECT CASE WHEN x THEN 1 END FROM t"]);
    assert!(
        resolved("SELECT CASE WHEN NULL THEN 1 ELSE 0 END")
            .contains("$case_no_value(Literal(Null) [BOOL]")
    );
    assert!(
        resolved("SELECT CASE WHEN ERROR('x') THEN 1 ELSE 0 END")
            .contains("$case_no_value(Cast(error(Literal(String(\"x\")) [STRING]) [BOOL]) [BOOL]")
    );
}

#[test]
fn value_case_lowers_to_case_with_value_and_supertypes_its_branches() {
    assert!(
        resolved("SELECT CASE x WHEN 1 THEN 1 ELSE 2.5 END AS c FROM t")
            .contains("c := $query.c#3 [FLOAT64]")
    );
    assert_analysis_error(&["SELECT CASE x WHEN 'a' THEN 1 END FROM t"]);
    assert_analysis_error(&["SELECT CASE x WHEN 1 THEN 1 ELSE 'z' END FROM t"]);
}

#[test]
fn an_unwritten_else_is_still_an_argument() {
    assert!(
        resolved("SELECT CASE WHEN true THEN 1 END AS c").contains(
            "$case_no_value(Literal(Bool(true)) [BOOL], Literal(Int64(1)) [INT64], Literal(Null) [INT64]) [INT64]"
        )
    );
    assert!(
        resolved("SELECT CASE 1 WHEN 1 THEN 'a' END AS c").contains(
            "$case_with_value(Literal(Int64(1)) [INT64], Literal(Int64(1)) [INT64], Literal(String(\"a\")) [STRING], Literal(Null) [STRING]) [STRING]"
        )
    );
}

#[test]
fn a_logical_chain_is_one_variadic_call() {
    assert!(resolved("SELECT (1=1) AND (2=2) AND (3=3) AS c").contains(
        "$and($equal(Literal(Int64(1)) [INT64], Literal(Int64(1)) [INT64]) [BOOL], \
             $equal(Literal(Int64(2)) [INT64], Literal(Int64(2)) [INT64]) [BOOL], \
             $equal(Literal(Int64(3)) [INT64], Literal(Int64(3)) [INT64]) [BOOL]) [BOOL]"
    ));
    assert!(
        resolved("SELECT true OR false OR true AS c")
            .contains("$or(Literal(Bool(true)) [BOOL], Literal(Bool(false)) [BOOL], Literal(Bool(true)) [BOOL]) [BOOL]")
    );
    let long = format!("SELECT {} AS c", vec!["true"; 500].join(" AND "));
    assert!(resolved(&long).contains("c := $query.c#1 [BOOL]"));
}

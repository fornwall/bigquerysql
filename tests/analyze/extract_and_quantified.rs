use super::{assert_analysis_messages, err, resolved};
use bigquerysql::Error;

#[test]
fn extract_rejections_are_the_services_own_sentences() {
    assert_analysis_messages(&[
        (
            "SELECT EXTRACT(HOUR FROM DATE '2020-01-01')",
            "EXTRACT from DATE does not support the HOUR date part",
        ),
        (
            "SELECT EXTRACT(DATE FROM DATE '2020-01-01')",
            "EXTRACT from DATE does not support the DATE date part",
        ),
        (
            "SELECT EXTRACT(YEAR FROM DATE '2020-01-01' AT TIME ZONE 'UTC')",
            "EXTRACT from DATE does not support AT TIME ZONE",
        ),
        (
            "SELECT EXTRACT(BOGUS FROM DATE '2020-01-01')",
            "A valid date part name is required but found BOGUS",
        ),
        (
            "SELECT EXTRACT(0 FROM DATE '2020-01-01')",
            "A valid date part name is required",
        ),
        (
            "SELECT EXTRACT(BOGUS FROM TRUE)",
            "EXTRACT does not support arguments of type: BOOL",
        ),
        (
            "SELECT EXTRACT(DAY(MONDAY) FROM DATE '2020-01-01')",
            "Date part arguments are not supported for DAY, but found MONDAY",
        ),
        (
            "SELECT EXTRACT(WEEK(NOSUCHDAY) FROM DATE '2020-01-01')",
            "A valid date part argument for WEEK is required, but found NOSUCHDAY",
        ),
        (
            "SELECT EXTRACT(WEEK(1) FROM DATE '2020-01-01')",
            "Found invalid date part argument syntax in argument of WEEK",
        ),
        (
            "SELECT EXTRACT(WEEK(MONDAY, TUESDAY) FROM DATE '2020-01-01')",
            "Found invalid date part argument function call syntax for WEEK()",
        ),
        (
            "SELECT EXTRACT(a.b FROM DATE '2020-01-01')",
            "A valid date part name is required but found a.b",
        ),
        (
            "SELECT EXTRACT(a.b(c) FROM DATE '2020-01-01')",
            "A valid date part name is required, but found a.b",
        ),
    ]);
}

#[test]
fn extract_lists_its_five_overloads() {
    let Error::Analysis { message, .. } = err("SELECT EXTRACT(YEAR FROM 5)") else {
        panic!("expected an analysis error");
    };
    assert_eq!(
        message,
        "\
No matching signature for function EXTRACT for argument types: DATE_TIME_PART FROM INT64
  Signature: EXTRACT(DATE_TIME_PART FROM DATE)
    Argument 1: Unable to coerce type INT64 to expected type DATE
  Signature: EXTRACT(DATE_TIME_PART FROM TIMESTAMP [AT TIME ZONE STRING])
    Argument 1: Unable to coerce type INT64 to expected type TIMESTAMP
  Signature: EXTRACT(DATE_TIME_PART FROM DATETIME)
    Argument 1: Unable to coerce type INT64 to expected type DATETIME
  Signature: EXTRACT(DATE_TIME_PART FROM TIME)
    Argument 1: Unable to coerce type INT64 to expected type TIME
  Signature: EXTRACT(DATE_TIME_PART FROM INTERVAL)
    Argument 1: Unable to coerce type INT64 to expected type INTERVAL"
    );
}

#[test]
fn quantified_like_lowers_to_one_of_its_eight_builtins() {
    for (sql, call) in [
        (
            "SELECT 'a' LIKE ANY ('a', 'b')",
            "$like_any(Literal(String(\"a\")) [STRING], Literal(String(\"a\")) [STRING], \
             Literal(String(\"b\")) [STRING]) [BOOL]",
        ),
        (
            "SELECT 'a' LIKE SOME ('a')",
            "$like_any(Literal(String(\"a\")) [STRING], Literal(String(\"a\")) [STRING]) [BOOL]",
        ),
        (
            "SELECT 'a' LIKE ALL ('a')",
            "$like_all(Literal(String(\"a\")) [STRING], Literal(String(\"a\")) [STRING]) [BOOL]",
        ),
        (
            "SELECT 'a' NOT LIKE ANY ('a')",
            "$not_like_any(Literal(String(\"a\")) [STRING], Literal(String(\"a\")) [STRING]) [BOOL]",
        ),
        (
            "SELECT 'a' NOT LIKE ALL ('a')",
            "$not_like_all(Literal(String(\"a\")) [STRING], Literal(String(\"a\")) [STRING]) [BOOL]",
        ),
        (
            "SELECT 'a' LIKE ANY UNNEST(['a'])",
            "$like_any_array(Literal(String(\"a\")) [STRING], \
             Literal(Array([String(\"a\")])) [ARRAY<STRING>]) [BOOL]",
        ),
        (
            "SELECT b'a' NOT LIKE ALL UNNEST([b'a'])",
            "$not_like_all_array(Literal(Bytes([97])) [BYTES], \
             Literal(Array([Bytes([97])])) [ARRAY<BYTES>]) [BOOL]",
        ),
    ] {
        assert!(resolved(sql).contains(call), "{sql}\n{}", resolved(sql));
    }
}

#[test]
fn quantified_rejections_are_the_services_own_sentences() {
    assert_analysis_messages(&[
        (
            "SELECT 1 = ANY (1, 2)",
            "Quantified comparisons (= ANY) are not supported",
        ),
        (
            "SELECT 1 <> SOME (1)",
            "Quantified comparisons (<> SOME) are not supported",
        ),
        (
            "SELECT 1 >= ALL (SELECT 1)",
            "Quantified comparisons (>= ALL) are not supported",
        ),
        (
            "SELECT 'a' LIKE ANY (SELECT 'a')",
            "The LIKE ANY|SOME|ALL operator does not support subquery expression as patterns. \
             Patterns must be string or bytes; did you mean LIKE ANY (pattern1, pattern2, ...)?",
        ),
        (
            "SELECT 'a' LIKE SOME (SELECT 'a')",
            "The LIKE ANY|SOME|ALL operator does not support subquery expression as patterns. \
             Patterns must be string or bytes; did you mean LIKE SOME (pattern1, pattern2, ...)?",
        ),
        (
            "SELECT 'a' LIKE ANY UNNEST('x')",
            "Second argument of LIKE ANY|SOME|ALL UNNEST must be an array but was literal STRING",
        ),
        (
            "SELECT 'a' LIKE ANY UNNEST(['a'], ['b'])",
            "UNNEST expression used with LIKE ANY does not allow multiple arguments",
        ),
        (
            "SELECT 'a' LIKE ALL UNNEST(['a'], mode => 'STRICT')",
            "UNNEST expression used with LIKE ALL does not allow named arguments",
        ),
    ]);
}

#[test]
fn quantified_like_mismatches_name_the_value_against_the_pattern_types() {
    assert_analysis_messages(&[
        (
            "SELECT 'a' LIKE ANY (1, 2)",
            "No matching signature for operator LIKE ANY|SOME for argument types literal STRING \
             and {INT64}",
        ),
        (
            "SELECT 'a' LIKE SOME (b'a')",
            "No matching signature for operator LIKE ANY|SOME for argument types literal STRING \
             and {BYTES}. STRING and BYTES are different types that are not directly comparable. \
             To write a BYTES literal, use a b-prefixed literal such as b'bytes value'",
        ),
        (
            "SELECT 'a' LIKE ALL (1, 2)",
            "No matching signature for operator LIKE ALL for argument types literal STRING and \
             {INT64}",
        ),
        (
            "SELECT 'a' NOT LIKE ALL (1)",
            "No matching signature for operator NOT LIKE ALL for argument types literal STRING and \
             {INT64}",
        ),
        (
            "SELECT 'a' LIKE ANY UNNEST([1, 2])",
            "No matching signature for operator LIKE ANY|SOME UNNEST for argument types: STRING, \
             ARRAY<INT64>",
        ),
        (
            "SELECT 'a' LIKE ALL UNNEST([1, 2])",
            "No matching signature for operator LIKE ALL UNNEST for argument types: STRING, \
             ARRAY<INT64>",
        ),
    ]);
}

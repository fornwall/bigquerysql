use super::{assert_messages, assert_upstream_replies, resolved};

#[test]
fn extract_rejects_invalid_date_parts() {
    assert_messages(&[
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
    let listing = |ty: &str| {
        format!(
            "No matching signature for function EXTRACT for argument types: DATE_TIME_PART FROM \
             {ty}\n  \
             Signature: EXTRACT(DATE_TIME_PART FROM DATE)\n    \
             Argument 1: Unable to coerce type {ty} to expected type DATE\n  \
             Signature: EXTRACT(DATE_TIME_PART FROM TIMESTAMP [AT TIME ZONE STRING])\n    \
             Argument 1: Unable to coerce type {ty} to expected type TIMESTAMP\n  \
             Signature: EXTRACT(DATE_TIME_PART FROM DATETIME)\n    \
             Argument 1: Unable to coerce type {ty} to expected type DATETIME\n  \
             Signature: EXTRACT(DATE_TIME_PART FROM TIME)\n    \
             Argument 1: Unable to coerce type {ty} to expected type TIME\n  \
             Signature: EXTRACT(DATE_TIME_PART FROM INTERVAL)\n    \
             Argument 1: Unable to coerce type {ty} to expected type INTERVAL"
        )
    };
    assert_messages(&[
        ("SELECT EXTRACT(YEAR FROM 5)", listing("INT64").as_str()),
        // Only a literal STRING meets the literal constraint; a cast one lists the overloads.
        (
            "SELECT EXTRACT(YEAR FROM CAST('2020-01-01' AS STRING))",
            listing("STRING").as_str(),
        ),
    ]);
    assert_upstream_replies(&[(
        "SELECT EXTRACT(YEAR FROM 'abc')",
        "ERROR: EXTRACT does not support literal STRING arguments [at 1:8]",
    )]);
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
        let dump = resolved(sql);
        assert!(dump.contains(call), "for `{sql}`:\n{dump}");
    }
}

#[test]
fn quantified_comparisons_and_like_subqueries_are_rejected() {
    assert_messages(&[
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
fn quantified_like_mismatches_name_the_pattern_types() {
    assert_messages(&[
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

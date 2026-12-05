use super::{
    ACCEPTED_OUTRIGHT, assert_service_replies, assert_service_replies_with_evidence, resolved,
};

#[test]
fn only_date_datetime_and_timestamp_are_range_elements() {
    #[rustfmt::skip]
    assert_service_replies(&[
        (
            "SELECT RANGE<INT64> '[1, 2)'",
            "Unsupported type: RANGE<INT64> is not supported at [1:14]",
        ),
        (
            "SELECT RANGE<STRING> '[a, b)'",
            "Unsupported type: RANGE<STRING> is not supported at [1:14]",
        ),
        (
            "SELECT RANGE<RANGE<DATE>> '[a, b)'",
            "Unsupported type: RANGE<RANGE<DATE>> is not supported at [1:14]",
        ),
        (
            "SELECT CAST('x' AS RANGE<INT64>)",
            "Unsupported type: RANGE<INT64> is not supported at [1:26]",
        ),
        (
            "SELECT CAST(NULL AS ARRAY<RANGE<INT64>>)",
            "Unsupported type: RANGE<INT64> is not supported at [1:33]",
        ),
        (
            "SELECT CAST(NULL AS STRUCT<r RANGE<INT64>>)",
            "Unsupported type: RANGE<INT64> is not supported at [1:36]",
        ),
        ("SELECT CAST(NULL AS RANGE<date>)", ACCEPTED_OUTRIGHT),
        ("SELECT CAST(NULL AS ARRAY<RANGE<DATE>>)", ACCEPTED_OUTRIGHT),
        ("SELECT RANGE<date> '[2020-01-01, 2020-02-01)'", ACCEPTED_OUTRIGHT),
        ("SELECT RANGE < DATE > '[2020-01-01, 2020-02-01)'", ACCEPTED_OUTRIGHT),
    ]);
}

#[test]
fn a_range_literal_carries_the_element_kind_and_both_endpoints() {
    for (sql, dumped) in [
        (
            "SELECT RANGE<DATE> '[UNBOUNDED, 2020-02-01)' AS r",
            "RANGE<DATE> \"[UNBOUNDED, 2020-02-01)\"",
        ),
        (
            "SELECT RANGE<DATE> '[unbounded, NULL)' AS r",
            "RANGE<DATE> \"[UNBOUNDED, UNBOUNDED)\"",
        ),
        (
            "SELECT RANGE<DATETIME> '[2020-01-01 12:34:56.789, UNBOUNDED)' AS r",
            "RANGE<DATETIME> \"[2020-01-01 12:34:56.789, UNBOUNDED)\"",
        ),
        (
            "SELECT RANGE<DATETIME> '[2020-01-01, 2020-02-01)' AS r",
            "RANGE<DATETIME> \"[2020-01-01 00:00:00, 2020-02-01 00:00:00)\"",
        ),
        (
            "SELECT RANGE<TIMESTAMP> '[2020-01-01 00:00:00+00, UNBOUNDED)' AS r",
            "RANGE<TIMESTAMP> \"[2020-01-01 00:00:00+00, UNBOUNDED)\"",
        ),
    ] {
        assert!(
            resolved(sql).contains(&format!("Literal(Range({dumped}), has_explicit_type)")),
            "{sql}\n{}",
            resolved(sql)
        );
    }
}

#[test]
fn a_range_literals_body_is_bracketed_and_divided_by_a_comma_and_one_space() {
    assert_service_replies_with_evidence(
        &[
            (
                "SELECT RANGE<DATE> '[2020-01-01,2020-02-01)'",
                "Invalid RANGE literal value: Failed to parse range: range must be formatted exactly \
             as [START, END) with two parts, START and END, divided with \", \" at [1:8]",
            ),
            (
                "SELECT RANGE<DATE> '[2020-01-01, 2020-02-01]'",
                "Invalid RANGE literal value: Failed to parse range: range must be formatted exactly \
             as [START, END) (found [2020-01-01, 2020-02-01]) at [1:8]",
            ),
            (
                "SELECT RANGE<DATE> '(2020-01-01, 2020-02-01)'",
                "Invalid RANGE literal value: Failed to parse range: range must be formatted exactly \
             as [START, END) (found (2020-01-01, 2020-02-01)) at [1:8]",
            ),
            (
                "SELECT RANGE<DATE> ' [ 2020-01-01 ,  2020-02-01 ) '",
                "Invalid RANGE literal value: Failed to parse range: range must be formatted exactly \
             as [START, END) (found  [ 2020-01-01 ,  2020-02-01 ) ) at [1:8]",
            ),
            (
                "SELECT RANGE<DATE> ''",
                "Invalid RANGE literal value: Failed to parse range: range must be formatted exactly \
             as [START, END) (found ) at [1:8]",
            ),
            (
                "SELECT RANGE<DATE> '[2020-01-01, 2020-02-01'",
                "Invalid RANGE literal value: Failed to parse range: range must be formatted exactly \
             as [START, END) (found [2020-01-01, 2020-02-01) at [1:8]",
            ),
            (
                "SELECT RANGE<DATE> '[2020-01-01, 2020-02-01) '",
                "Invalid RANGE literal value: Failed to parse range: range must be formatted exactly \
             as [START, END) (found [2020-01-01, 2020-02-01) ) at [1:8]",
            ),
            (
                "SELECT RANGE<DATE> '[2020-01-01, 2020-02-01, 2020-03-01)'",
                "Invalid RANGE literal value: Failed to parse range: range must be formatted exactly \
             as [START, END) with two parts, START and END, divided with \", \" at [1:8]",
            ),
            (
                "SELECT RANGE<DATE> '[2020-01-01 ,2020-02-01)'",
                "Invalid RANGE literal value: Failed to parse range: range must be formatted exactly \
             as [START, END) with two parts, START and END, divided with \", \" at [1:8]",
            ),
            (
                "SELECT RANGE<DATE> '[ 2020-01-01, 2020-02-01)'",
                "Invalid RANGE literal value: Failed to parse range: range must be formatted exactly \
             as [START, END) with START having no leading or trailing spaces, but found: \
             \" 2020-01-01\" at [1:8]",
            ),
            (
                "SELECT RANGE<DATE> '[2020-01-01 , 2020-02-01)'",
                "Invalid RANGE literal value: Failed to parse range: range must be formatted exactly \
             as [START, END) with START having no leading or trailing spaces, but found: \
             \"2020-01-01 \" at [1:8]",
            ),
            (
                "SELECT RANGE<DATE> '[UNBOUNDED , 2020-02-01)'",
                "Invalid RANGE literal value: Failed to parse range: range must be formatted exactly \
             as [START, END) with START having no leading or trailing spaces, but found: \
             \"UNBOUNDED \" at [1:8]",
            ),
            (
                "SELECT RANGE<DATE> '[2020-01-01,  2020-02-01)'",
                "Invalid RANGE literal value: Failed to parse range: range must be formatted exactly \
             as [START, END) with END having no leading or trailing spaces, but found: \
             \"  2020-02-01\" at [1:8]",
            ),
            (
                "SELECT RANGE<DATE> '[2020-01-01, 2020-02-01 )'",
                "Invalid RANGE literal value: Failed to parse range: range must be formatted exactly \
             as [START, END) with END having no leading or trailing spaces, but found: \
             \" 2020-02-01 \" at [1:8]",
            ),
        ],
        "dry runs, bigquerytest-503519, 2026-08-24. The three sentences are separate branches of \
         the service's own grammar: spaces outside the brackets take the `(found ...)` arm, a \
         separator that is not exactly \", \" takes the two-parts arm, and a space inside one \
         endpoint takes the START/END arm naming that endpoint",
    );
}

#[test]
fn a_range_literals_endpoints_are_read_by_the_element_types_decoder() {
    #[rustfmt::skip]
    assert_service_replies_with_evidence(
        &[
            (
                "SELECT RANGE<DATE> '[bogus, 2020-01-01)'",
                "Invalid RANGE literal value: Invalid date: 'bogus' at [1:8]",
            ),
            (
                "SELECT RANGE<DATE> '[2020-13-01, 2020-02-01)'",
                "Invalid RANGE literal value: Invalid date: '2020-13-01' at [1:8]",
            ),
            (
                "SELECT RANGE<DATE> '[10000-01-01, UNBOUNDED)'",
                "Invalid RANGE literal value: Invalid date: '10000-01-01' at [1:8]",
            ),
            (
                "SELECT RANGE<DATE> '[2020-01-01 00:00:00, 2020-02-01)'",
                "Invalid RANGE literal value: Invalid date: '2020-01-01 00:00:00' at [1:8]",
            ),
            (
                "SELECT RANGE<DATE> '[, 2020-02-01)'",
                "Invalid RANGE literal value: Invalid date: '' at [1:8]",
            ),
            (
                "SELECT RANGE<DATE> '[2020-01-01, )'",
                "Invalid RANGE literal value: Invalid date: '' at [1:8]",
            ),
            (
                "SELECT RANGE<DATETIME> '[bogus, 2020-02-01)'",
                "Invalid RANGE literal value: Invalid datetime string \"bogus\" at [1:8]",
            ),
            (
                "SELECT RANGE<TIMESTAMP> '[bogus, 2020-02-01)'",
                "Invalid RANGE literal value: Invalid timestamp: 'bogus' at [1:8]",
            ),
            ("SELECT RANGE<DATE> '[9999-12-31, UNBOUNDED)'", ACCEPTED_OUTRIGHT),
            ("SELECT RANGE<DATE> '[Null, 2020-02-01)'", ACCEPTED_OUTRIGHT),
            (
                "SELECT RANGE<TIMESTAMP> '[2020-01-01 00:00:00, 2020-02-01 00:00:00)'",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "SELECT RANGE<TIMESTAMP> '[2020-01-01 00:00:00+05, 2020-01-01 00:00:00+00)'",
                ACCEPTED_OUTRIGHT,
            ),
        ],
        "dry runs, bigquerytest-503519, 2026-08-24: each endpoint is handed to the element type's \
         own decoder, so the sentence under the `Invalid RANGE literal value: ` prefix is that \
         type's scalar-literal sentence, spelled differently for each of the three",
    );
}

#[test]
fn a_range_literals_start_must_be_smaller_than_its_end() {
    assert_service_replies(&[
        (
            "SELECT RANGE<DATE> '[2020-02-01, 2020-01-01)'",
            "Invalid RANGE literal value: Range start element must be smaller than range end \
             element at [1:8]",
        ),
        (
            "SELECT RANGE<DATE> '[2020-01-01, 2020-01-01)'",
            "Invalid RANGE literal value: Range start element must be smaller than range end \
             element at [1:8]",
        ),
        (
            "SELECT RANGE<DATETIME> '[2020-01-01 00:00:00.000001, 2020-01-01 00:00:00.000001)'",
            "Invalid RANGE literal value: Range start element must be smaller than range end \
             element at [1:8]",
        ),
        (
            "SELECT RANGE<DATE> '[UNBOUNDED, UNBOUNDED)'",
            ACCEPTED_OUTRIGHT,
        ),
    ]);
}

#[test]
fn a_range_casts_to_and_from_a_string_but_never_to_another_element_type() {
    #[rustfmt::skip]
    assert_service_replies(&[
        (
            "SELECT CAST(RANGE<DATE> '[2020-01-01, 2020-02-01)' AS RANGE<DATETIME>)",
            "Invalid cast from RANGE<DATE> to RANGE<DATETIME> at [1:13]",
        ),
        ("SELECT CAST(RANGE<DATE> '[2020-01-01, 2020-02-01)' AS RANGE<DATE>)", ACCEPTED_OUTRIGHT),
        ("SELECT CAST(RANGE<DATE> '[2020-01-01, 2020-02-01)' AS STRING)", ACCEPTED_OUTRIGHT),
        ("SELECT CAST(CAST(NULL AS STRING) AS RANGE<DATE>)", ACCEPTED_OUTRIGHT),
    ]);
    assert!(
        resolved("SELECT CAST(RANGE<DATE> '[2020-01-01, 2020-02-01)' AS STRING) AS s")
            .contains("Literal(String(\"[2020-01-01, 2020-02-01)\"), has_explicit_type) [STRING]"),
    );
    assert!(
        resolved("SELECT CAST('[2020-01-01, 2020-02-01)' AS RANGE<DATE>) AS r").contains(
            "Literal(Range(RANGE<DATE> \"[2020-01-01, 2020-02-01)\"), has_explicit_type) \
             [RANGE<DATE>]"
        ),
    );
    let unfolded = resolved("SELECT CAST('bogus' AS RANGE<DATE>) AS r");
    assert!(
        unfolded.contains("Cast(Literal(String(\"bogus\")) [STRING]) [RANGE<DATE>]"),
        "an unparseable body is a runtime failure, not an analysis one, so the cast survives \
         unfolded:\n{unfolded}",
    );
}

#[test]
fn two_range_types_have_a_supertype_only_when_their_elements_match() {
    assert_service_replies(&[
        (
            "SELECT IF(TRUE, RANGE<DATE> '[2020-01-01, 2020-02-01)', \
             RANGE<DATETIME> '[2020-01-01, 2020-02-01)')",
            "No matching signature for function IF\n  Argument types: BOOL, RANGE<DATE>, \
             RANGE<DATETIME>\n  Signature: IF(BOOL, T1, T1)\n    Unable to find common supertype \
             for templated argument <T1>\n      Input types for <T1>: {RANGE<DATE>, \
             RANGE<DATETIME>} at [1:8]",
        ),
        (
            "SELECT [RANGE<DATE> '[2020-01-01, 2020-02-01)', \
             RANGE<DATETIME> '[2020-01-01, 2020-02-01)']",
            "Array elements of types {RANGE<DATE>, RANGE<DATETIME>} do not have a common \
             supertype at [1:8]",
        ),
        (
            "SELECT RANGE<DATE> '[2020-01-01, 2020-02-01)' UNION ALL \
             SELECT RANGE<DATETIME> '[2020-01-01, 2020-02-01)'",
            "Column 1 in UNION ALL has incompatible types: RANGE<DATE>, RANGE<DATETIME> at [1:57]",
        ),
        (
            "SELECT RANGE<DATE> '[2020-01-01, 2020-02-01)' UNION ALL \
             SELECT RANGE<DATE> '[2021-01-01, 2021-02-01)'",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT [RANGE<DATE> '[2020-01-01, 2020-02-01)']",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT IF(TRUE, RANGE<DATE> '[2020-01-01, 2020-02-01)', NULL)",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT RANGE<DATE> '[2020-01-01, 2020-02-01)' \
             = RANGE<DATE> '[2020-01-01, 2020-03-01)'",
            ACCEPTED_OUTRIGHT,
        ),
    ]);
}

#[test]
fn a_range_never_coerces_to_a_string_argument() {
    assert_service_replies(&[
        (
            "SELECT LOWER(RANGE<DATE> '[2020-01-01, 2020-02-01)')",
            "No matching signature for function LOWER\n  Argument types: RANGE<DATE>\n  \
             Signature: LOWER(STRING)\n    Argument 1: Unable to coerce type RANGE<DATE> to \
             expected type STRING\n  Signature: LOWER(BYTES)\n    Argument 1: Unable to coerce \
             type RANGE<DATE> to expected type BYTES at [1:8]",
        ),
        (
            "SELECT CONCAT(RANGE<DATE> '[2020-01-01, 2020-02-01)', 'x')",
            "No matching signature for function CONCAT\n  Argument types: RANGE<DATE>, STRING\n  \
             Signature: CONCAT(STRING, [STRING, ...])\n    Argument 1: Unable to coerce type \
             RANGE<DATE> to expected type STRING\n  Signature: CONCAT(BYTES, [BYTES, ...])\n    \
             Argument 1: Unable to coerce type RANGE<DATE> to expected type BYTES at [1:8]",
        ),
    ]);
}

#[test]
fn a_range_column_schema_resolves_wherever_a_column_type_is_written() {
    assert_service_replies_with_evidence(
        &[
            (
                "CREATE TABLE sq_scratch.rng_probe (r RANGE<INT64>)",
                "Unsupported type: RANGE<INT64> is not supported at [1:38]",
            ),
            (
                "CREATE TABLE sq_scratch.rng_probe (r RANGE<DATE> NOT NULL, a ARRAY<RANGE<DATE>>, \
                 s STRUCT<r RANGE<DATE>>, d RANGE<DATE> DEFAULT RANGE<DATE> \
                 '[2020-01-01, 2020-02-01)')",
                ACCEPTED_OUTRIGHT,
            ),
        ],
        "dry run, bigquerytest-503519, 2026-08-24. [1:38] is the column's `RANGE` token, where \
         `only_date_datetime_and_timestamp_are_range_elements` measures the element type's own \
         position for the same sentence in an expression or a CAST. The two positions genuinely \
         differ; this is not an inconsistency to iron out",
    );
    let created = resolved("CREATE TABLE sq_scratch.t (r RANGE<DATE>)");
    assert!(
        created.contains("ColumnDefinition r [RANGE<DATE>] := sq_scratch.t.r#1"),
        "{created}"
    );
}

#[test]
fn a_range_compares_groups_and_orders() {
    const R: &str = "RANGE<DATE> '[2020-01-01, 2020-02-01)'";
    let over_one_row = |select: &str| format!("{select} FROM (SELECT {R} AS r)");
    let cases: Vec<(String, &str)> = vec![
        (format!("SELECT {R} < {R}"), ACCEPTED_OUTRIGHT),
        (format!("SELECT {R} IN ({R})"), ACCEPTED_OUTRIGHT),
        (
            format!("SELECT {R} IS DISTINCT FROM NULL"),
            ACCEPTED_OUTRIGHT,
        ),
        (format!("SELECT GREATEST({R}, {R})"), ACCEPTED_OUTRIGHT),
        (format!("SELECT COALESCE({R}, NULL)"), ACCEPTED_OUTRIGHT),
        (
            format!("{} GROUP BY r", over_one_row("SELECT r")),
            ACCEPTED_OUTRIGHT,
        ),
        (
            format!("{} ORDER BY r", over_one_row("SELECT r")),
            ACCEPTED_OUTRIGHT,
        ),
        (over_one_row("SELECT DISTINCT r"), ACCEPTED_OUTRIGHT),
        (over_one_row("SELECT COUNT(DISTINCT r)"), ACCEPTED_OUTRIGHT),
        (
            over_one_row("SELECT MIN(r), MAX(r), ANY_VALUE(r), ARRAY_AGG(r)"),
            ACCEPTED_OUTRIGHT,
        ),
    ];
    assert_service_replies(&cases);
}

#[test]
fn a_range_pivot_value_has_no_implicit_alias() {
    assert_service_replies(&[(
        "SELECT * FROM (SELECT 1 AS v, RANGE<DATE> '[2020-01-01, 2020-02-01)' AS r) \
         PIVOT (SUM(v) FOR r IN (RANGE<DATE> '[2020-01-01, 2020-02-01)'))",
        "PIVOT values of type RANGE<DATE> must specify an alias at [1:100]",
    )]);
}

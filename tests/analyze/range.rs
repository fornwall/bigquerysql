use super::{ACCEPTED_OUTRIGHT, assert_service_replies, resolved};

const DATE_RANGE: &str = "RANGE<DATE> '[2020-01-01, 2020-02-01)'";
const LATER_DATE_RANGE: &str = "RANGE<DATE> '[2020-01-15, 2020-03-01)'";
const DATETIME_RANGE: &str = "RANGE<DATETIME> '[2020-01-01 00:00:00, 2020-02-01 00:00:00)'";
const TIMESTAMP_RANGE: &str = "RANGE<TIMESTAMP> '[2020-01-01 00:00:00+00, 2020-02-01 00:00:00+00)'";

const LITERAL_NULL_IN_A_RANGE_SLOT: &str = "A literal NULL argument cannot be accepted in place of RANGE. Add a CAST to specify the \
     type like CAST(NULL AS RANGE<DATE>). Range supports DATE, DATETIME, and TIMESTAMP at [1:8]";

#[track_caller]
fn result_type(sql: &str) -> String {
    let dump = resolved(&format!("SELECT {sql} AS v"));
    let line = dump
        .lines()
        .find(|line| line.trim_start().starts_with("v := "))
        .unwrap_or_else(|| panic!("no output column in\n{dump}"));
    let (_, ty) = line
        .rsplit_once(" [")
        .unwrap_or_else(|| panic!("no bracketed type in `{line}`"));
    ty.trim_end_matches(']').to_string()
}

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
fn range_literal_dumps_its_element_type_and_endpoints() {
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
fn range_literal_body_is_bracketed_and_split_by_comma_space() {
    assert_service_replies(&[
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
    ]);
}

#[test]
fn range_literal_endpoints_use_the_element_type_decoder() {
    #[rustfmt::skip]
    assert_service_replies(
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
    );
}

#[test]
fn range_literal_start_must_precede_its_end() {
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
fn range_casts_only_to_itself_and_to_string() {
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
        "an unparseable body stays a runtime cast:\n{unfolded}",
    );
}

#[test]
fn range_supertype_requires_matching_elements() {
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
fn range_never_coerces_to_a_string_argument() {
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
fn range_column_types_resolve_in_table_schemas() {
    // A column reports its `RANGE` token; an expression or CAST reports the element type.
    assert_service_replies(&[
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
    ]);
    let created = resolved("CREATE TABLE sq_scratch.t (r RANGE<DATE>)");
    assert!(
        created.contains("ColumnDefinition r [RANGE<DATE>] := sq_scratch.t.r#1"),
        "{created}"
    );
}

#[test]
fn range_compares_groups_and_orders() {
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
fn range_pivot_value_has_no_implicit_alias() {
    assert_service_replies(&[(
        "SELECT * FROM (SELECT 1 AS v, RANGE<DATE> '[2020-01-01, 2020-02-01)' AS r) \
         PIVOT (SUM(v) FOR r IN (RANGE<DATE> '[2020-01-01, 2020-02-01)'))",
        "PIVOT values of type RANGE<DATE> must specify an alias at [1:100]",
    )]);
}

#[test]
fn range_constructor_checks_arity_typedness_sameness_domain() {
    // RANGE() is not signature-resolved; `RANGE(NULL, NULL)` places typedness before sameness.
    #[rustfmt::skip]
    assert_service_replies(
        &[
            ("SELECT RANGE()", "RANGE() must take exactly two arguments at [1:8]"),
            ("SELECT RANGE(DATE '2020-01-01')", "RANGE() must take exactly two arguments at [1:8]"),
            (
                "SELECT RANGE(DATE '2020-01-01', DATE '2020-02-01', DATE '2020-03-01')",
                "RANGE() must take exactly two arguments at [1:8]",
            ),
            ("SELECT RANGE(NULL, NULL, NULL)", "RANGE() must take exactly two arguments at [1:8]"),
            (
                "SELECT RANGE(NULL, NULL)",
                "at least one of RANGE() arguments must be typed at [1:8]",
            ),
            (
                "SELECT RANGE(DATE '2020-01-01', DATETIME '2020-02-01 00:00:00')",
                "RANGE() arguments must be of the same type at [1:8]",
            ),
            (
                "SELECT RANGE(DATE '2020-01-01', 1)",
                "RANGE() arguments must be of the same type at [1:8]",
            ),
            ("SELECT RANGE(1, 'a')", "RANGE() arguments must be of the same type at [1:8]"),
            (
                "SELECT RANGE('2020-01-01', '2020-02-01')",
                "STRING is not supported by RANGE() at [1:8]",
            ),
            ("SELECT RANGE(1, 2)", "INT64 is not supported by RANGE() at [1:8]"),
            (
                "SELECT RANGE(TIME '12:00:00', TIME '13:00:00')",
                "TIME is not supported by RANGE() at [1:8]",
            ),
            ("SELECT RANGE([], [])", "[] is not supported by RANGE() at [1:8]"),
            (
                "SELECT RANGE(RANGE<DATE> '[2020-01-01, 2020-02-01)', \
             RANGE<DATE> '[2020-01-01, 2020-02-01)')",
                "RANGE<DATE> is not supported by RANGE() at [1:8]",
            ),
        ],
    );
}

#[test]
fn range_constructor_takes_null_and_unordered_endpoints() {
    #[rustfmt::skip]
    assert_service_replies(&[
        ("SELECT RANGE(NULL, DATE '2020-02-01')", ACCEPTED_OUTRIGHT),
        ("SELECT RANGE(DATE '2020-01-01', NULL)", ACCEPTED_OUTRIGHT),
        ("SELECT RANGE(CAST(NULL AS DATE), CAST(NULL AS DATE))", ACCEPTED_OUTRIGHT),
        ("SELECT RANGE(DATE '2020-02-01', DATE '2020-01-01')", ACCEPTED_OUTRIGHT),
        ("SELECT RANGE(DATE '2020-01-01', DATE '2020-01-01')", ACCEPTED_OUTRIGHT),
    ]);
}

#[test]
fn range_constructor_returns_a_range_of_its_endpoint_type() {
    for (endpoints, ty) in [
        ("DATE '2020-01-01', DATE '2020-02-01'", "RANGE<DATE>"),
        ("NULL, DATE '2020-02-01'", "RANGE<DATE>"),
        (
            "DATETIME '2020-01-01 00:00:00', DATETIME '2020-02-01 00:00:00'",
            "RANGE<DATETIME>",
        ),
        (
            "TIMESTAMP '2020-01-01 00:00:00+00', TIMESTAMP '2020-02-01 00:00:00+00'",
            "RANGE<TIMESTAMP>",
        ),
    ] {
        assert_eq!(result_type(&format!("RANGE({endpoints})")), ty);
    }
}

#[test]
fn range_start_and_end_return_the_element_type() {
    for (range, element) in [
        (DATE_RANGE, "DATE"),
        (DATETIME_RANGE, "DATETIME"),
        (TIMESTAMP_RANGE, "TIMESTAMP"),
        ("CAST(NULL AS RANGE<DATE>)", "DATE"),
    ] {
        assert_eq!(result_type(&format!("RANGE_START({range})")), element);
        assert_eq!(result_type(&format!("RANGE_END({range})")), element);
    }
    assert_service_replies(&[
        (
            "SELECT RANGE_START()",
            "No matching signature for function RANGE_START with no arguments\n  Signature: \
             RANGE_START(RANGE)\n    Signature requires at least 1 argument, found 0 arguments \
             at [1:8]",
        ),
        (
            "SELECT RANGE_START(RANGE<DATE> '[2020-01-01, 2020-02-01)', 1)",
            "No matching signature for function RANGE_START\n  Argument types: RANGE<DATE>, \
             INT64\n  Signature: RANGE_START(RANGE)\n    Signature accepts at most 1 argument, \
             found 2 arguments at [1:8]",
        ),
        (
            "SELECT RANGE_START(DATE '2020-01-01')",
            "No matching signature for function RANGE_START\n  Argument types: DATE\n  \
             Signature: RANGE_START(RANGE)\n    Argument 1: expected range type but found DATE \
             at [1:8]",
        ),
        (
            "SELECT RANGE_START(1)",
            "No matching signature for function RANGE_START\n  Argument types: INT64\n  \
             Signature: RANGE_START(RANGE)\n    Argument 1: expected range type but found INT64 \
             at [1:8]",
        ),
        (
            "SELECT RANGE_START([])",
            "No matching signature for function RANGE_START\n  Argument types: []\n  Signature: \
             RANGE_START(RANGE)\n    Unexpected untyped empty array for argument type \
             <range<T>> at [1:8]",
        ),
        (
            "SELECT RANGE_END(DATE '2020-01-01')",
            "No matching signature for function RANGE_END\n  Argument types: DATE\n  Signature: \
             RANGE_END(RANGE)\n    Argument 1: expected range type but found DATE at [1:8]",
        ),
    ]);
}

#[test]
fn range_contains_lists_range_before_element_signature() {
    assert_service_replies(&[
        (
            format!("SELECT RANGE_CONTAINS({DATE_RANGE}, DATE '2020-01-15')"),
            ACCEPTED_OUTRIGHT,
        ),
        (
            format!("SELECT RANGE_CONTAINS({DATE_RANGE}, {LATER_DATE_RANGE})"),
            ACCEPTED_OUTRIGHT,
        ),
        (
            format!("SELECT RANGE_CONTAINS({DATETIME_RANGE}, DATE '2020-01-15')"),
            ACCEPTED_OUTRIGHT,
        ),
        (
            format!("SELECT RANGE_CONTAINS({DATE_RANGE})"),
            "No matching signature for function RANGE_CONTAINS\n  Argument types: RANGE<DATE>\n  \
             Signature: RANGE_CONTAINS(RANGE, RANGE)\n    Signature requires at least 2 \
             arguments, found 1 argument\n  Signature: RANGE_CONTAINS(RANGE, T1)\n    Signature \
             requires at least 2 arguments, found 1 argument at [1:8]",
        ),
        (
            format!("SELECT RANGE_CONTAINS({DATE_RANGE}, 5)"),
            "No matching signature for function RANGE_CONTAINS\n  Argument types: RANGE<DATE>, \
             INT64\n  Signature: RANGE_CONTAINS(RANGE, RANGE)\n    Argument 2: expected range \
             type but found INT64\n  Signature: RANGE_CONTAINS(RANGE, T1)\n    Unable to find \
             common supertype for templated argument <T1>\n      Input types for <T1>: {INT64, \
             DATE} at [1:8]",
        ),
        (
            "SELECT RANGE_CONTAINS(DATE '2020-01-01', DATE '2020-01-01')".to_string(),
            "No matching signature for function RANGE_CONTAINS\n  Argument types: DATE, DATE\n  \
             Signature: RANGE_CONTAINS(RANGE, RANGE)\n    Argument 1: expected range type but \
             found DATE\n  Signature: RANGE_CONTAINS(RANGE, T1)\n    Argument 1: expected range \
             type but found DATE at [1:8]",
        ),
    ]);
    assert_eq!(
        result_type(&format!("RANGE_CONTAINS({DATE_RANGE}, DATE '2020-01-15')")),
        "BOOL"
    );
}

#[test]
fn range_overlaps_and_intersect_take_two_like_ranges() {
    assert_service_replies(&[
        (
            format!("SELECT RANGE_OVERLAPS({DATE_RANGE}, {LATER_DATE_RANGE})"),
            ACCEPTED_OUTRIGHT,
        ),
        (
            format!("SELECT RANGE_INTERSECT({DATE_RANGE}, {LATER_DATE_RANGE})"),
            ACCEPTED_OUTRIGHT,
        ),
        (
            format!("SELECT RANGE_OVERLAPS({DATE_RANGE}, DATE '2020-01-15')"),
            "No matching signature for function RANGE_OVERLAPS\n  Argument types: RANGE<DATE>, \
             DATE\n  Signature: RANGE_OVERLAPS(RANGE, RANGE)\n    Argument 2: expected range \
             type but found DATE at [1:8]",
        ),
        (
            format!("SELECT RANGE_INTERSECT({DATE_RANGE})"),
            "No matching signature for function RANGE_INTERSECT\n  Argument types: RANGE<DATE>\n  \
             Signature: RANGE_INTERSECT(RANGE, RANGE)\n    Signature requires at least 2 \
             arguments, found 1 argument at [1:8]",
        ),
    ]);
    assert_eq!(
        result_type(&format!("RANGE_OVERLAPS({DATE_RANGE}, {LATER_DATE_RANGE})")),
        "BOOL"
    );
    for (range, other, ty) in [
        (DATE_RANGE, LATER_DATE_RANGE, "RANGE<DATE>"),
        (DATETIME_RANGE, DATETIME_RANGE, "RANGE<DATETIME>"),
        (TIMESTAMP_RANGE, TIMESTAMP_RANGE, "RANGE<TIMESTAMP>"),
    ] {
        assert_eq!(
            result_type(&format!("RANGE_INTERSECT({range}, {other})")),
            ty
        );
    }
}

#[test]
fn range_element_mismatch_is_reported_at_the_first_argument() {
    assert_service_replies(&[
        (
            format!("SELECT RANGE_CONTAINS({DATE_RANGE}, DATETIME '2020-01-15 00:00:00')"),
            "Expected type RANGE<DATETIME>; found RANGE<DATE> at [1:23]",
        ),
        (
            format!("SELECT RANGE_CONTAINS({DATE_RANGE}, {DATETIME_RANGE})"),
            "Expected type RANGE<DATETIME>; found RANGE<DATE> at [1:23]",
        ),
        (
            format!("SELECT RANGE_OVERLAPS({DATE_RANGE}, {DATETIME_RANGE})"),
            "Expected type RANGE<DATETIME>; found RANGE<DATE> at [1:23]",
        ),
        (
            format!("SELECT RANGE_INTERSECT({DATE_RANGE}, {DATETIME_RANGE})"),
            "Expected type RANGE<DATETIME>; found RANGE<DATE> at [1:24]",
        ),
        (
            format!("SELECT RANGE_INTERSECT({DATE_RANGE}, CAST(NULL AS RANGE<DATETIME>))"),
            "Expected type RANGE<DATETIME>; found RANGE<DATE> at [1:24]",
        ),
    ]);
}

#[test]
fn generate_range_array_lists_its_three_signatures() {
    assert_service_replies(&[
        (
            format!("SELECT GENERATE_RANGE_ARRAY({DATE_RANGE}, INTERVAL 1 DAY)"),
            ACCEPTED_OUTRIGHT,
        ),
        (
            format!("SELECT GENERATE_RANGE_ARRAY({DATE_RANGE}, INTERVAL 1 DAY, FALSE)"),
            ACCEPTED_OUTRIGHT,
        ),
        (
            format!("SELECT GENERATE_RANGE_ARRAY({DATE_RANGE}, INTERVAL 1 HOUR)"),
            ACCEPTED_OUTRIGHT,
        ),
        (
            format!("SELECT GENERATE_RANGE_ARRAY({DATE_RANGE}, 5)"),
            "No matching signature for function GENERATE_RANGE_ARRAY\n  Argument types: \
             RANGE<DATE>, INT64\n  Signature: GENERATE_RANGE_ARRAY(RANGE<TIMESTAMP>, INTERVAL, \
             [BOOL])\n    Argument 1: Unable to coerce type RANGE<DATE> to expected type \
             RANGE<TIMESTAMP>\n  Signature: GENERATE_RANGE_ARRAY(RANGE<DATE>, INTERVAL, \
             [BOOL])\n    Argument 2: Unable to coerce type INT64 to expected type INTERVAL\n  \
             Signature: GENERATE_RANGE_ARRAY(RANGE<DATETIME>, INTERVAL, [BOOL])\n    Argument 1: \
             Unable to coerce type RANGE<DATE> to expected type RANGE<DATETIME> at [1:8]",
        ),
        (
            format!("SELECT GENERATE_RANGE_ARRAY({DATE_RANGE}, INTERVAL 1 DAY, 1)"),
            "No matching signature for function GENERATE_RANGE_ARRAY\n  Argument types: \
             RANGE<DATE>, INTERVAL, INT64\n  Signature: GENERATE_RANGE_ARRAY(RANGE<TIMESTAMP>, \
             INTERVAL, [BOOL])\n    Argument 1: Unable to coerce type RANGE<DATE> to expected \
             type RANGE<TIMESTAMP>\n  Signature: GENERATE_RANGE_ARRAY(RANGE<DATE>, INTERVAL, \
             [BOOL])\n    Argument 3: Unable to coerce type INT64 to expected type BOOL\n  \
             Signature: GENERATE_RANGE_ARRAY(RANGE<DATETIME>, INTERVAL, [BOOL])\n    Argument 1: \
             Unable to coerce type RANGE<DATE> to expected type RANGE<DATETIME> at [1:8]",
        ),
        (
            format!("SELECT GENERATE_RANGE_ARRAY({DATE_RANGE}, INTERVAL 1 DAY, TRUE, TRUE)"),
            "No matching signature for function GENERATE_RANGE_ARRAY\n  Argument types: \
             RANGE<DATE>, INTERVAL, BOOL, BOOL\n  Signature: \
             GENERATE_RANGE_ARRAY(RANGE<TIMESTAMP>, INTERVAL, [BOOL])\n    Signature accepts at \
             most 3 arguments, found 4 arguments\n  Signature: GENERATE_RANGE_ARRAY(RANGE<DATE>, \
             INTERVAL, [BOOL])\n    Signature accepts at most 3 arguments, found 4 arguments\n  \
             Signature: GENERATE_RANGE_ARRAY(RANGE<DATETIME>, INTERVAL, [BOOL])\n    Signature \
             accepts at most 3 arguments, found 4 arguments at [1:8]",
        ),
    ]);
    for (range, ty) in [
        (DATE_RANGE, "ARRAY<RANGE<DATE>>"),
        (DATETIME_RANGE, "ARRAY<RANGE<DATETIME>>"),
        (TIMESTAMP_RANGE, "ARRAY<RANGE<TIMESTAMP>>"),
    ] {
        assert_eq!(
            result_type(&format!("GENERATE_RANGE_ARRAY({range}, INTERVAL 1 DAY)")),
            ty
        );
    }
}

#[test]
fn generate_range_arrays_third_parameter_is_positional_only() {
    assert_service_replies(&[
        (
            format!(
                "SELECT GENERATE_RANGE_ARRAY({DATE_RANGE}, INTERVAL 1 DAY, \
                 include_last_partial_range => FALSE)"
            ),
            "No matching signature for function GENERATE_RANGE_ARRAY\n  Argument types: \
             RANGE<DATE>, INTERVAL, include_last_partial_range => BOOL\n  Signature: \
             GENERATE_RANGE_ARRAY(RANGE<TIMESTAMP>, INTERVAL, [BOOL])\n    Named argument \
             `include_last_partial_range` does not exist in signature\n  Signature: \
             GENERATE_RANGE_ARRAY(RANGE<DATE>, INTERVAL, [BOOL])\n    Named argument \
             `include_last_partial_range` does not exist in signature\n  Signature: \
             GENERATE_RANGE_ARRAY(RANGE<DATETIME>, INTERVAL, [BOOL])\n    Named argument \
             `include_last_partial_range` does not exist in signature at [1:8]",
        ),
        (
            format!("SELECT GENERATE_RANGE_ARRAY(range_to_split => {DATE_RANGE}, INTERVAL 1 DAY)"),
            "No matching signature for function GENERATE_RANGE_ARRAY\n  Argument types: \
             range_to_split => RANGE<DATE>, INTERVAL\n  Signature: \
             GENERATE_RANGE_ARRAY(RANGE<TIMESTAMP>, INTERVAL, [BOOL])\n    Named argument \
             `range_to_split` does not exist in signature\n  Signature: \
             GENERATE_RANGE_ARRAY(RANGE<DATE>, INTERVAL, [BOOL])\n    Named argument \
             `range_to_split` does not exist in signature\n  Signature: \
             GENERATE_RANGE_ARRAY(RANGE<DATETIME>, INTERVAL, [BOOL])\n    Named argument \
             `range_to_split` does not exist in signature at [1:8]",
        ),
    ]);
}

#[test]
fn literal_null_is_refused_in_range_slots() {
    assert_service_replies(&[
        (
            "SELECT RANGE_START(NULL)".to_string(),
            LITERAL_NULL_IN_A_RANGE_SLOT,
        ),
        (
            "SELECT RANGE_END(NULL)".to_string(),
            LITERAL_NULL_IN_A_RANGE_SLOT,
        ),
        (
            "SELECT RANGE_CONTAINS(NULL, DATE '2020-01-01')".to_string(),
            LITERAL_NULL_IN_A_RANGE_SLOT,
        ),
        (
            "SELECT RANGE_CONTAINS(NULL, NULL)".to_string(),
            LITERAL_NULL_IN_A_RANGE_SLOT,
        ),
        (
            "SELECT RANGE_OVERLAPS(NULL, NULL)".to_string(),
            LITERAL_NULL_IN_A_RANGE_SLOT,
        ),
        (
            format!("SELECT RANGE_OVERLAPS({DATE_RANGE}, NULL)"),
            LITERAL_NULL_IN_A_RANGE_SLOT,
        ),
        (
            format!("SELECT RANGE_INTERSECT(NULL, {DATE_RANGE})"),
            LITERAL_NULL_IN_A_RANGE_SLOT,
        ),
        (
            "SELECT GENERATE_RANGE_ARRAY(NULL, INTERVAL 1 DAY)".to_string(),
            LITERAL_NULL_IN_A_RANGE_SLOT,
        ),
        (
            "SELECT GENERATE_RANGE_ARRAY(NULL, NULL)".to_string(),
            LITERAL_NULL_IN_A_RANGE_SLOT,
        ),
        (
            "SELECT GENERATE_RANGE_ARRAY(NULL, INTERVAL 1 DAY, TRUE)".to_string(),
            LITERAL_NULL_IN_A_RANGE_SLOT,
        ),
        (
            "SELECT RANGE_START(CAST(NULL AS RANGE<DATE>))".to_string(),
            ACCEPTED_OUTRIGHT,
        ),
        (
            format!("SELECT RANGE_OVERLAPS({DATE_RANGE}, CAST(NULL AS RANGE<DATE>))"),
            ACCEPTED_OUTRIGHT,
        ),
    ]);
}

#[test]
fn literal_null_outranks_arity_and_slots_vary_by_function() {
    assert_service_replies(&[
        (
            "SELECT RANGE_START(NULL, NULL)".to_string(),
            LITERAL_NULL_IN_A_RANGE_SLOT,
        ),
        (
            "SELECT RANGE_START(NULL, DATE '2020-01-01')".to_string(),
            LITERAL_NULL_IN_A_RANGE_SLOT,
        ),
        (
            format!("SELECT RANGE_CONTAINS({DATE_RANGE}, NULL, NULL)"),
            "No matching signature for function RANGE_CONTAINS\n  Argument types: RANGE<DATE>, \
             NULL, NULL\n  Signature: RANGE_CONTAINS(RANGE, RANGE)\n    Signature accepts at \
             most 2 arguments, found 3 arguments\n  Signature: RANGE_CONTAINS(RANGE, T1)\n    \
             Signature accepts at most 2 arguments, found 3 arguments at [1:8]",
        ),
        (
            format!("SELECT RANGE_CONTAINS({DATE_RANGE}, NULL)"),
            ACCEPTED_OUTRIGHT,
        ),
        (
            format!("SELECT RANGE_INTERSECT({DATE_RANGE}, NULL)"),
            ACCEPTED_OUTRIGHT,
        ),
        (
            format!("SELECT GENERATE_RANGE_ARRAY({DATE_RANGE}, NULL)"),
            ACCEPTED_OUTRIGHT,
        ),
        (
            format!("SELECT GENERATE_RANGE_ARRAY({DATE_RANGE}, INTERVAL 1 DAY, NULL)"),
            ACCEPTED_OUTRIGHT,
        ),
    ]);
}

#[test]
fn safe_prefix_applies_only_to_range_and_range_intersect() {
    assert_service_replies(&[
        (
            "SELECT SAFE.RANGE(DATE '2020-01-01', DATE '2020-02-01')".to_string(),
            ACCEPTED_OUTRIGHT,
        ),
        (
            format!("SELECT SAFE.RANGE_INTERSECT({DATE_RANGE}, {LATER_DATE_RANGE})"),
            ACCEPTED_OUTRIGHT,
        ),
        (
            format!("SELECT SAFE.RANGE_START({DATE_RANGE})"),
            "SAFE with function range_start is not supported.",
        ),
        (
            format!("SELECT SAFE.RANGE_END({DATE_RANGE})"),
            "SAFE with function range_end is not supported.",
        ),
        (
            format!("SELECT SAFE.RANGE_CONTAINS({DATE_RANGE}, DATE '2020-01-15')"),
            "SAFE with function range_contains is not supported.",
        ),
        (
            format!("SELECT SAFE.RANGE_OVERLAPS({DATE_RANGE}, {LATER_DATE_RANGE})"),
            "SAFE with function range_overlaps is not supported.",
        ),
        (
            format!("SELECT SAFE.GENERATE_RANGE_ARRAY({DATE_RANGE}, INTERVAL 1 DAY)"),
            "SAFE with function generate_range_array is not supported.",
        ),
    ]);
}

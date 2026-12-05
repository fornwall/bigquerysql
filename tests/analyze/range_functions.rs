use super::{
    ACCEPTED_OUTRIGHT, assert_service_replies, assert_service_replies_with_evidence, resolved,
};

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
fn the_range_constructor_checks_arity_then_sameness_then_the_element_domain() {
    #[rustfmt::skip]
    assert_service_replies_with_evidence(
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
        "dry runs, bigquerytest-503519, 2026-08-24. RANGE() is not signature-resolved: these four \
         sentences are its own, in this order, and `SELECT RANGE(NULL, NULL)` is what shows the \
         typedness check sits between arity and sameness",
    );
}

#[test]
fn the_range_constructor_takes_an_untyped_null_endpoint_and_never_orders_its_endpoints() {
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
fn the_range_constructor_returns_a_range_of_its_endpoint_type() {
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
fn range_start_and_range_end_take_one_range_and_return_its_element_type() {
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
fn range_contains_lists_the_range_pair_before_the_range_and_element_pair() {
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
fn range_overlaps_and_range_intersect_take_two_ranges_of_one_element_type() {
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
fn one_range_argument_fixes_the_element_type_and_the_mismatch_is_read_at_the_first_argument() {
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
fn generate_range_array_lists_three_concrete_signatures_timestamp_date_then_datetime() {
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
fn a_literal_null_is_refused_in_the_range_slots_each_function_names() {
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
fn a_bare_null_outranks_a_wrong_argument_count_and_which_slots_refuse_it_is_per_function() {
    assert_service_replies_with_evidence(
        &[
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
        ],
        "dry runs, bigquerytest-503519, 2026-08-24: RANGE_START(NULL, NULL) answers the \
         literal-NULL sentence and not an arity one, RANGE_CONTAINS(<range>, NULL, NULL) answers \
         the arity one, and RANGE_INTERSECT(<range>, NULL) is accepted where \
         RANGE_OVERLAPS(<range>, NULL) is refused",
    );
}

#[test]
fn the_safe_prefix_is_accepted_by_range_and_range_intersect_and_refused_by_the_other_five() {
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

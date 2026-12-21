use super::resolved;

const DATE_RANGE: &str = "RANGE<DATE> '[2020-01-01, 2020-02-01)'";
const LATER_DATE_RANGE: &str = "RANGE<DATE> '[2020-01-15, 2020-03-01)'";
const DATETIME_RANGE: &str = "RANGE<DATETIME> '[2020-01-01 00:00:00, 2020-02-01 00:00:00)'";
const TIMESTAMP_RANGE: &str = "RANGE<TIMESTAMP> '[2020-01-01 00:00:00+00, 2020-02-01 00:00:00+00)'";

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
}

#[test]
fn range_contains_lists_range_before_element_signature() {
    assert_eq!(
        result_type(&format!("RANGE_CONTAINS({DATE_RANGE}, DATE '2020-01-15')")),
        "BOOL"
    );
}

#[test]
fn range_overlaps_and_intersect_take_two_like_ranges() {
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
fn generate_range_array_lists_its_three_signatures() {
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

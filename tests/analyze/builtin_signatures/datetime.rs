use super::call_shape;

#[test]
fn a_diff_date_part_reads_an_untyped_null_as_int64() {
    for part in ["YEAR", "ISOWEEK", "WEEK(MONDAY)", "DAY"] {
        assert_eq!(
            call_shape(&format!("SELECT TIMESTAMP_DIFF(NULL, NULL, {part})")),
            "timestamp_diff(TIMESTAMP, TIMESTAMP, DATE_TIME_PART) -> INT64",
            "for {part}"
        );
    }
}

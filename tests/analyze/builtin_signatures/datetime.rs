use super::{assert_call_shapes, call_shape, catalog};
use crate::assert_outcomes_against;

#[test]
fn the_trunc_family_checks_its_date_part_before_coercion() {
    assert_call_shapes(&[
        (
            "SELECT DATE_TRUNC(DATE '2020-03-05', MONTH)",
            "date_trunc(DATE, DATE_TIME_PART) -> DATE",
        ),
        (
            "SELECT LAST_DAY(DATE '2020-01-01')",
            "last_day(DATE) -> DATE",
        ),
        (
            "SELECT LAST_DAY(DATE '2020-01-01', WEEK)",
            "last_day(DATE, DATE_TIME_PART) -> DATE",
        ),
    ]);
    assert_outcomes_against(
        &catalog(),
        &[
            (
                "SELECT DATE_TRUNC(DATE '2020-01-01', HOUR)",
                "DATE_TRUNC does not support the HOUR date part at [1:8]",
            ),
            (
                "SELECT TIMESTAMP_TRUNC(DATE '2020-01-01', HOUR)",
                "TIMESTAMP_TRUNC does not support the HOUR date part at [1:8]",
            ),
            (
                "SELECT LAST_DAY(DATE '2020-01-01', DAY)",
                "LAST_DAY does not support the DAY date part at [1:8]",
            ),
        ],
    );
}

#[test]
fn the_diff_family_reads_its_date_part_from_the_third_argument() {
    assert_call_shapes(&[
        (
            "SELECT DATE_DIFF(DATE '2020-01-01', DATE '2019-12-31', YEAR)",
            "date_diff(DATE, DATE, DATE_TIME_PART) -> INT64",
        ),
        (
            "SELECT TIMESTAMP_TRUNC(ts, YEAR) FROM temporal",
            "timestamp_trunc(TIMESTAMP, DATE_TIME_PART) -> TIMESTAMP",
        ),
    ]);
    assert_outcomes_against(
        &catalog(),
        &[
            (
                "SELECT DATE_DIFF(DATE '2020-01-01', DATE '2019-12-31', HOUR)",
                "DATE_DIFF does not support the HOUR date part when the argument is DATE type at [1:8]",
            ),
            (
                "SELECT TIMESTAMP_DIFF(ts, ts, YEAR) FROM temporal",
                "TIMESTAMP_DIFF does not support the YEAR date part when the argument is \
                 TIMESTAMP type at [1:8]",
            ),
        ],
    );
}

#[test]
fn a_diff_date_part_reads_an_untyped_null_as_int64() {
    for part in ["YEAR", "ISOWEEK", "WEEK(MONDAY)", "DAY"] {
        assert_eq!(
            call_shape(&format!("SELECT TIMESTAMP_DIFF(NULL, NULL, {part})")),
            "timestamp_diff(TIMESTAMP, TIMESTAMP, DATE_TIME_PART) -> INT64",
            "for {part}"
        );
    }
    assert_call_shapes(&[
        (
            "SELECT TIMESTAMP_DIFF(NULL, TIMESTAMP '2020-01-01 00:00:00+00', YEAR)",
            "timestamp_diff(TIMESTAMP, TIMESTAMP, DATE_TIME_PART) -> INT64",
        ),
        (
            "SELECT DATETIME_DIFF(NULL, TIMESTAMP '2020-01-01 00:00:00+00', YEAR)",
            "datetime_diff(TIMESTAMP, TIMESTAMP, DATE_TIME_PART) -> INT64",
        ),
    ]);
    assert_outcomes_against(
        &catalog(),
        &[
            (
                "SELECT TIMESTAMP_DIFF(TIMESTAMP '2020-01-01 00:00:00+00', NULL, YEAR)",
                "TIMESTAMP_DIFF does not support the YEAR date part when the argument is \
                 TIMESTAMP type at [1:8]",
            ),
            (
                "SELECT TIMESTAMP_DIFF(ERROR('x'), NULL, YEAR)",
                "TIMESTAMP_DIFF does not support the YEAR date part when the argument is \
                 TIMESTAMP type at [1:8]",
            ),
            (
                "SELECT TIMESTAMP_DIFF(NULL, NULL, NANOSECOND)",
                "TIMESTAMP_DIFF does not support the NANOSECOND date part when the argument is \
                 NULL type at [1:8]",
            ),
        ],
    );
}

#[test]
fn the_add_sub_family_flattens_its_interval_argument() {
    assert_call_shapes(&[
        (
            "SELECT DATE_ADD(DATE '2020-01-31', INTERVAL 1 MONTH)",
            "date_add(DATE, INT64, DATE_TIME_PART) -> DATE",
        ),
        (
            "SELECT TIMESTAMP_SUB(ts, INTERVAL 1 HOUR) FROM temporal",
            "timestamp_sub(TIMESTAMP, INT64, DATE_TIME_PART) -> TIMESTAMP",
        ),
        (
            "SELECT TIME_ADD(tm, INTERVAL 1 HOUR) FROM temporal",
            "time_add(TIME, INT64, DATE_TIME_PART) -> TIME",
        ),
    ]);
    assert_outcomes_against(
        &catalog(),
        &[
            (
                "SELECT DATE_ADD(DATE '2020-01-01', INTERVAL 1 HOUR)",
                "DATE_ADD does not support the HOUR date part when the argument is DATE type at [1:8]",
            ),
            (
                "SELECT TIMESTAMP_ADD(TIMESTAMP '2020-01-01 00:00:00+00', INTERVAL 1 MONTH)",
                "TIMESTAMP_ADD does not support the MONTH date part when the argument is \
                 TIMESTAMP type at [1:8]",
            ),
            (
                "SELECT DATE_ADD(DATE '2020-01-01', 1)",
                "Expected INTERVAL expression at [1:36]",
            ),
            (
                "SELECT DATE_ADD(DATE '2020-01-01', INTERVAL 1 YEAR TO MONTH)",
                "INTERVAL argument only support single date part field. at [1:36]",
            ),
            (
                "SELECT DATE_ADD(DATE '2020-01-01', INTERVAL DATE '2020-01-01' DAY)",
                "Interval value must be coercible to INT64 type at [1:45]",
            ),
            (
                "SELECT DATE_ADD(DATE '2020-01-01', INTERVAL 1 DAY, 2)",
                "No matching signature for function DATE_ADD for argument types: DATE, \
                 INTERVAL INT64 DATE_TIME_PART, INT64\n  \
                 Signature: DATE_ADD(DATE, INTERVAL INT64 DATE_TIME_PART)\n    \
                 Signature accepts at most 3 arguments, found 4 arguments\n  \
                 Signature: DATE_ADD(DATETIME, INTERVAL INT64 DATE_TIME_PART)\n    \
                 Signature accepts at most 3 arguments, found 4 arguments\n  \
                 Signature: DATE_ADD(TIMESTAMP, INTERVAL INT64 DATE_TIME_PART)\n    \
                 Signature accepts at most 3 arguments, found 4 arguments at [1:8]",
            ),
            (
                "SELECT DATE_ADD(DATE '2020-01-01', INTERVAL 1 DAY, x => 1)",
                "No matching signature for function DATE_ADD for argument types: DATE, \
                 INTERVAL INT64 DATE_TIME_PART, INT64\n  \
                 Signature: DATE_ADD(DATE, INTERVAL INT64 DATE_TIME_PART)\n    \
                 Named argument `x` does not exist in signature\n  \
                 Signature: DATE_ADD(DATETIME, INTERVAL INT64 DATE_TIME_PART)\n    \
                 Named argument `x` does not exist in signature\n  \
                 Signature: DATE_ADD(TIMESTAMP, INTERVAL INT64 DATE_TIME_PART)\n    \
                 Named argument `x` does not exist in signature at [1:8]",
            ),
            (
                "SELECT TIME_ADD(tm, INTERVAL 1 DAY) FROM temporal",
                "TIME_ADD does not support the DAY date part at [1:8]",
            ),
        ],
    );
}

#[test]
fn a_date_part_argument_is_a_name_and_not_an_expression() {
    assert_outcomes_against(
        &catalog(),
        &[
            (
                "SELECT DATE_TRUNC(DATE '2020-01-01', BOGUS)",
                "A valid date part name is required but found BOGUS at [1:38]",
            ),
            (
                "SELECT DATE_TRUNC(d, i) FROM temporal",
                "A valid date part name is required but found i at [1:22]",
            ),
        ],
    );
}

#[test]
fn the_justify_family_takes_one_interval_row_each() {
    assert_call_shapes(&[
        (
            "SELECT JUSTIFY_DAYS(INTERVAL 30 DAY)",
            "justify_days(INTERVAL) -> INTERVAL",
        ),
        (
            "SELECT JUSTIFY_HOURS(INTERVAL 30 HOUR)",
            "justify_hours(INTERVAL) -> INTERVAL",
        ),
        (
            "SELECT JUSTIFY_INTERVAL(INTERVAL 30 DAY)",
            "justify_interval(INTERVAL) -> INTERVAL",
        ),
        (
            "SELECT JUSTIFY_DAYS(NULL)",
            "justify_days(INTERVAL) -> INTERVAL",
        ),
    ]);
    assert_outcomes_against(
        &catalog(),
        &[
            (
                "SELECT JUSTIFY_DAYS(1)",
                "No matching signature for function JUSTIFY_DAYS\n  \
                 Argument types: INT64\n  \
                 Signature: JUSTIFY_DAYS(INTERVAL)\n    \
                 Argument 1: Unable to coerce type INT64 to expected type INTERVAL at [1:8]",
            ),
            (
                "SELECT JUSTIFY_HOURS()",
                "No matching signature for function JUSTIFY_HOURS with no arguments\n  \
                 Signature: JUSTIFY_HOURS(INTERVAL)\n    \
                 Signature requires at least 1 argument, found 0 arguments at [1:8]",
            ),
            (
                "SELECT JUSTIFY_INTERVAL(INTERVAL 1 DAY, INTERVAL 1 DAY)",
                "No matching signature for function JUSTIFY_INTERVAL\n  \
                 Argument types: INTERVAL, INTERVAL\n  \
                 Signature: JUSTIFY_INTERVAL(INTERVAL)\n    \
                 Signature accepts at most 1 argument, found 2 arguments at [1:8]",
            ),
            (
                "SELECT SAFE.JUSTIFY_DAYS(INTERVAL 1 DAY)",
                "SAFE with function justify_days is not supported.",
            ),
        ],
    );
}

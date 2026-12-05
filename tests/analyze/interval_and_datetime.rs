use super::{assert_analysis_messages, err, resolved};
use bigquerysql::Error;

#[test]
fn interval_literals_over_strings_and_integers_resolve() {
    for (sql, months, days, nanos) in [
        ("SELECT INTERVAL '1' YEAR", 12_i64, 0_i64, 0_i128),
        ("SELECT INTERVAL '1' QUARTER", 3, 0, 0),
        ("SELECT INTERVAL '2' WEEK", 0, 14, 0),
        ("SELECT INTERVAL '0' YEAR", 0, 0, 0),
        ("SELECT INTERVAL '+1' MILLISECOND", 0, 0, 1_000_000),
        ("SELECT INTERVAL '0.123456789' SECOND", 0, 0, 123_456_789),
        (
            "SELECT INTERVAL '-1.123456789' SECOND",
            0,
            0,
            -1_123_456_789,
        ),
        ("SELECT INTERVAL '-1-2' YEAR TO MONTH", -14, 0, 0),
        ("SELECT INTERVAL '1 2' DAY TO HOUR", 0, 1, 7_200_000_000_000),
        (
            "SELECT INTERVAL '+0000000000000000000000000000001 1' DAY TO HOUR",
            0,
            1,
            3_600_000_000_000,
        ),
        (
            "SELECT INTERVAL '-000000000000000000000000000000001 1' DAY TO HOUR",
            0,
            -1,
            3_600_000_000_000,
        ),
        (
            "SELECT INTERVAL '10:20:30' HOUR TO SECOND",
            0,
            0,
            37_230_000_000_000,
        ),
        (
            "SELECT INTERVAL '17:23.123456789' MINUTE TO SECOND",
            0,
            0,
            1_043_123_456_789,
        ),
        (
            "SELECT INTERVAL '1-2 3 4:5:6.789' YEAR TO SECOND",
            14,
            3,
            14_706_789_000_000,
        ),
        (
            "SELECT INTERVAL '-1 -2 -3' MONTH TO HOUR",
            -1,
            -2,
            -10_800_000_000_000,
        ),
        (
            "SELECT INTERVAL '-1:2:3.456' HOUR TO SECOND",
            0,
            0,
            -3_723_456_000_000,
        ),
    ] {
        assert!(
            resolved(sql).contains(&format!(
                "Literal(Interval {{ months: {months}, days: {days}, nanos: {nanos} }}) [INTERVAL]"
            )),
            "{sql}\n{}",
            resolved(sql)
        );
    }
    assert!(
        resolved("SELECT INTERVAL CAST(NULL AS STRING) YEAR").contains("Literal(Null) [INTERVAL]")
    );

    assert_analysis_messages(&[
        ("SELECT INTERVAL '1-2' DAY", "Invalid INTERVAL value '1-2'"),
        (
            "SELECT INTERVAL 'Long' YEAR",
            "Invalid INTERVAL value 'Long'",
        ),
        (
            "SELECT INTERVAL '+00000000000000000000000000000001 1' DAY TO HOUR",
            "Invalid INTERVAL value '+00000000000000000000000000000001 1'",
        ),
        (
            "SELECT INTERVAL '1' DAY TO DAY",
            "Invalid interval datetime fields: DAY TO DAY",
        ),
        (
            "SELECT INTERVAL '1:2' SECOND TO MINUTE",
            "Invalid interval datetime fields: SECOND TO MINUTE",
        ),
        (
            "SELECT INTERVAL '1-2' YEAR TO WEEK",
            "Invalid interval datetime fields: YEAR TO WEEK",
        ),
        (
            "SELECT INTERVAL '1-2' YEAR TO MOMENT",
            "A valid date part name is required but found MOMENT",
        ),
        (
            "SELECT INTERVAL '1' WEEK_MONDAY",
            "A valid date part name is required but found WEEK_MONDAY",
        ),
        (
            "SELECT INTERVAL '9223372036854775807' MICROSECOND",
            "Interval field microseconds '9223372036854775807' is out of range \
             -316224000000000000 to 316224000000000000",
        ),
        (
            "SELECT INTERVAL 1 DAY TO HOUR",
            "The INTERVAL keyword followed by an integer expression can only specify a single \
             datetime field, not a field range. Consider using INTERVAL function for specifying \
             multiple datetime fields.",
        ),
        (
            "SELECT INTERVAL x YEAR FROM (SELECT 'a' AS x)",
            "Invalid interval literal. Expected INTERVAL keyword to be followed by an INT64 \
             expression or STRING literal",
        ),
    ]);

    assert!(resolved("SELECT INTERVAL x MONTH FROM t").contains(
        "$interval(ColumnRef(t.x#1) [INT64], Literal(DatePart(Month)) \
             [DATE_TIME_PART]) [INTERVAL]"
    ));

    assert!(resolved("SELECT INTERVAL 10000 YEAR * 2").contains(
        "$multiply($interval(Literal(Int64(10000)) [INT64], \
         Literal(DatePart(Year)) [DATE_TIME_PART]) [INTERVAL], Literal(Int64(2)) [INT64]) \
         [INTERVAL]"
    ));
    assert!(
        resolved("SELECT TIMESTAMP '2020-01-01 00:00:00+00' + INTERVAL 1 MONTH").contains(
            "$interval(Literal(Int64(1)) [INT64], Literal(DatePart(Month)) \
             [DATE_TIME_PART]) [INTERVAL]) [TIMESTAMP]"
        )
    );
    assert!(
        resolved("SELECT CAST(DATE '2020-01-31' + INTERVAL 1 MONTH AS STRING)").contains(
            "$interval(Literal(Int64(1)) [INT64], Literal(DatePart(Month)) \
             [DATE_TIME_PART]) [INTERVAL]) [DATETIME]) [STRING]"
        )
    );
}

#[test]
fn date_time_arithmetic_resolves_as_the_registered_add_and_subtract_overloads() {
    for (sql, call) in [
        (
            "SELECT DATE '2020-01-01' + 1",
            "$add(Literal(Date(18262), has_explicit_type) [DATE], Literal(Int64(1)) [INT64]) [DATE]",
        ),
        (
            "SELECT 1 + DATE '2020-01-01'",
            "$add(Literal(Int64(1)) [INT64], Literal(Date(18262), has_explicit_type) [DATE]) [DATE]",
        ),
        (
            "SELECT DATE '2020-01-01' - 1",
            "$subtract(Literal(Date(18262), has_explicit_type) [DATE], Literal(Int64(1)) [INT64]) [DATE]",
        ),
        (
            "SELECT TIMESTAMP '2020-01-01 00:00:00+00' - TIMESTAMP '2020-01-02 00:00:00+00'",
            "$subtract(Literal(Timestamp(1577836800000000000000), has_explicit_type) [TIMESTAMP], \
             Literal(Timestamp(1577923200000000000000), has_explicit_type) [TIMESTAMP]) [INTERVAL]",
        ),
        (
            "SELECT d + 1 FROM dated",
            "$add(ColumnRef(dated.d#1) [DATE], Literal(Int64(1)) [INT64]) [DATE]",
        ),
        (
            "SELECT d - 1 FROM dated",
            "$subtract(ColumnRef(dated.d#1) [DATE], Literal(Int64(1)) [INT64]) [DATE]",
        ),
        (
            "SELECT d - d FROM dated",
            "$subtract(ColumnRef(dated.d#1) [DATE], ColumnRef(dated.d#1) [DATE]) [INTERVAL]",
        ),
        (
            "SELECT d - DATETIME '2020-01-01 00:00:00' FROM dated",
            "$subtract(Cast(ColumnRef(dated.d#1) [DATE]) [DATETIME], \
             Literal(Datetime { days: 18262, nanos: 0 }, has_explicit_type) [DATETIME]) [INTERVAL]",
        ),
    ] {
        let out = resolved(sql);
        assert!(
            out.contains(call),
            "{sql}: BigQuery accepts this (dry run 2026-08-01) and resolves it to\n  {call}\ngot\n{out}"
        );
    }

    for (sql, message) in [
        (
            "SELECT TIME '10:00:00' + INTERVAL 1 HOUR",
            "No matching signature for operator +\n  Argument types: TIME, INTERVAL",
        ),
        (
            "SELECT DATETIME '2020-01-01 00:00:00' + 1",
            "No matching signature for operator +\n  Argument types: DATETIME, INT64",
        ),
        (
            "SELECT TIMESTAMP '2020-01-01 00:00:00+00' - 1",
            "No matching signature for operator -\n  Argument types: TIMESTAMP, INT64",
        ),
        (
            "SELECT TIMESTAMP '2020-01-01 00:00:00+00' + TIMESTAMP '2020-01-01 00:00:00+00'",
            "No matching signature for operator +\n  Argument types: TIMESTAMP, TIMESTAMP",
        ),
        (
            "SELECT DATE '2020-01-01' + 1.5",
            "No matching signature for operator +\n  Argument types: DATE, FLOAT64",
        ),
        (
            "SELECT DATE '2020-01-01' / 2",
            "No matching signature for operator /\n  Argument types: DATE, INT64",
        ),
        (
            "SELECT DATE '2020-01-01' + DATE '2020-01-01'",
            "No matching signature for operator +\n  Argument types: DATE, DATE",
        ),
        (
            "SELECT DATE '2020-01-01' - TIMESTAMP '2020-01-01 00:00:00+00'",
            "No matching signature for operator -\n  Argument types: DATE, TIMESTAMP",
        ),
        (
            "SELECT -DATE '2020-01-01'",
            "No matching signature for operator -\n  Argument types: DATE",
        ),
        (
            "SELECT INTERVAL 1 DAY * 1.5",
            "No matching signature for operator *\n  Argument types: INTERVAL, FLOAT64",
        ),
    ] {
        let e = err(sql);
        let Error::Analysis { message: got, .. } = &e else {
            panic!("{sql}: BigQuery rejects this (dry run 2026-08-01), got {e:?}");
        };
        assert!(
            got.starts_with(message),
            "{sql}: the service opens its rejection with\n  {message}\ngot\n  {got}"
        );
    }
}

#[test]
fn a_date_literal_widening_to_datetime_keeps_the_value_upstream_drops() {
    for (sql, call) in [
        (
            "SELECT DATE '2020-01-01' = DATETIME '2020-01-01 00:00:00'",
            "$equal(Literal(Datetime { days: 18262, nanos: 0 }, has_explicit_type) [DATETIME], \
             Literal(Datetime { days: 18262, nanos: 0 }, has_explicit_type) [DATETIME]) [BOOL]",
        ),
        (
            "SELECT COALESCE(DATE '2020-01-01', DATETIME '2021-01-01 00:00:00')",
            "Literal(Datetime { days: 18262, nanos: 0 }, has_explicit_type) [DATETIME]",
        ),
        (
            "SELECT IF(true, DATE '2020-01-01', DATETIME '2021-01-01 00:00:00')",
            "Literal(Datetime { days: 18262, nanos: 0 }, has_explicit_type) [DATETIME]",
        ),
    ] {
        let out = resolved(sql);
        assert!(
            out.contains(call),
            "{sql}: this port widens the DATE literal by folding its value, so 2020-01-01 \
             arrives as day 18262. `execute_query` dropped it — measured 2026-08-01 it built \
             `Literal(type=DATETIME, value=1970-01-01 00:00:00, has_explicit_type=TRUE)`, the \
             epoch rather than the written date \
             (<https://github.com/google/googlesql/issues/170>); `googlesql-frontend` answers \
             the written date. Only a metered query settles which one BigQuery \
             computes.\ngot\n{out}"
        );
    }
}

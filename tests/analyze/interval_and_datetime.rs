use super::{catalog, resolved, tree};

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
        let dump = resolved(sql);
        assert!(
            dump.contains(&format!(
                "Literal(Interval {{ months: {months}, days: {days}, nanos: {nanos} }}) [INTERVAL]"
            )),
            "for `{sql}`:\n{dump}"
        );
    }
}

#[test]
fn an_interval_inside_a_literal_prints_as_it_does_alone() {
    const YEAR: &str = "Interval { months: 12, days: 0, nanos: 0 }";
    for (sql, literal) in [
        (
            "SELECT (DATE '2020-01-01', CAST('1-0' AS INTERVAL))",
            format!("Struct([Date(18262), {YEAR}])"),
        ),
        (
            "SELECT [CAST('1-0' AS INTERVAL), CAST('1-0' AS INTERVAL)]",
            format!("Array([{YEAR}, {YEAR}])"),
        ),
        (
            "SELECT [STRUCT(CAST('1-0' AS INTERVAL))]",
            format!("Array([Struct([{YEAR}])])"),
        ),
    ] {
        let dump = resolved(sql);
        assert!(
            dump.contains(&format!("Literal({literal}")),
            "for `{sql}`:\n{dump}"
        );
    }
}

#[test]
fn date_time_arithmetic_resolves_to_add_and_subtract_overloads() {
    for (sql, head) in [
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
        let got = tree(&catalog(), sql).unwrap_err().message().to_string();
        assert!(got.starts_with(head), "for `{sql}`: {got}");
    }
}

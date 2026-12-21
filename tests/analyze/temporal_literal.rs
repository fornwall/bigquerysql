use super::{
    ACCEPTED, assert_outcomes_with, catalog, rejected, rejected_with, resolved, resolved_with,
};
use bigquerysql::ErrorKind;
use bigquerysql::{AnalyzeOptions, Column, SimpleCatalog, SimpleTable, TimeZone, Type, ZoneOffset};
use std::sync::Arc;

fn los_angeles() -> AnalyzeOptions {
    AnalyzeOptions::default()
        .with_default_time_zone(TimeZone::parse("America/Los_Angeles").expect("a legal zone"))
}

fn offset_zone(offset: &str) -> AnalyzeOptions {
    AnalyzeOptions::default()
        .with_default_time_zone(TimeZone::parse(offset).expect("an offset zone"))
}

#[test]
fn a_date_literal_resolves_to_its_day_number() {
    for (sql, days) in [
        ("SELECT DATE '2014-01-01' AS d", 16_071),
        ("SELECT DATE '1970-01-01' AS d", 0),
        ("SELECT DATE '0001-01-01' AS d", -719_162),
        ("SELECT DATE '9999-12-31' AS d", 2_932_896),
        ("SELECT DATE '2020-1-1' AS d", 18_262),
        ("SELECT DATE '2020-02-29' AS d", 18_321),
    ] {
        let dump = resolved(sql);
        assert!(
            dump.contains(&format!(
                "d#1 := Literal(Date({days}), has_explicit_type) [DATE]"
            )),
            "for `{sql}`:\n{dump}"
        );
    }
    assert_eq!(
        resolved("SELECT CAST('2014-01-01' AS DATE) AS d"),
        resolved("SELECT DATE '2014-01-01' AS d")
    );
}

#[test]
fn a_timestamp_literal_resolves_against_the_default_time_zone() {
    const P: i128 = 1_000_000_000_000;
    const NEW_YEAR_2020: i128 = 1_577_836_800 * P;

    let at = |picos: i128| format!("Literal(Timestamp({picos}), has_explicit_type) [TIMESTAMP]");
    for (sql, picos) in [
        ("SELECT TIMESTAMP '2020-01-01'", NEW_YEAR_2020),
        ("SELECT TIMESTAMP '2020-01-01 00:00:00'", NEW_YEAR_2020),
        ("SELECT TIMESTAMP '2020-01-01T00:00:00'", NEW_YEAR_2020),
        ("SELECT TIMESTAMP '2020-01-01T00:00:00Z'", NEW_YEAR_2020),
        ("SELECT TIMESTAMP '2020-01-01 00:00:00z'", NEW_YEAR_2020),
        ("SELECT TIMESTAMP '2020-01-01 00:00:00 UTC'", NEW_YEAR_2020),
        ("SELECT TIMESTAMP '02020-01-01 00:00:00Z'", NEW_YEAR_2020),
        (
            "SELECT TIMESTAMP '2020-01-01 00:00:00.1'",
            NEW_YEAR_2020 + P / 10,
        ),
        (
            "SELECT TIMESTAMP '2020-01-01 00:00:00.123456'",
            NEW_YEAR_2020 + 123_456 * 1_000_000,
        ),
        (
            "SELECT TIMESTAMP '2020-01-01 00:00:00+05:30'",
            NEW_YEAR_2020 - (5 * 3600 + 1800) * P,
        ),
        (
            "SELECT TIMESTAMP '2020-01-01 00:00:00+0530'",
            NEW_YEAR_2020 - (5 * 3600 + 1800) * P,
        ),
        (
            "SELECT TIMESTAMP '2020-01-01 00:00:00 UTC+05'",
            NEW_YEAR_2020 - 5 * 3600 * P,
        ),
        (
            "SELECT TIMESTAMP '2020-01-01 +05:30'",
            NEW_YEAR_2020 - (5 * 3600 + 1800) * P,
        ),
        (
            "SELECT TIMESTAMP '2020-01-01 00:00:00-08:00'",
            NEW_YEAR_2020 + 8 * 3600 * P,
        ),
        (
            "SELECT TIMESTAMP '2020-01-01 00:00:60Z'",
            NEW_YEAR_2020 + 60 * P,
        ),
        (
            "SELECT TIMESTAMP '0001-01-01 00:00:00Z'",
            -62_135_596_800 * P,
        ),
        (
            "SELECT TIMESTAMP '9999-12-31 23:59:59.999999Z'",
            253_402_300_800 * P - 1_000_000,
        ),
    ] {
        let dump = resolved(sql);
        assert!(dump.contains(&at(picos)), "for `{sql}`:\n{dump}");
    }
    assert!(
        resolved("SELECT TIMESTAMP '2020-01-01 00:00:00+14:00'")
            .contains(&at(NEW_YEAR_2020 - 14 * 3600 * P))
    );
    let la = los_angeles();
    let plus_two = offset_zone("+02:00");
    for sql in [
        "SELECT TIMESTAMP '2020-01-01'",
        "SELECT CAST('2020-01-01' AS TIMESTAMP)",
    ] {
        assert_eq!(
            rejected_with(&catalog(), sql, &la).kind(),
            ErrorKind::Unsupported,
            "for `{sql}`"
        );
    }
    for (sql, options, picos) in [
        (
            "SELECT TIMESTAMP '2020-01-01 00:00:00Z' AS t",
            &la,
            NEW_YEAR_2020,
        ),
        (
            "SELECT TIMESTAMP '2020-01-01' AS t",
            &plus_two,
            NEW_YEAR_2020 - 2 * 3600 * P,
        ),
        (
            "SELECT CAST('2020-01-01' AS TIMESTAMP) AS t",
            &plus_two,
            NEW_YEAR_2020 - 2 * 3600 * P,
        ),
        (
            "SELECT CAST('2020-01-01' AS TIMESTAMP) AS t",
            &AnalyzeOptions::default(),
            NEW_YEAR_2020,
        ),
    ] {
        let dump = resolved_with(sql, options);
        assert!(dump.contains(&at(picos)), "for `{sql}`:\n{dump}");
    }

    // The implicit STRING-literal coercion reaches the same zone refusal as a written CAST.
    let instants = SimpleCatalog::new().with_table(SimpleTable::new(
        "instants",
        vec![Column::new("ts", Type::Timestamp)],
    ));
    let sql = "SELECT ts = '2020-01-01' FROM instants";
    assert_outcomes_with(
        &instants,
        &la,
        &[(
            sql,
            "unsupported: a constant `CAST` to TIMESTAMP in the time zone `America/Los_Angeles` \
             (a named zone needs time zone offsets from the caller, and none were supplied; \
             `UTC` and every fixed offset fold)",
        )],
    );
    assert_outcomes_with(&instants, &plus_two, &[(sql, ACCEPTED)]);
}

#[derive(Debug)]
struct LosAngelesOnly;

const PACIFIC_STANDARD: i32 = -8 * 3600;
const PACIFIC_DAYLIGHT: i32 = -7 * 3600;
const DAYLIGHT_BEGAN_2024: i64 = 1_710_064_800;
const DAYLIGHT_ENDED_2024: i64 = 1_730_624_400;

impl bigquerysql::TimeZoneOffsets for LosAngelesOnly {
    fn offset_at_instant(&self, zone: &str, seconds_since_epoch: i64) -> ZoneOffset {
        if zone != "America/Los_Angeles" {
            return ZoneOffset::NoSuchZone;
        }
        ZoneOffset::SecondsEastOfUtc(
            if (DAYLIGHT_BEGAN_2024..DAYLIGHT_ENDED_2024).contains(&seconds_since_epoch) {
                PACIFIC_DAYLIGHT
            } else {
                PACIFIC_STANDARD
            },
        )
    }

    fn pre_transition_offset_at_civil_second(
        &self,
        zone: &str,
        civil_seconds_since_epoch: i64,
    ) -> ZoneOffset {
        if zone != "America/Los_Angeles" {
            return ZoneOffset::NoSuchZone;
        }
        let daylight_side = i64::from(PACIFIC_DAYLIGHT);
        ZoneOffset::SecondsEastOfUtc(
            if ((DAYLIGHT_BEGAN_2024 + daylight_side)..(DAYLIGHT_ENDED_2024 + daylight_side))
                .contains(&civil_seconds_since_epoch)
            {
                PACIFIC_DAYLIGHT
            } else {
                PACIFIC_STANDARD
            },
        )
    }
}

#[test]
fn a_supplied_zone_resolver_folds_named_zones() {
    const P: i128 = 1_000_000_000_000;
    let resolved_la = los_angeles().with_time_zone_offsets(Arc::new(LosAngelesOnly));

    // BigQuery's documented example: 15:30 in Los Angeles is 23:30 UTC.
    let christmas = format!(
        "Literal(Timestamp({}), has_explicit_type) [TIMESTAMP]",
        1_230_247_800 * P
    );
    for sql in [
        "SELECT CAST('2008-12-25 15:30:00' AS TIMESTAMP) AS t",
        "SELECT TIMESTAMP '2008-12-25 15:30:00' AS t",
    ] {
        let dump = resolved_with(sql, &resolved_la);
        assert!(dump.contains(&christmas), "for `{sql}`:\n{dump}");
        assert_eq!(
            rejected_with(&catalog(), sql, &los_angeles()).kind(),
            ErrorKind::Unsupported,
            "for `{sql}`"
        );
    }

    let cases = [
        // TIMESTAMP(STRING) matches a signature without coercion, so no fold reads the zone.
        (
            "SELECT TIMESTAMP('2008-12-25 15:30:00') AS t",
            r#"t#1 := timestamp(Literal(String("2008-12-25 15:30:00")) [STRING]) [TIMESTAMP]"#,
        ),
        // A TIMESTAMP renders in the offset in force at that instant.
        (
            "SELECT CAST(TIMESTAMP '2024-07-01 12:00:00-07' AS STRING) AS t",
            r#"Literal(String("2024-07-01 12:00:00-07"), has_explicit_type) [STRING]"#,
        ),
        // An unknown zone name is an ordinary cast failure, left to execution without SAFE.
        (
            "SELECT SAFE_CAST('2024-01-05 09:30:00 Bad/Zone' AS TIMESTAMP) AS t",
            "t#1 := Literal(Null, has_explicit_type) [TIMESTAMP]",
        ),
        (
            "SELECT CAST('2024-01-05 09:30:00 Bad/Zone' AS TIMESTAMP) AS t",
            "Cast(Literal(String(\"2024-01-05 09:30:00 Bad/Zone\")) [STRING])",
        ),
    ];
    for (sql, expected) in cases {
        let dump = resolved_with(sql, &resolved_la);
        assert!(dump.contains(expected), "for `{sql}`:\n{dump}");
    }
    assert!(
        resolved_with(cases[0].0, &los_angeles()).contains(cases[0].1),
        "for `{}`",
        cases[0].0
    );

    // Only a resolver can tell a bogus zone name from a real one.
    let bogus = "SELECT TIMESTAMP '2024-01-05 09:30:00 Bad/Zone'";
    assert_outcomes_with(
        &super::catalog(),
        &resolved_la,
        &[(bogus, "Invalid TIMESTAMP literal at [1:8]")],
    );
    assert_eq!(
        rejected_with(&catalog(), bogus, &los_angeles()).kind(),
        ErrorKind::Unsupported
    );
}

#[test]
fn a_temporal_literal_renders_into_a_string_through_a_cast() {
    let image = |value: &str| format!("Literal(String({value:?}), has_explicit_type) [STRING]");
    for (sql, expected) in [
        ("CAST(DATE '2020-01-01' AS STRING)", "2020-01-01"),
        ("CAST(DATE '0001-01-01' AS STRING)", "0001-01-01"),
        ("CAST(DATE '9999-12-31' AS STRING)", "9999-12-31"),
        ("CAST(CAST('2020-01-01' AS DATE) AS STRING)", "2020-01-01"),
        ("CAST(TIME '12:34:56' AS STRING)", "12:34:56"),
        ("CAST(TIME '12:34:56.120000' AS STRING)", "12:34:56.120"),
        ("CAST(TIME '12:34:56.123456' AS STRING)", "12:34:56.123456"),
        (
            "CAST(DATETIME '2006-01-02 03:04:05.123456' AS STRING)",
            "2006-01-02 03:04:05.123456",
        ),
        (
            "CAST(DATETIME '2020-01-01 12:34:56' AS STRING)",
            "2020-01-01 12:34:56",
        ),
        (
            "CAST(DATETIME '2020-01-01 12:34:56.123' AS STRING)",
            "2020-01-01 12:34:56.123",
        ),
        (
            "CAST(DATETIME '2020-01-01' AS STRING)",
            "2020-01-01 00:00:00",
        ),
        (
            "CAST(TIMESTAMP '2020-01-01 00:00:00+00' AS STRING)",
            "2020-01-01 00:00:00+00",
        ),
        (
            "CAST(TIMESTAMP '2020-01-01 00:00:00.123456+00' AS STRING)",
            "2020-01-01 00:00:00.123456+00",
        ),
        (
            "CAST(CAST('2020-01-01 00:00:00+00' AS TIMESTAMP) AS STRING)",
            "2020-01-01 00:00:00+00",
        ),
    ] {
        let sql = format!("SELECT {sql}");
        let dump = resolved(&sql);
        assert!(dump.contains(&image(expected)), "for `{sql}`:\n{dump}");
    }

    for sql in [
        "SELECT SAFE_CAST(DATE '2020-01-01' AS STRING)",
        "SELECT SAFE_CAST(TIMESTAMP '2020-01-01 00:00:00+00' AS STRING)",
    ] {
        assert!(!resolved(sql).contains("Cast("), "for `{sql}`");
    }

    // Only a TIMESTAMP rendering needs the default zone.
    let la = los_angeles();
    assert_eq!(
        rejected_with(
            &catalog(),
            "SELECT CAST(TIMESTAMP '2020-01-01 00:00:00+00' AS STRING)",
            &la
        )
        .kind(),
        ErrorKind::Unsupported
    );
    for sql in [
        "SELECT CAST(DATE '2020-01-01' AS STRING) AS c",
        "SELECT CAST(TIME '12:34:56' AS STRING) AS c",
        "SELECT CAST(DATETIME '2020-01-01 12:34:56' AS STRING) AS c",
    ] {
        assert!(!resolved_with(sql, &la).contains("Cast("), "for `{sql}`");
    }

    let minus_eight = offset_zone("-08:00");
    for (written, expected) in [
        ("01:23:45", "01:23:45-08"),
        ("01:23:45.1", "01:23:45.100-08"),
        ("01:23:45.12", "01:23:45.120-08"),
        ("01:23:45.123", "01:23:45.123-08"),
        ("01:23:45.1234", "01:23:45.123400-08"),
        ("01:23:45.12345", "01:23:45.123450-08"),
        ("01:23:45.123456", "01:23:45.123456-08"),
        ("01:23:45.000001", "01:23:45.000001-08"),
        ("01:23:45.000010", "01:23:45.000010-08"),
        ("01:23:45.000100", "01:23:45.000100-08"),
        ("01:23:45.001000", "01:23:45.001-08"),
        ("01:23:45.010000", "01:23:45.010-08"),
        ("01:23:45.100000", "01:23:45.100-08"),
        ("01:23:45.000000", "01:23:45-08"),
    ] {
        let sql = format!("SELECT CAST(TIMESTAMP '2012-02-29 {written}' AS STRING)");
        let dump = resolved_with(&sql, &minus_eight);
        assert!(
            dump.contains(&image(&format!("2012-02-29 {expected}"))),
            "for `{sql}`:\n{dump}"
        );
    }
    assert!(
        resolved_with("SELECT CAST(DATE '2012-02-29' AS STRING)", &minus_eight)
            .contains(&image("2012-02-29"))
    );
}

#[test]
fn casts_fold_only_at_microsecond_precision() {
    for (sql, folds) in [
        (
            "SELECT CAST('2020-01-01 00:00:00.1234567890+00' AS TIMESTAMP)",
            false,
        ),
        (
            "SELECT CAST('2020-01-01 00:00:00.1234567' AS DATETIME)",
            false,
        ),
        ("SELECT CAST('00:00:00.1234567' AS TIME)", false),
        (
            "SELECT CAST('2020-01-01 00:00:00.123456+00' AS TIMESTAMP)",
            true,
        ),
        (
            "SELECT CAST('2020-01-01 00:00:00.123456' AS DATETIME)",
            true,
        ),
        ("SELECT CAST('00:00:00.123456' AS TIME)", true),
    ] {
        let dump = resolved(sql);
        let as_expected = if folds {
            !dump.contains("Cast(")
        } else {
            dump.contains("Cast(Literal(String(")
        };
        assert!(as_expected, "for `{sql}`:\n{dump}");
    }
}

#[test]
fn arrays_are_not_orderable() {
    for sql in [
        "SELECT MIN(a) FROM (SELECT [1,2] AS a)",
        "SELECT RANK() OVER (ORDER BY a) FROM (SELECT [1,2] AS a)",
    ] {
        let refused = rejected(sql).message().to_string();
        assert!(refused.contains("ARRAY"), "for `{sql}`: {refused}");
    }
}

#[test]
fn the_civil_time_literals_resolve_at_microsecond_scale() {
    const N: u64 = 1_000_000_000;

    for (sql, nanos) in [
        ("SELECT TIME '12:34:56'", (12 * 3600 + 34 * 60 + 56) * N),
        ("SELECT TIME '1:2:3'", (3600 + 2 * 60 + 3) * N),
        ("SELECT TIME '00:00:00'", 0),
        (
            "SELECT TIME '12:34:56.123456'",
            (12 * 3600 + 34 * 60 + 56) * N + 123_456_000,
        ),
        ("SELECT TIME '23:59:59'", 86_399 * N),
        ("SELECT TIME '23:59:60'", 0),
        ("SELECT TIME '23:59:60.5'", 0),
        ("SELECT TIME '00:00:60'", 60 * N),
    ] {
        let dump = resolved(sql);
        assert!(
            dump.contains(&format!("Literal(Time({nanos}), has_explicit_type) [TIME]")),
            "for `{sql}`:\n{dump}"
        );
    }

    for (sql, days, nanos) in [
        ("SELECT DATETIME '2016-01-02 03:04:05.123456'", 16_802, {
            (3 * 3600 + 4 * 60 + 5) * N + 123_456_000
        }),
        ("SELECT DATETIME '2020-01-01'", 18_262, 0),
        ("SELECT DATETIME '2020-01-01T00:00:00'", 18_262, 0),
        ("SELECT DATETIME '2020-01-01t00:00:00'", 18_262, 0),
        ("SELECT DATETIME '2020-01-01 23:59:60'", 18_263, 0),
        ("SELECT DATETIME '2020-01-01 00:00:60'", 18_262, 60 * N),
        ("SELECT DATETIME '0001-01-01 00:00:00'", -719_162, 0),
        (
            "SELECT DATETIME '9999-12-31 23:59:59.999999'",
            2_932_896,
            86_399 * N + 999_999_000,
        ),
    ] {
        let dump = resolved(sql);
        assert!(
            dump.contains(&format!(
                "Literal(Datetime {{ days: {days}, nanos: {nanos} }}, has_explicit_type) [DATETIME]"
            )),
            "for `{sql}`:\n{dump}"
        );
    }
}

#[test]
fn a_decimal_literal_resolves_to_its_canonical_image() {
    for (sql, image) in [
        ("SELECT NUMERIC '.1'", "0.1"),
        ("SELECT NUMERIC '1.'", "1"),
        ("SELECT NUMERIC '1e12'", "1000000000000"),
        ("SELECT NUMERIC '1.1e12'", "1100000000000"),
        ("SELECT NUMERIC '  123  '", "123"),
        ("SELECT NUMERIC '0000124'", "124"),
        ("SELECT NUMERIC '127.0000'", "127"),
        ("SELECT NUMERIC '4.60'", "4.6"),
        ("SELECT NUMERIC '-.5'", "-0.5"),
        ("SELECT NUMERIC '.5e1'", "5"),
        ("SELECT NUMERIC '1e-9'", "0.000000001"),
        ("SELECT NUMERIC '-0'", "0"),
        ("SELECT NUMERIC '0e999999999999999999999'", "0"),
        (
            "SELECT NUMERIC '99999999999999999999999999999.999999999'",
            "99999999999999999999999999999.999999999",
        ),
        (
            "SELECT NUMERIC '-99999999999999999999999999999.999999999'",
            "-99999999999999999999999999999.999999999",
        ),
        (
            "SELECT BIGNUMERIC '578960446186580977117854925043439539266.34992332820282019728792003956564819967'",
            "578960446186580977117854925043439539266.34992332820282019728792003956564819967",
        ),
        (
            "SELECT BIGNUMERIC '-578960446186580977117854925043439539266.34992332820282019728792003956564819968'",
            "-578960446186580977117854925043439539266.34992332820282019728792003956564819968",
        ),
        (
            "SELECT BIGNUMERIC '1e-38'",
            "0.00000000000000000000000000000000000001",
        ),
        ("SELECT BIGDECIMAL '2.50'", "2.5"),
        ("SELECT DECIMAL '1.10'", "1.1"),
    ] {
        let dump = resolved(sql);
        assert!(
            dump.contains(&format!("Literal(Decimal({image:?}), has_explicit_type)")),
            "for `{sql}`:\n{dump}"
        );
    }
}

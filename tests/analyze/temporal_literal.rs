use super::{assert_analysis_messages, assert_unsupported, err, err_with, resolved, resolved_with};
use bigquerysql::{
    AnalyzeOptions, Column, Error, SimpleCatalog, SimpleTable, TimeZone, Type, ZoneOffset,
};
use bigquerysql::{analyze, analyze_with};
use std::sync::Arc;

#[test]
fn a_date_literal_resolves_and_the_rest_of_the_family_is_beside_it() {
    assert!(
        resolved("SELECT DATE '2014-01-01' AS d")
            .contains("d#1 := Literal(Date(16071), has_explicit_type) [DATE]")
    );
    for (sql, days) in [
        ("SELECT DATE '1970-01-01' AS d", 0),
        ("SELECT DATE '0001-01-01' AS d", -719_162),
        ("SELECT DATE '9999-12-31' AS d", 2_932_896),
        ("SELECT DATE '2020-1-1' AS d", 18_262),
        ("SELECT DATE '2020-02-29' AS d", 18_321),
    ] {
        assert!(
            resolved(sql).contains(&format!("Literal(Date({days}), has_explicit_type) [DATE]")),
            "{sql}"
        );
    }
    for sql in [
        "SELECT DATE '2020-13-01'",
        "SELECT DATE 'garbage'",
        "SELECT DATE '2020-01-01 12:00:00'",
        "SELECT DATE '2021-02-29'",
        "SELECT DATE '999-01-01'",
        "SELECT DATE ' 2020-01-01'",
        "SELECT DATE '2020-01-01 '",
        "SELECT DATE '0000-12-31'",
    ] {
        let e = err(sql);
        assert!(
            matches!(&e, Error::Analysis { message, .. } if message == "Invalid DATE literal"),
            "{sql}: {e:?}"
        );
    }
    assert_eq!(
        resolved("SELECT CAST('2014-01-01' AS DATE) AS d"),
        resolved("SELECT DATE '2014-01-01' AS d")
    );
    assert!(resolved("SELECT CAST('garbage' AS DATE) AS d").contains("Cast(Literal(String("));
    assert!(resolved(
        r#"SELECT JSON '{"b":1,"a":2,"nested":{"z":0,"y":1},"a":9}' AS j"#
    )
    .contains(
        r#"j#1 := Literal(Json("{\"a\":2,\"b\":1,\"nested\":{\"y\":1,\"z\":0}}"), has_explicit_type) [JSON]"#
    ));
    for (sql, normalized) in [
        ("SELECT JSON 'true' AS j", "true"),
        ("SELECT JSON 'null' AS j", "null"),
        ("SELECT JSON '\u{feff}1' AS j", "1"),
        ("SELECT JSON '[1, 2, 3]' AS j", "[1,2,3]"),
        ("SELECT JSON '456.0' AS j", "456.0"),
        ("SELECT JSON '1e-6' AS j", "1e-06"),
        ("SELECT JSON '1e20' AS j", "1e+20"),
        ("SELECT JSON '1e23' AS j", "9.999999999999999e+22"),
        ("SELECT JSON '-0' AS j", "0"),
        ("SELECT JSON '-0.0' AS j", "-0.0"),
    ] {
        assert!(
            resolved(sql).contains(&format!(
                "Literal(Json(\"{normalized}\"), has_explicit_type)"
            )),
            "{sql}"
        );
    }
    for (sql, message) in [
        (
            "SELECT JSON 't'",
            "Invalid JSON literal: syntax error while parsing value - invalid literal; last read: \
             't'",
        ),
        (
            "SELECT JSON '{'",
            "Invalid JSON literal: syntax error while parsing object key - unexpected end of \
             input; expected string literal",
        ),
        (
            "SELECT JSON '[tru]'",
            "Invalid JSON literal: syntax error while parsing value - invalid literal; last read: \
             '[tru]'",
        ),
        (
            r#"SELECT JSON '{"a":}'"#,
            "Invalid JSON literal: syntax error while parsing value - unexpected '}'; expected \
             '[', '{', or a literal",
        ),
        (
            r#"SELECT JSON r'"\q"'"#,
            "Invalid JSON literal: syntax error while parsing value - invalid string: forbidden \
             character after backslash; last read: '\"\\q'",
        ),
        (
            r#"SELECT JSON r'"\u12x4"'"#,
            "Invalid JSON literal: syntax error while parsing value - invalid string: '\\u' must \
             be followed by 4 hex digits; last read: '\"\\u12x'",
        ),
        (
            "SELECT JSON ''",
            "Invalid JSON literal: attempting to parse an empty input; check that your input \
             string or stream contains the expected JSON",
        ),
    ] {
        let e = err(sql);
        assert!(
            matches!(&e, Error::Analysis { message: actual, .. } if actual == message),
            "{sql}: {e:?}"
        );
    }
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
        assert!(resolved(sql).contains(&at(picos)), "{sql}");
    }

    for sql in [
        "SELECT TIMESTAMP '2020-01-01 00:00:00.1234567'",
        "SELECT TIMESTAMP '2020-01-01 UTC'",
        "SELECT TIMESTAMP '2020-01-01 00:00:00 +05:30'",
        "SELECT TIMESTAMP '2020-01-01 00:00:00Z '",
        "SELECT TIMESTAMP '10000-01-01 00:00:00Z'",
        "SELECT TIMESTAMP '0000-12-31 23:59:59Z'",
        "SELECT TIMESTAMP '2020-01-01 00:00:00+15:00'",
        "SELECT TIMESTAMP '2020-01-01 00:00:00+14:01'",
        "SELECT TIMESTAMP '2020-13-01 00:00:00Z'",
        "SELECT TIMESTAMP 'garbage'",
    ] {
        let e = err(sql);
        assert!(
            matches!(&e, Error::Analysis { message, .. } if message == "Invalid TIMESTAMP literal"),
            "{sql}: {e:?}"
        );
    }
    assert!(
        resolved("SELECT TIMESTAMP '2020-01-01 00:00:00+14:00'")
            .contains(&at(NEW_YEAR_2020 - 14 * 3600 * P))
    );

    assert_unsupported(&["SELECT TIMESTAMP '2020-01-01 00:00:00 America/Los_Angeles'"]);
    let la = AnalyzeOptions::default()
        .with_default_time_zone(TimeZone::parse("America/Los_Angeles").expect("a legal setting"));
    let e = analyze_with("SELECT TIMESTAMP '2020-01-01'", &SimpleCatalog::new(), &la)
        .expect_err("a named default zone cannot be computed");
    assert!(matches!(e, Error::Unsupported { .. }), "{e:?}");
    assert!(
        analyze_with(
            "SELECT TIMESTAMP '2020-01-01 00:00:00Z' AS t",
            &SimpleCatalog::new(),
            &la
        )
        .expect("a written zone needs no default")
        .into_statement()
        .debug_string()
        .contains(&at(NEW_YEAR_2020))
    );
    let plus_two = AnalyzeOptions::default()
        .with_default_time_zone(TimeZone::parse("+02:00").expect("an offset zone"));
    assert!(
        analyze_with(
            "SELECT TIMESTAMP '2020-01-01' AS t",
            &SimpleCatalog::new(),
            &plus_two
        )
        .expect("a fixed default computes")
        .into_statement()
        .debug_string()
        .contains(&at(NEW_YEAR_2020 - 2 * 3600 * P))
    );

    for (options, expect) in [
        (&plus_two, NEW_YEAR_2020 - 2 * 3600 * P),
        (&AnalyzeOptions::default(), NEW_YEAR_2020),
    ] {
        assert!(
            analyze_with(
                "SELECT CAST('2020-01-01' AS TIMESTAMP) AS t",
                &SimpleCatalog::new(),
                options
            )
            .expect("a fixed default computes")
            .into_statement()
            .debug_string()
            .contains(&at(expect))
        );
    }
    let e = analyze_with(
        "SELECT CAST('2020-01-01' AS TIMESTAMP)",
        &SimpleCatalog::new(),
        &la,
    )
    .expect_err("a named default zone cannot be computed");
    assert!(matches!(e, Error::Unsupported { .. }), "{e:?}");
    assert_unsupported(&["SELECT CAST('2020-01-01 00:00:00 America/New_York' AS TIMESTAMP)"]);

    let instants = SimpleCatalog::new().with_table(SimpleTable::new(
        "instants",
        vec![Column::new("ts", Type::Timestamp)],
    ));
    let sql = "SELECT ts = '2020-01-01' FROM instants";
    let e = analyze_with(sql, &instants, &la).expect_err("a named default zone cannot be computed");
    assert_eq!(
        e,
        Error::Unsupported {
            feature: "a constant `CAST` to TIMESTAMP in the time zone `America/Los_Angeles` (a \
                      named zone's offsets are the IANA database's, which this emulator ships \
                      none of; `UTC` and every fixed offset fold)"
                .into()
        },
        "`{sql}` reaches the fold through the implicit STRING-literal coercion `$equal` unifies \
         to, not through a written CAST, and a declined fold there is the zone-database refusal \
         rather than a cast failure",
    );
    assert!(
        analyze_with(sql, &instants, &plus_two).is_ok(),
        "`{sql}` folds under a fixed offset",
    );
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
fn a_supplied_resolver_folds_the_named_zone_this_crate_ships_no_database_for() {
    const P: i128 = 1_000_000_000_000;
    let la = || {
        AnalyzeOptions::default()
            .with_default_time_zone(TimeZone::parse("America/Los_Angeles").expect("a legal zone"))
    };
    let resolved_la = la().with_time_zone_offsets(Arc::new(LosAngelesOnly));

    let christmas = format!(
        "Literal(Timestamp({}), has_explicit_type) [TIMESTAMP]",
        1_230_247_800 * P
    );
    for sql in [
        "SELECT CAST('2008-12-25 15:30:00' AS TIMESTAMP) AS t",
        "SELECT TIMESTAMP '2008-12-25 15:30:00' AS t",
    ] {
        assert!(
            resolved_with(sql, &resolved_la).contains(&christmas),
            "{sql}: `2008-12-25 15:30:00` in America/Los_Angeles is 2008-12-25 23:30:00 UTC, \
             BigQuery's own documented example",
        );
        assert!(
            matches!(err_with(sql, &la()), Error::Unsupported { .. }),
            "{sql}: with no resolver supplied the answer is still the porting frontier",
        );
    }

    for options in [&resolved_la, &la()] {
        assert!(
            resolved_with("SELECT TIMESTAMP('2008-12-25 15:30:00') AS t", options).contains(
                r#"t#1 := timestamp(Literal(String("2008-12-25 15:30:00")) [STRING]) [TIMESTAMP]"#
            ),
            "`TIMESTAMP(STRING)` is a signature match with no coercion, so it reaches no fold \
             and reads no zone at analysis whatever the default is",
        );
    }

    assert!(
        resolved_with(
            "SELECT CAST(TIMESTAMP '2024-07-01 12:00:00-07' AS STRING) AS t",
            &resolved_la,
        )
        .contains(r#"Literal(String("2024-07-01 12:00:00-07"), has_explicit_type) [STRING]"#),
        "a TIMESTAMP renders in the offset the zone was in at that instant, daylight saving \
         included",
    );

    let safe = resolved_with(
        "SELECT SAFE_CAST('2024-01-05 09:30:00 Bad/Zone' AS TIMESTAMP) AS t",
        &resolved_la,
    );
    assert!(
        safe.contains("t#1 := Literal(Null, has_explicit_type) [TIMESTAMP]"),
        "a zone name the host has never heard of is an ordinary cast failure, which SAFE_CAST \
         answers with NULL:\n{safe}",
    );
    let hard_cast = resolved_with(
        "SELECT CAST('2024-01-05 09:30:00 Bad/Zone' AS TIMESTAMP) AS t",
        &resolved_la,
    );
    assert!(
        hard_cast.contains("Cast(Literal(String(\"2024-01-05 09:30:00 Bad/Zone\")) [STRING])"),
        "the same failure leaves a plain CAST for the executor to raise `Invalid time zone` \
         over, rather than being decided here:\n{hard_cast}",
    );
    let e = err_with(
        "SELECT TIMESTAMP '2024-01-05 09:30:00 Bad/Zone'",
        &resolved_la,
    );
    assert!(
        matches!(&e, Error::Analysis { message, .. } if message == "Invalid TIMESTAMP literal"),
        "a literal the host cannot place is an analysis rejection in the reference's words, \
         never `Unsupported`: {e:?}",
    );
    assert!(
        matches!(
            err_with("SELECT TIMESTAMP '2024-01-05 09:30:00 Bad/Zone'", &la()),
            Error::Unsupported { .. }
        ),
        "and with no resolver the same literal is still the porting frontier, because nothing \
         here can tell a real name from a bogus one",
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
        assert!(resolved(&sql).contains(&image(expected)), "{sql}");
    }

    for sql in [
        "SELECT SAFE_CAST(DATE '2020-01-01' AS STRING)",
        "SELECT SAFE_CAST(TIMESTAMP '2020-01-01 00:00:00+00' AS STRING)",
    ] {
        assert!(!resolved(sql).contains("Cast("), "{sql}");
    }

    let la = AnalyzeOptions::default()
        .with_default_time_zone(TimeZone::parse("America/Los_Angeles").expect("a legal setting"));
    let e = analyze_with(
        "SELECT CAST(TIMESTAMP '2020-01-01 00:00:00+00' AS STRING)",
        &SimpleCatalog::new(),
        &la,
    )
    .expect_err("a named zone has no offsets here");
    assert!(matches!(e, Error::Unsupported { .. }), "{e:?}");
    for sql in [
        "SELECT CAST(DATE '2020-01-01' AS STRING) AS c",
        "SELECT CAST(TIME '12:34:56' AS STRING) AS c",
        "SELECT CAST(DATETIME '2020-01-01 12:34:56' AS STRING) AS c",
    ] {
        assert!(
            !analyze_with(sql, &SimpleCatalog::new(), &la)
                .expect("a civil rendering takes no zone")
                .into_statement()
                .debug_string()
                .contains("Cast("),
            "{sql}"
        );
    }

    let minus_eight = AnalyzeOptions::default()
        .with_default_time_zone(TimeZone::parse("-08:00").expect("an offset zone"));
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
        assert!(
            resolved_with(&sql, &minus_eight).contains(&image(&format!("2012-02-29 {expected}"))),
            "{sql}"
        );
    }
    assert!(
        resolved_with("SELECT CAST(DATE '2012-02-29' AS STRING)", &minus_eight)
            .contains(&image("2012-02-29"))
    );
}

#[test]
fn the_fold_environment_reads_the_configured_language_and_not_a_hardcoded_one() {
    for (sql, ty) in [
        (
            "SELECT CAST('2020-01-01 00:00:00.1234567890+00' AS TIMESTAMP)",
            "TIMESTAMP",
        ),
        (
            "SELECT CAST('2020-01-01 00:00:00.1234567' AS DATETIME)",
            "DATETIME",
        ),
        ("SELECT CAST('00:00:00.1234567' AS TIME)", "TIME"),
    ] {
        let bigquery = resolved(sql);
        assert!(
            bigquery.contains("Cast(Literal(String("),
            "{ty} should keep its Cast: {bigquery}"
        );
    }
    for sql in [
        "SELECT CAST('2020-01-01 00:00:00.123456+00' AS TIMESTAMP)",
        "SELECT CAST('2020-01-01 00:00:00.123456' AS DATETIME)",
        "SELECT CAST('00:00:00.123456' AS TIME)",
    ] {
        let bigquery = resolved(sql);
        assert!(!bigquery.contains("Cast("), "{sql}: {bigquery}");
    }
    for sql in [
        "SELECT MIN(a) FROM (SELECT [1,2] AS a)",
        "SELECT RANK() OVER (ORDER BY a) FROM (SELECT [1,2] AS a)",
    ] {
        let refused =
            analyze(sql, &SimpleCatalog::new()).expect_err("BigQuery has no ARRAY_ORDERING");
        assert!(
            matches!(&refused, Error::Analysis { message, .. } if message.contains("ARRAY")),
            "{sql}: {refused:?}"
        );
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
        assert!(
            resolved(sql).contains(&format!("Literal(Time({nanos}), has_explicit_type) [TIME]")),
            "{sql}"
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
        assert!(
            resolved(sql).contains(&format!(
                "Literal(Datetime {{ days: {days}, nanos: {nanos} }}, has_explicit_type) [DATETIME]"
            )),
            "{sql}"
        );
    }

    for (sql, spelling) in [
        ("SELECT TIME '00:00:00.1234567'", "TIME"),
        ("SELECT DATETIME '2020-01-01 00:00:00.1234567'", "DATETIME"),
        ("SELECT DATETIME '2020-01-01 00:00:00 UTC'", "DATETIME"),
        ("SELECT DATETIME '2020-01-01 00:00:00Z'", "DATETIME"),
        ("SELECT DATETIME '02020-01-01 00:00:00'", "DATETIME"),
        ("SELECT DATETIME '9999-12-31 23:59:60'", "DATETIME"),
        ("SELECT TIME '24:00:00'", "TIME"),
        ("SELECT TIME '12:34'", "TIME"),
        ("SELECT TIME '12:34:56 '", "TIME"),
        ("SELECT DATETIME '2020-02-30 00:00:00'", "DATETIME"),
        ("SELECT TIME 'garbage'", "TIME"),
    ] {
        let e = err(sql);
        assert!(
            matches!(&e, Error::Analysis { message, .. } if *message == format!("Invalid {spelling} literal")),
            "{sql}: {e:?}"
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
        assert!(
            resolved(sql).contains(&format!("Literal(Decimal({image:?}), has_explicit_type)")),
            "{sql}\n{}",
            resolved(sql)
        );
    }
}

#[test]
fn a_decimal_literal_names_the_word_the_query_wrote() {
    assert_analysis_messages(&[
        ("SELECT NUMERIC 'abc'", r#"Invalid NUMERIC literal: "abc""#),
        ("SELECT DECIMAL 'abc'", r#"Invalid DECIMAL literal: "abc""#),
        (
            "SELECT BIGNUMERIC 'abc'",
            r#"Invalid BIGNUMERIC literal: "abc""#,
        ),
        (
            "SELECT BIGDECIMAL 'abc'",
            r#"Invalid BIGDECIMAL literal: "abc""#,
        ),
        ("SELECT numeric 'abc'", r#"Invalid NUMERIC literal: "abc""#),
        ("SELECT NUMERIC ''", r#"Invalid NUMERIC literal: """#),
        (
            "SELECT NUMERIC '\x07'",
            r#"Invalid NUMERIC literal: "\x07""#,
        ),
        (r#"SELECT NUMERIC '"1'"#, r#"Invalid NUMERIC literal: '"1'"#),
        (
            "SELECT NUMERIC '1.5555555555'",
            r#"Invalid NUMERIC literal: "1.5555555555""#,
        ),
        (
            "SELECT NUMERIC '100000000000000000000000000000'",
            r#"Invalid NUMERIC literal: "100000000000000000000000000000""#,
        ),
        (
            "SELECT NUMERIC '- 100'",
            r#"Invalid NUMERIC literal: "- 100""#,
        ),
        ("SELECT NUMERIC '.'", r#"Invalid NUMERIC literal: ".""#),
        (
            "SELECT NUMERIC '0x123abc'",
            r#"Invalid NUMERIC literal: "0x123abc""#,
        ),
        ("SELECT NUMERIC '1e'", r#"Invalid NUMERIC literal: "1e""#),
        (
            "SELECT NUMERIC '1e1e1'",
            r#"Invalid NUMERIC literal: "1e1e1""#,
        ),
        (
            "SELECT NUMERIC '1e-10'",
            r#"Invalid NUMERIC literal: "1e-10""#,
        ),
        (
            "SELECT BIGNUMERIC '1e-39'",
            r#"Invalid BIGNUMERIC literal: "1e-39""#,
        ),
        (
            "SELECT NUMERIC '1e999999999999999999999'",
            r#"Invalid NUMERIC literal: "1e999999999999999999999""#,
        ),
        (
            "SELECT BIGNUMERIC '578960446186580977117854925043439539266.34992332820282019728792003956564819968'",
            r#"Invalid BIGNUMERIC literal: "578960446186580977117854925043439539266.34992332820282019728792003956564819968""#,
        ),
        (
            "SELECT BIGNUMERIC '-578960446186580977117854925043439539266.34992332820282019728792003956564819969'",
            r#"Invalid BIGNUMERIC literal: "-578960446186580977117854925043439539266.34992332820282019728792003956564819969""#,
        ),
    ]);
}

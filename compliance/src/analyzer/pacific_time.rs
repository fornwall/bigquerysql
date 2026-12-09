//! `America/Los_Angeles`, the default time zone GoogleSQL's analyzer tests record their trees
//! in (`AnalyzerOptions` defaults to it, analyzer_options.cc:329).
//!
//! The front end carries no time zone database, so the harness supplies this zone's offsets,
//! transcribed from the IANA rules for the zone (tzdata `northamerica`): local mean time until
//! 1883, then Pacific time under the US rules to 1945, California's rules to 1966, and the US
//! rules since. Every other zone name is unknown here.

use bigquerysql::{TimeZone, TimeZoneOffsets, ZoneOffset};

const ZONE: &str = "America/Los_Angeles";

/// The default time zone of GoogleSQL's analyzer tests.
pub(super) fn default_time_zone() -> TimeZone {
    TimeZone::parse(ZONE).expect("a zone name parses")
}

const HOUR: i64 = 3600;
const DAY: i64 = 24 * HOUR;
const LOCAL_MEAN_TIME: i32 = -(7 * 3600 + 52 * 60 + 58);
const STANDARD: i32 = -8 * 3600;
const DAYLIGHT: i32 = -7 * 3600;
/// 1883-11-18 20:00 UTC, when standard time began.
const STANDARD_TIME_BEGAN: i64 = -2_717_640_000;

/// The offsets of `America/Los_Angeles`.
#[derive(Debug)]
pub(super) struct PacificTime;

impl TimeZoneOffsets for PacificTime {
    fn offset_at_instant(&self, zone: &str, seconds_since_epoch: i64) -> ZoneOffset {
        if zone != ZONE {
            return ZoneOffset::NoSuchZone;
        }
        let year = civil_year(seconds_since_epoch);
        let offset = transitions_around(year)
            .rev()
            .find(|&(at, _)| at <= seconds_since_epoch)
            .map_or_else(
                || offset_before_transitions_around(year),
                |(_, offset)| offset,
            );
        ZoneOffset::SecondsEastOfUtc(offset)
    }

    fn pre_transition_offset_at_civil_second(
        &self,
        zone: &str,
        civil_seconds_since_epoch: i64,
    ) -> ZoneOffset {
        if zone != ZONE {
            return ZoneOffset::NoSuchZone;
        }
        // A transition at `at` from `before` to `after` takes effect on the civil clock at
        // `at + max(before, after)`: a civil time a spring-forward skips or a fall-back repeats
        // lies before that, and so reads with the offset in effect before the transition.
        let year = civil_year(civil_seconds_since_epoch);
        let mut offset = offset_before_transitions_around(year);
        for (at, after) in transitions_around(year) {
            if civil_seconds_since_epoch < at + i64::from(offset.max(after)) {
                break;
            }
            offset = after;
        }
        ZoneOffset::SecondsEastOfUtc(offset)
    }
}

/// The zone's transitions from three years before `year` to the year after, as the instant
/// each takes effect and the offset after it, in order. Three years back reaches the start of
/// the war time that ran from 1942 to 1945.
fn transitions_around(year: i64) -> impl DoubleEndedIterator<Item = (i64, i32)> {
    (year - 3..=year + 1)
        .flat_map(transitions_in)
        .collect::<Vec<_>>()
        .into_iter()
}

/// The offset in effect before the first of [`transitions_around`]`(year)`: local mean time
/// while that window reaches back to 1883 or earlier, and standard time after.
fn offset_before_transitions_around(year: i64) -> i32 {
    if year - 3 <= 1883 {
        LOCAL_MEAN_TIME
    } else {
        STANDARD
    }
}

/// The transitions in `year`, in order. A transition happens at a local wall-clock time: one
/// at 2:00 standard time is 10:00 UTC, and one at 2:00 daylight time is 09:00 UTC.
fn transitions_in(year: i64) -> Vec<(i64, i32)> {
    let at = |day: i64, hour_utc: i64| day * DAY + hour_utc * HOUR;
    let daylight_from_2am = |day: i64| (at(day, 10), DAYLIGHT);
    let standard_from_2am = |day: i64| (at(day, 9), STANDARD);
    match year {
        1883 => vec![(STANDARD_TIME_BEGAN, STANDARD)],
        1918 | 1919 => vec![
            daylight_from_2am(last_sunday(year, 3)),
            standard_from_2am(last_sunday(year, 10)),
        ],
        // War time from 1942-02-09, then peace time, both an hour ahead, until 1945-09-30.
        1942 => vec![daylight_from_2am(days_from_civil(1942, 2, 9))],
        1945 => vec![standard_from_2am(days_from_civil(1945, 9, 30))],
        // California's rules: 1948-03-14 02:01 to 1949-01-01 02:00, then from 1:00 on the last
        // Sunday of April to the last Sunday of September until 1961 and of October after.
        1948 => vec![(at(days_from_civil(1948, 3, 14), 10) + 60, DAYLIGHT)],
        1949 => vec![standard_from_2am(days_from_civil(1949, 1, 1))],
        1950..=1966 => vec![
            (at(last_sunday(year, 4), 9), DAYLIGHT),
            standard_from_2am(last_sunday(year, if year <= 1961 { 9 } else { 10 })),
        ],
        1967..=2006 => {
            let start = match year {
                1974 => days_from_civil(1974, 1, 6),
                1975 => last_sunday(1975, 2),
                1987.. => sunday_on_or_after(year, 4, 1),
                _ => last_sunday(year, 4),
            };
            vec![
                daylight_from_2am(start),
                standard_from_2am(last_sunday(year, 10)),
            ]
        }
        2007.. => vec![
            daylight_from_2am(sunday_on_or_after(year, 3, 8)),
            standard_from_2am(sunday_on_or_after(year, 11, 1)),
        ],
        _ => Vec::new(),
    }
}

/// The proleptic Gregorian year that holds `seconds` since 1970-01-01, read as UTC.
fn civil_year(seconds: i64) -> i64 {
    let days = seconds.div_euclid(DAY);
    // Howard Hinnant's civil_from_days, keeping only the year.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    yoe + era * 400 + i64::from(month <= 2)
}

/// Days since 1970-01-01 of a proleptic Gregorian date (Howard Hinnant's days_from_civil).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let yoe = year - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// 0 for Sunday through 6 for Saturday; 1970-01-01 was a Thursday.
fn weekday(days: i64) -> i64 {
    (days + 4).rem_euclid(7)
}

fn sunday_on_or_after(year: i64, month: i64, day: i64) -> i64 {
    let days = days_from_civil(year, month, day);
    days + (7 - weekday(days)) % 7
}

fn last_sunday(year: i64, month: i64) -> i64 {
    let first_of_next = if month == 12 {
        days_from_civil(year + 1, 1, 1)
    } else {
        days_from_civil(year, month + 1, 1)
    };
    let last = first_of_next - 1;
    last - weekday(last)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offset(utc: &str) -> i32 {
        let (date, time) = utc.split_once(' ').unwrap();
        let [y, m, d]: [i64; 3] = date
            .split('-')
            .map(|p| p.parse().unwrap())
            .collect::<Vec<_>>()
            .try_into()
            .unwrap();
        let [h, mi]: [i64; 2] = time
            .split(':')
            .map(|p| p.parse().unwrap())
            .collect::<Vec<_>>()
            .try_into()
            .unwrap();
        let instant = days_from_civil(y, m, d) * DAY + h * HOUR + mi * 60;
        match PacificTime.offset_at_instant(ZONE, instant) {
            ZoneOffset::SecondsEastOfUtc(seconds) => seconds / 3600,
            ZoneOffset::NoSuchZone => panic!("the zone is known"),
        }
    }

    #[test]
    fn transitions_follow_the_rules_of_each_era() {
        for (utc, hours) in [
            ("1883-11-18 19:59", -7), // local mean time, -7:52:58
            ("1883-11-18 20:00", -8),
            ("1918-03-31 10:00", -7),
            ("1918-10-27 09:00", -8),
            ("1930-07-01 00:00", -8),
            ("1943-07-01 00:00", -7),
            ("1945-09-30 08:59", -7),
            ("1945-09-30 09:00", -8),
            ("1948-03-14 10:01", -7),
            ("1948-12-31 23:00", -7),
            ("1949-01-01 09:00", -8),
            ("1961-09-24 08:59", -7),
            ("1961-09-24 09:00", -8),
            ("1974-01-06 10:00", -7),
            ("1999-04-04 09:59", -8),
            ("1999-04-04 10:00", -7),
            ("2012-02-29 09:23", -8),
            ("2024-03-10 10:00", -7),
            ("2024-11-03 08:59", -7),
            ("2024-11-03 09:00", -8),
            ("9999-07-01 00:00", -7),
        ] {
            assert_eq!(offset(utc), hours, "at {utc} UTC");
        }
    }

    #[test]
    fn a_skipped_or_repeated_civil_time_reads_with_the_earlier_offset() {
        let civil = |d: i64, h: i64, m: i64| d * DAY + h * HOUR + m * 60;
        let spring = days_from_civil(2024, 3, 10);
        let autumn = days_from_civil(2024, 11, 3);
        for (at, hours) in [
            (civil(spring, 1, 59), -8),
            (civil(spring, 2, 30), -8),
            (civil(spring, 3, 0), -7),
            (civil(autumn, 0, 59), -7),
            (civil(autumn, 1, 30), -7),
            (civil(autumn, 2, 0), -8),
        ] {
            assert_eq!(
                PacificTime.pre_transition_offset_at_civil_second(ZONE, at),
                ZoneOffset::SecondsEastOfUtc(hours * 3600),
            );
        }
    }

    #[test]
    fn other_zones_are_unknown() {
        assert_eq!(
            PacificTime.offset_at_instant("Asia/Kolkata", 0),
            ZoneOffset::NoSuchZone
        );
    }
}

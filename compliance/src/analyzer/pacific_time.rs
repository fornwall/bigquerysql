//! `America/Los_Angeles`, the default time zone of GoogleSQL's analyzer tests
//! (analyzer_options.cc:329).
//!
//! The front end has no time zone database. The offsets here follow the IANA rules for the zone
//! (tzdata `northamerica`): local mean time until 1883, then Pacific time under the US rules to
//! 1945, California's rules to 1966, and the US rules since.

use std::sync::LazyLock;

use bigquerysql::encoding::civil::days_from_civil;
use bigquerysql::{TimeZone, TimeZoneOffsets, ZoneOffset};

const ZONE: &str = "America/Los_Angeles";

/// The default time zone of GoogleSQL's analyzer tests.
pub(super) fn default_time_zone() -> TimeZone {
    TimeZone::parse(ZONE).expect("a zone name parses")
}

const LOCAL_MEAN_TIME: i32 = -(7 * 3600 + 52 * 60 + 58);
const STANDARD: i32 = -8 * 3600;
const DAYLIGHT: i32 = -7 * 3600;

struct Transition {
    seconds_since_epoch: i64,
    before: i32,
    after: i32,
}

static TRANSITIONS: LazyLock<Vec<Transition>> = LazyLock::new(|| {
    let mut offset = LOCAL_MEAN_TIME;
    let transition = |(seconds_since_epoch, after)| Transition {
        seconds_since_epoch,
        before: std::mem::replace(&mut offset, after),
        after,
    };
    let transitions = (1883..=9999).flat_map(transitions_in);
    transitions.map(transition).collect()
});

/// The offsets of `America/Los_Angeles`, the only zone it knows.
#[derive(Debug)]
pub(super) struct PacificTime;

fn offset_after(zone: &str, has_passed: impl Fn(&Transition) -> bool) -> ZoneOffset {
    if zone != ZONE {
        return ZoneOffset::NoSuchZone;
    }
    let passed = TRANSITIONS.partition_point(has_passed);
    let last = passed.checked_sub(1).map(|last| TRANSITIONS[last].after);
    ZoneOffset::SecondsEastOfUtc(last.unwrap_or(LOCAL_MEAN_TIME))
}

impl TimeZoneOffsets for PacificTime {
    fn offset_at_instant(&self, zone: &str, seconds_since_epoch: i64) -> ZoneOffset {
        offset_after(zone, |at| at.seconds_since_epoch <= seconds_since_epoch)
    }

    /// The clock skips or repeats the times up to `at + max(before, after)`, which have the
    /// offset before the transition.
    fn pre_transition_offset_at_civil_second(
        &self,
        zone: &str,
        civil_seconds_since_epoch: i64,
    ) -> ZoneOffset {
        offset_after(zone, |at| {
            let clock = at.seconds_since_epoch + i64::from(at.before.max(at.after));
            clock <= civil_seconds_since_epoch
        })
    }
}

/// The transitions in `year`, in order, with the offset after each. 2:00 is 10:00 UTC in standard
/// time and 09:00 UTC in daylight time.
fn transitions_in(year: i32) -> Vec<(i64, i32)> {
    let at = |day: i32, hour_utc: i64| i64::from(day) * 86_400 + hour_utc * 3600;
    let daylight_from_2am = |day| (at(day, 10), DAYLIGHT);
    let standard_from_2am = |day| (at(day, 9), STANDARD);
    // 1970-01-01 was a Thursday.
    let sunday_from = |month: u32, day| {
        let day = days_from_civil(year, month, day);
        day + (3 - day).rem_euclid(7)
    };
    let last_sunday = |month: u32| sunday_from(month + 1, 1) - 7;
    match year {
        1883 => vec![(at(days_from_civil(1883, 11, 18), 20), STANDARD)],
        1918 | 1919 => vec![
            daylight_from_2am(last_sunday(3)),
            standard_from_2am(last_sunday(10)),
        ],
        // War time from 1942-02-09, then peace time, both an hour ahead, until 1945-09-30.
        1942 => vec![daylight_from_2am(days_from_civil(1942, 2, 9))],
        1945 => vec![standard_from_2am(days_from_civil(1945, 9, 30))],
        // California's rules: 1948-03-14 02:01 to 1949-01-01 02:00, then from 1:00 on the last
        // Sunday of April to the last Sunday of September until 1961 and of October after.
        1948 => vec![(at(days_from_civil(1948, 3, 14), 10) + 60, DAYLIGHT)],
        1949 => vec![standard_from_2am(days_from_civil(1949, 1, 1))],
        1950..=1966 => vec![
            (at(last_sunday(4), 9), DAYLIGHT),
            standard_from_2am(last_sunday(if year <= 1961 { 9 } else { 10 })),
        ],
        1967..=2006 => {
            let start = match year {
                1974 => days_from_civil(1974, 1, 6),
                1975 => last_sunday(2),
                1987.. => sunday_from(4, 1),
                _ => last_sunday(4),
            };
            vec![daylight_from_2am(start), standard_from_2am(last_sunday(10))]
        }
        2007.. => vec![
            daylight_from_2am(sunday_from(3, 8)),
            standard_from_2am(sunday_from(11, 1)),
        ],
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bigquerysql::encoding::temporal::datetime_civil_nanos;

    fn seconds(datetime: &str) -> i64 {
        let nanos = datetime_civil_nanos(&format!("{datetime}:00")).expect(datetime);
        i64::try_from(nanos / 1_000_000_000).expect("in range")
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
            let ZoneOffset::SecondsEastOfUtc(offset) =
                PacificTime.offset_at_instant(ZONE, seconds(utc))
            else {
                panic!("the zone is known");
            };
            assert_eq!(offset / 3600, hours, "at {utc} UTC");
        }
    }

    #[test]
    fn a_skipped_or_repeated_civil_time_reads_with_the_earlier_offset() {
        for (civil, hours) in [
            ("2024-03-10 01:59", -8),
            ("2024-03-10 02:30", -8),
            ("2024-03-10 03:00", -7),
            ("2024-11-03 00:59", -7),
            ("2024-11-03 01:30", -7),
            ("2024-11-03 02:00", -8),
        ] {
            assert_eq!(
                PacificTime.pre_transition_offset_at_civil_second(ZONE, seconds(civil)),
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

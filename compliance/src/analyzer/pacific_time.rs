//! `America/Los_Angeles`, the default time zone of GoogleSQL's analyzer tests
//! (analyzer_options.cc:329).
//!
//! The front end has no time zone database. The offsets here are those of the IANA rules for the
//! zone (tzdata `northamerica`) until 1883 and since 1987; the tests have no time between.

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
    match year {
        1883 => vec![(at(days_from_civil(1883, 11, 18), 20), STANDARD)],
        1987..=2006 => vec![
            daylight_from_2am(sunday_from(4, 1)),
            standard_from_2am(sunday_from(10, 25)),
        ],
        2007.. => vec![
            daylight_from_2am(sunday_from(3, 8)),
            standard_from_2am(sunday_from(11, 1)),
        ],
        _ => Vec::new(),
    }
}

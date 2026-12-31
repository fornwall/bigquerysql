use super::{catalog, tree_with};
use bigquerysql::{AnalyzeOptions, Error, TimeZone};
use std::sync::Arc;

/// Analyzes the statement after `<default time zone>: `, where ` with offsets` after the zone
/// makes [`LosAngeles`] known.
pub(crate) fn tree(case: &str) -> Result<String, Error> {
    let (zone, sql) = case.split_once(": ").expect("a time zone and a statement");
    let zone_name = zone.trim_end_matches(" with offsets");
    let mut options = AnalyzeOptions {
        default_time_zone: TimeZone::parse(zone_name).expect("a legal zone"),
        ..AnalyzeOptions::default()
    };
    if zone != zone_name {
        options.time_zone_offsets = Some(Arc::new(LosAngeles));
    }
    tree_with(&catalog(), &options, sql)
}

/// The offsets of `America/Los_Angeles`, with the daylight saving time of 2024 alone.
#[derive(Debug)]
struct LosAngeles;

impl LosAngeles {
    /// The offset at `seconds`, `is_civil` if those are of the time that clocks in `zone` show.
    fn offset(zone: &str, seconds: i64, is_civil: bool) -> Option<i32> {
        const STANDARD: i32 = -8 * 3600;
        const DAYLIGHT: i32 = -7 * 3600;
        let mut offset = -(7 * 3600 + 52 * 60 + 58);
        for (began, next) in [
            (-2_717_640_000, STANDARD),
            (1_710_064_800, DAYLIGHT),
            (1_730_624_400, STANDARD),
        ] {
            // A skipped or repeated civil second takes the offset before the transition.
            let shown_past = if is_civil { offset.max(next) } else { 0 };
            if seconds >= began + i64::from(shown_past) {
                offset = next;
            }
        }
        (zone == "America/Los_Angeles").then_some(offset)
    }
}

impl bigquerysql::TimeZoneOffsets for LosAngeles {
    fn offset_at_instant(&self, zone: &str, seconds_since_epoch: i64) -> Option<i32> {
        Self::offset(zone, seconds_since_epoch, false)
    }

    fn pre_transition_offset_at_civil_second(&self, zone: &str, civil: i64) -> Option<i32> {
        Self::offset(zone, civil, true)
    }
}

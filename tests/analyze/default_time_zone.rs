use super::{catalog, tree_with};
use bigquerysql::{AnalyzeOptions, Error, TimeZone, ZoneOffset};
use std::sync::Arc;

/// Analyzes the statement after `<default time zone>: `, where ` with offsets` after the zone
/// makes [`LosAngeles`] known.
pub(crate) fn tree(case: &str) -> Result<String, Error> {
    let (zone, sql) = case.split_once(": ").expect("a time zone and a statement");
    let zone_name = zone.trim_end_matches(" with offsets");
    let mut options = AnalyzeOptions::default()
        .with_default_time_zone(TimeZone::parse(zone_name).expect("a legal zone"));
    if zone != zone_name {
        options = options.with_time_zone_offsets(Arc::new(LosAngeles));
    }
    tree_with(&catalog(), &options, sql)
}

/// The offsets of `America/Los_Angeles`, with the daylight saving time of 2024 alone.
#[derive(Debug)]
struct LosAngeles;

const PACIFIC_STANDARD: i32 = -8 * 3600;
const PACIFIC_DAYLIGHT: i32 = -7 * 3600;
const DAYLIGHT_BEGAN_2024: i64 = 1_710_064_800;
const DAYLIGHT_ENDED_2024: i64 = 1_730_624_400;

impl bigquerysql::TimeZoneOffsets for LosAngeles {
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

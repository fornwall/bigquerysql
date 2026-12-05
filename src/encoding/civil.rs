//! Proleptic Gregorian calendar arithmetic on days since 1970-01-01.

/// The `(year, month, day)` of `days` days after 1970-01-01, counting
/// backwards for negative `days`; years before 1 are astronomical (0 is 1 BC).
pub fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let day_of_era = z - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_piece = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_piece + 2) / 5 + 1;
    let month = if month_piece < 10 {
        month_piece + 3
    } else {
        month_piece - 9
    };
    (
        (year + i64::from(month <= 2)) as i32,
        month as u32,
        day as u32,
    )
}

/// The number of days from 1970-01-01 to `year-month-day`, the inverse of
/// [`civil_from_days`].
///
/// The date is not validated: an out-of-range `month` or `day` gives a
/// meaningless count.
pub fn days_from_civil(year: i32, month: u32, day: u32) -> i32 {
    let shifted_year = i64::from(year) - i64::from(month <= 2);
    let era = if shifted_year >= 0 {
        shifted_year
    } else {
        shifted_year - 399
    } / 400;
    let year_of_era = shifted_year - era * 400;
    let month_piece = i64::from(if month > 2 { month - 3 } else { month + 9 });
    let day_of_year = (153 * month_piece + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    (era * 146_097 + day_of_era - 719_468) as i32
}

/// The number of days in `month` (1 to 12) of `year`, or 0 for any other month.
pub fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::{civil_from_days, days_from_civil, days_in_month};

    const FIRST: i64 = -719_162 - 1;
    const LAST: i64 = 2_932_896 + 1;

    #[test]
    fn every_reachable_day_round_trips_and_every_month_ends_on_its_length() {
        assert_eq!(FIRST + 719_468, 305, "the era shift stays non-negative");
        let mut month_ends = 0;
        for days in FIRST..=LAST {
            let (y, m, d) = civil_from_days(days);
            assert_eq!(
                i64::from(days_from_civil(y, m, d)),
                days,
                "{y:04}-{m:02}-{d:02}"
            );
            let (next_y, next_m, _) = civil_from_days(days + 1);
            if days < LAST && (y, m) != (next_y, next_m) {
                assert_eq!(days_in_month(y, m), d, "{y:04}-{m:02}");
                month_ends += 1;
            }
        }
        assert_eq!(
            month_ends,
            1 + 9999 * 12,
            "0000-12 and every month of 0001 through 9999"
        );
        assert_eq!(civil_from_days(FIRST), (0, 12, 31));
        assert_eq!(civil_from_days(LAST), (10_000, 1, 1));
    }

    #[test]
    fn the_civil_calendar_reaches_every_day_an_i64_millisecond_count_falls_on() {
        const MILLIS_IN_DAY: i64 = 86_400_000;
        assert_eq!(
            civil_from_days(i64::MAX.div_euclid(MILLIS_IN_DAY)),
            (292_278_994, 8, 17)
        );
        assert_eq!(
            civil_from_days(i64::MIN.div_euclid(MILLIS_IN_DAY)),
            (-292_275_055, 5, 16)
        );
    }

    #[test]
    fn a_month_outside_the_calendar_has_no_days() {
        for month in [0, 13, u32::MAX] {
            assert_eq!(days_in_month(2020, month), 0, "{month}");
        }
    }
}

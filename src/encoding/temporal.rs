//! `DATE`, `TIME`, `DATETIME` and `TIMESTAMP` text: its fields, their counts of days or
//! microseconds, and BigQuery's canonical forms.

use super::civil::{civil_from_days, days_from_civil, days_in_month};
use super::take_char;
use std::fmt::Write as _;

/// The epoch day of 0001-01-01, the first `DATE`.
pub const MIN_EPOCH_DAY: i32 = -719_162;
/// The epoch day of 9999-12-31, the last `DATE`.
pub const MAX_EPOCH_DAY: i32 = 2_932_896;

const MIDNIGHT: TimeParts = TimeParts {
    hour: 0,
    minute: 0,
    second: 0,
    subsecond_micros: 0,
};
const UTC: &str = "UTC";

/// The fields of a written date.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DateParts {
    /// The year as written, four digits or five in a scanned timestamp.
    pub year: i32,
    /// The month, 1 to 12 once range-checked.
    pub month: u32,
    /// The day of the month, valid for the month once range-checked.
    pub day: u32,
}

/// The fields of a written time of day.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimeParts {
    /// The hour, 0 to 23 once range-checked.
    pub hour: i64,
    /// The minute, 0 to 59 once range-checked.
    pub minute: i64,
    /// The second, 0 to 60 once range-checked; 60 is a leap second.
    pub second: i64,
    /// The written fraction of a second, at most six digits, in microseconds.
    pub subsecond_micros: i64,
}

/// The fields of written timestamp text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimestampParts<'a> {
    /// The date.
    pub date: DateParts,
    /// The time of day; midnight when the text has none.
    pub time: TimeParts,
    /// `UTC` for `Z` or ` UTC`, otherwise the offset or zone name as written.
    pub zone: Option<&'a str>,
}

/// What [`parse_zone_offset`] read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZoneOffsetForm {
    /// A fixed offset, in seconds east of UTC.
    Offset(i32),
    /// An offset beyond `±14:00`.
    OutOfRange,
    /// Not an offset, such as a zone name.
    NotAnOffset,
}

/// Parses `YYYY-M-D`, a real calendar day.
pub fn parse_date(mut text: &str) -> Option<DateParts> {
    let date = scan_date(&mut text, 4)?;
    (text.is_empty() && date_fields_in_range(date)).then_some(date)
}

/// Parses `H:M:S[.F]`, with up to six fractional digits.
pub fn parse_time(mut text: &str) -> Option<TimeParts> {
    let time = scan_time(&mut text)?;
    (text.is_empty() && time_fields_in_range(time)).then_some(time)
}

/// Parses a date and, after ` `, `T` or `t`, a time, which defaults to midnight.
pub fn parse_datetime(mut text: &str) -> Option<(DateParts, TimeParts)> {
    let date = scan_date(&mut text, 4)?;
    let time = if text.is_empty() {
        MIDNIGHT
    } else {
        take_char(&mut text, [' ', 'T', 't'])?;
        parse_time(text)?
    };
    date_fields_in_range(date).then_some((date, time))
}

/// Splits a date with an optional time and zone into fields, whose ranges are not checked.
pub fn scan_timestamp(mut text: &str) -> Option<TimestampParts<'_>> {
    let date = scan_date(&mut text, 5)?;
    let mut time = MIDNIGHT;
    let mut zone = None;
    if !text.is_empty() {
        take_char(&mut text, [' ', 'T', 't'])?;
        if text.starts_with(|c: char| c.is_ascii_digit()) {
            time = scan_time(&mut text)?;
        } else if !text.starts_with(['+', '-']) || text.len() < 2 {
            return None;
        }
        if !text.is_empty() {
            zone = Some(parse_zone(text)?);
        }
    }
    Some(TimestampParts { date, time, zone })
}

/// Whether the date is a real calendar day and the fields of the time are in range.
pub fn timestamp_fields_in_range(parts: TimestampParts<'_>) -> bool {
    date_fields_in_range(parts.date) && time_fields_in_range(parts.time)
}

/// The epoch day of `date`, if it is a real calendar day in years 1 to 9999.
pub fn epoch_day(date: DateParts) -> Option<i32> {
    if !(1..=9999).contains(&date.year) || !date_fields_in_range(date) {
        return None;
    }
    Some(days_from_civil(date.year, date.month, date.day))
}

/// Reads an optionally `UTC`-prefixed fixed offset, `±H[H][[:]M[M]]`.
pub fn parse_zone_offset(text: &str) -> ZoneOffsetForm {
    let scan = || {
        let mut rest = text.trim_prefix(UTC);
        let is_west = rest.starts_with('-');
        take_char(&mut rest, ['+', '-'])?;
        let hours = take_number(&mut rest, 1, 2)?;
        let minutes = if rest.is_empty() {
            0
        } else {
            take_char(&mut rest, [':']);
            take_number(&mut rest, 1, 2)?
        };
        rest.is_empty().then_some((is_west, hours, minutes))
    };
    match scan() {
        None => ZoneOffsetForm::NotAnOffset,
        Some((_, hours, minutes)) if minutes > 59 || hours * 60 + minutes > 14 * 60 => {
            ZoneOffsetForm::OutOfRange
        }
        Some((is_west, hours, minutes)) => {
            let seconds = (hours * 60 + minutes) as i32 * 60;
            ZoneOffsetForm::Offset(if is_west { -seconds } else { seconds })
        }
    }
}

/// Takes `min` to `max` digits, few enough for a `u32`.
fn take_number(text: &mut &str, min: usize, max: usize) -> Option<u32> {
    let (mut value, mut length) = (0, 0);
    for byte in text.bytes().take(max) {
        let digit = byte.wrapping_sub(b'0');
        if digit > 9 {
            break;
        }
        value = value * 10 + u32::from(digit);
        length += 1;
    }
    *text = &text[length..];
    (length >= min).then_some(value)
}

fn scan_date(text: &mut &str, max_year_digits: usize) -> Option<DateParts> {
    let year = take_number(text, 4, max_year_digits)? as i32;
    take_char(text, ['-'])?;
    let month = take_number(text, 1, 2)?;
    take_char(text, ['-'])?;
    let day = take_number(text, 1, 2)?;
    Some(DateParts { year, month, day })
}

fn scan_time(text: &mut &str) -> Option<TimeParts> {
    let hour = take_number(text, 1, 2)?.into();
    take_char(text, [':'])?;
    let minute = take_number(text, 1, 2)?.into();
    take_char(text, [':'])?;
    let second = take_number(text, 1, 2)?.into();
    let subsecond_micros = if take_char(text, ['.']).is_some() {
        let length = text.len();
        let fraction = i64::from(take_number(text, 1, 6)?);
        fraction * 10_i64.pow(6 - (length - text.len()) as u32)
    } else {
        0
    };
    Some(TimeParts {
        hour,
        minute,
        second,
        subsecond_micros,
    })
}

/// Reads the nonempty rest of a timestamp after its date and time.
fn parse_zone(text: &str) -> Option<&str> {
    let text = match text.strip_prefix(" UTC") {
        Some("") => return Some(UTC),
        Some(rest) => rest,
        None => text,
    };
    match text.as_bytes()[0] {
        b'+' | b'-' => Some(text),
        b'Z' | b'z' => (text.len() == 1).then_some(UTC),
        b' ' => {
            let name = &text[1..];
            (!name.is_empty() && !name.starts_with(['+', '-'])).then_some(name)
        }
        _ => None,
    }
}

fn date_fields_in_range(date: DateParts) -> bool {
    (1..=12).contains(&date.month)
        && date.day >= 1
        && date.day <= days_in_month(date.year, date.month)
}

fn time_fields_in_range(time: TimeParts) -> bool {
    (0..=23).contains(&time.hour)
        && (0..=59).contains(&time.minute)
        && (0..=60).contains(&time.second)
}

const SECONDS_IN_DAY: i64 = 86_400;
/// Microseconds in a millisecond.
pub const MICROS_IN_MILLI: i64 = 1000;
/// Microseconds in a second.
pub const MICROS_IN_SECOND: i64 = 1_000_000;
pub(super) const MICROS_IN_MINUTE: i64 = 60 * MICROS_IN_SECOND;
/// Microseconds in an hour.
pub const MICROS_IN_HOUR: i64 = 60 * MICROS_IN_MINUTE;
/// Microseconds in a day.
pub const MICROS_IN_DAY: i64 = SECONDS_IN_DAY * MICROS_IN_SECOND;

/// The `DATETIME` and `TIMESTAMP` domains in microseconds since 1970-01-01: years 1 to 9999.
pub const MICROS: std::ops::RangeInclusive<i64> =
    MIN_EPOCH_DAY as i64 * MICROS_IN_DAY..=(MAX_EPOCH_DAY as i64 + 1) * MICROS_IN_DAY - 1;

/// Whole seconds since midnight; a leap second counts as the next minute's first.
fn seconds_of_day(time: TimeParts) -> i64 {
    time.hour * 3600 + time.minute * 60 + time.second
}

/// Whole seconds from 1970-01-01T00:00:00 to the civil date and time.
pub fn civil_seconds(date: DateParts, time: TimeParts) -> i64 {
    i64::from(days_from_civil(date.year, date.month, date.day)) * SECONDS_IN_DAY
        + seconds_of_day(time)
}

/// The microseconds since midnight of [`TIME` text](parse_time). BigQuery drops the fraction of a
/// leap second.
pub fn time_micros(text: &str) -> Option<i64> {
    let time = parse_time(text)?;
    Some(micros(seconds_of_day(time), time).rem_euclid(MICROS_IN_DAY))
}

/// The microseconds since 1970-01-01 00:00:00 of [`DATETIME` text](parse_datetime).
pub fn datetime_micros(text: &str) -> Option<i64> {
    let (date, time) = parse_datetime(text)?;
    Some(micros(civil_seconds(date, time), time)).filter(|micros| MICROS.contains(micros))
}

/// `seconds` and the fraction of `time`, without that of a leap second.
fn micros(seconds: i64, time: TimeParts) -> i64 {
    let fraction = if time.second == 60 {
        0
    } else {
        time.subsecond_micros
    };
    seconds * MICROS_IN_SECOND + fraction
}

/// Writes a `fraction` of `width` digits, without its trailing groups of three zeros.
pub(super) fn push_fraction(out: &mut String, mut fraction: u64, mut width: usize) {
    while width > 0 && fraction.is_multiple_of(1000) {
        fraction /= 1000;
        width -= 3;
    }
    if width > 0 {
        let _ = write!(out, ".{fraction:0width$}");
    }
}

/// Writes the time of day `micros` after midnight.
fn push_time(out: &mut String, micros: i64) {
    let seconds = micros / MICROS_IN_SECOND;
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    let _ = write!(out, "{hours:02}:{minutes:02}:{seconds:02}");
    push_fraction(out, (micros % MICROS_IN_SECOND) as u64, 6);
}

/// The `YYYY-MM-DD` text of an epoch day.
pub fn render_date(days: i32) -> String {
    let mut out = String::with_capacity(10);
    push_date(&mut out, days.into());
    out
}

fn push_date(out: &mut String, days: i64) {
    let (year, month, day) = civil_from_days(days);
    let _ = write!(out, "{year:04}-{month:02}-{day:02}");
}

/// The `HH:MM:SS[.F]` text of microseconds since midnight, taken modulo a day.
pub fn render_time(micros: i64) -> String {
    let mut out = String::with_capacity(15);
    push_time(&mut out, micros.rem_euclid(MICROS_IN_DAY));
    out
}

/// The date, `separator`, then the time of microseconds since 1970-01-01 00:00:00.
pub fn render_datetime(micros: i64, separator: char) -> String {
    let mut out = String::with_capacity(32);
    push_date(&mut out, micros.div_euclid(MICROS_IN_DAY));
    out.push(separator);
    push_time(&mut out, micros.rem_euclid(MICROS_IN_DAY));
    out
}

/// The offset without its seconds, which BigQuery drops wherever it applies one.
pub(crate) fn normalized_zone_offset(offset_seconds: i32) -> i32 {
    offset_seconds - offset_seconds % 60
}

/// The text of `CAST(ts AS STRING)` at a UTC offset, such as `1970-01-01 17:30:00+05:30`.
pub fn render_timestamp(micros: i64, offset_seconds: i32) -> String {
    let offset = i64::from(normalized_zone_offset(offset_seconds));
    let mut out = render_datetime(micros + offset * MICROS_IN_SECOND, ' ');
    let sign = if offset < 0 { '-' } else { '+' };
    let (hours, minutes) = (offset.abs() / 3600, offset.abs() / 60 % 60);
    let _ = write!(out, "{sign}{hours:02}");
    if minutes != 0 {
        let _ = write!(out, ":{minutes:02}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{
        DateParts, ZoneOffsetForm, epoch_day, parse_zone_offset, render_datetime, render_time,
        render_timestamp, scan_timestamp, timestamp_fields_in_range,
    };

    #[test]
    fn a_timestamp_of_no_real_instant_scans_with_fields_out_of_range() {
        for text in [
            "2021-02-29",
            "2020-13-01",
            "2020-01-00",
            "2020-01-01 25:00:00",
            "2020-01-01 00:61:00",
            "2020-01-01 00:00:61",
        ] {
            let parts = scan_timestamp(text);
            assert_eq!(parts.map(timestamp_fields_in_range), Some(false), "{text}");
        }
        for text in [
            "garbage",
            "2020/01/02",
            " 2020-01-02 ",
            "2020-01-02Z",
            "2020-01-02 00:00:00.1234567",
        ] {
            assert!(scan_timestamp(text).is_none(), "{text}");
        }
    }

    #[test]
    fn a_timestamp_ends_in_a_zone_name_an_offset_or_neither() {
        assert_eq!(scan_timestamp("2020-01-01").map(|p| p.zone), Some(None));
        for (zone, want) in [
            (" UTC Europe/Paris", Some(Some("Europe/Paris"))),
            (" UTC  Europe/Paris", Some(Some(" Europe/Paris"))),
            (" UTC UTC", Some(Some("UTC"))),
            (" UTC+8", Some(Some("+8"))),
            (" UTC-05:00", Some(Some("-05:00"))),
            (" UTC", Some(Some("UTC"))),
            ("Z", Some(Some("UTC"))),
            ("z", Some(Some("UTC"))),
            (" UTCZ", Some(Some("UTC"))),
            ("+05:30", Some(Some("+05:30"))),
            ("", Some(None)),
            (" UTC ", None),
            (" UTCfoo", None),
            ("Zx", None),
            (" +05:30", None),
        ] {
            let text = format!("2020-01-01 00:00:00{zone}");
            assert_eq!(scan_timestamp(&text).map(|p| p.zone), want, "{zone:?}");
        }
    }

    #[test]
    fn a_date_outside_the_calendar_or_the_domain_has_no_epoch_day() {
        for (year, month, day) in [
            (2020, 0, 1),
            (2020, 13, 1),
            (2020, 1, 0),
            (2021, 2, 29),
            (2020, 1, u32::MAX),
            (0, 12, 31),
            (10_000, 1, 1),
            (i32::MIN, 1, 1),
            (i32::MAX, 12, 31),
        ] {
            let date = DateParts { year, month, day };
            assert_eq!(epoch_day(date), None, "{date:?}");
        }
    }

    #[test]
    fn the_zone_offset_grammar_takes_a_one_or_two_digit_hour_under_the_bound() {
        for (text, want) in [
            ("+8", ZoneOffsetForm::Offset(28_800)),
            ("UTC+8", ZoneOffsetForm::Offset(28_800)),
            ("+8:30", ZoneOffsetForm::Offset(30_600)),
            ("+0830", ZoneOffsetForm::Offset(30_600)),
            ("-14:00", ZoneOffsetForm::Offset(-50_400)),
            ("+14:01", ZoneOffsetForm::OutOfRange),
            ("+13:60", ZoneOffsetForm::OutOfRange),
            ("+14:00:01", ZoneOffsetForm::NotAnOffset),
            ("utc+8", ZoneOffsetForm::NotAnOffset),
            ("Europe/Paris", ZoneOffsetForm::NotAnOffset),
        ] {
            assert_eq!(parse_zone_offset(text), want, "{text}");
        }
    }

    #[test]
    fn a_fraction_renders_in_whole_groups_of_three_digits() {
        for (micros, rendered) in [
            (1, "1970-01-01T00:00:00.000001"),
            (120_000, "1970-01-01T00:00:00.120"),
            (1_000_000, "1970-01-01T00:00:01"),
            (-1, "1969-12-31T23:59:59.999999"),
            (253_402_300_799_999_999, "9999-12-31T23:59:59.999999"),
        ] {
            assert_eq!(render_datetime(micros, 'T'), rendered);
        }
        assert_eq!(render_time(45_296_000_001), "12:34:56.000001");
        assert_eq!(render_timestamp(-500_000, 0), "1969-12-31 23:59:59.500+00");
    }
}

//! `DATE`, `TIME`, `DATETIME` and `TIMESTAMP` text: parsing into fields,
//! conversion to day and sub-day counts, and BigQuery's canonical forms.
//!
//! Epoch days count days since 1970-01-01. Civil counts measure a `DATETIME`
//! from 1970-01-01T00:00:00 without a time zone; `TIMESTAMP` counts measure
//! an instant from the Unix epoch. Fractions in rendered text have 3, 6, 9 or
//! 12 digits, as many as their nonzero digits need.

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
    /// The time zone text: `UTC` for a `Z` or ` UTC` suffix, otherwise the
    /// offset (`+05:30`) or zone name (`America/New_York`) as written; `None`
    /// when the text has no zone.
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

/// Parses `YYYY-M-D` (a four-digit year, one- or two-digit month and day)
/// naming a real calendar day, without surrounding whitespace.
pub fn parse_date(mut text: &str) -> Option<DateParts> {
    let date = scan_date(&mut text, 4)?;
    (text.is_empty() && date_fields_in_range(date)).then_some(date)
}

/// Parses `H:M:S[.F]` (one- or two-digit fields, up to six fractional digits)
/// with fields in range, without surrounding whitespace.
pub fn parse_time(mut text: &str) -> Option<TimeParts> {
    let time = scan_time(&mut text)?;
    (text.is_empty() && time_fields_in_range(time)).then_some(time)
}

/// Parses a [`parse_date`] date, optionally followed by ` `, `T` or `t` and
/// a [`parse_time`] time; the time defaults to midnight.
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

/// Splits timestamp text into fields without range-checking them.
///
/// The text is a date (with a four- or five-digit year), optionally followed
/// by ` `, `T` or `t` and then a time, a zone, or both. A zone is `Z`, ` UTC`,
/// an offset such as `+05:30`, or a space and a zone name. `None` means the
/// text has another form.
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

/// Whether the scanned date names a real calendar day and the time's fields
/// are in range.
pub fn timestamp_fields_in_range(parts: TimestampParts<'_>) -> bool {
    date_fields_in_range(parts.date) && time_fields_in_range(parts.time)
}

/// [`scan_timestamp`], then [`timestamp_fields_in_range`].
pub(crate) fn parse_timestamp(text: &str) -> Option<TimestampParts<'_>> {
    let parts = scan_timestamp(text)?;
    timestamp_fields_in_range(parts).then_some(parts)
}

/// The epoch day of `date`; `None` when it is not a real calendar day in
/// years 1 to 9999.
pub fn epoch_day(date: DateParts) -> Option<i32> {
    if !(1..=9999).contains(&date.year) || !date_fields_in_range(date) {
        return None;
    }
    Some(days_from_civil(date.year, date.month, date.day))
}

/// Reads an optionally `UTC`-prefixed fixed offset, `±H[H][[:]M[M]]`.
pub fn parse_zone_offset(text: &str) -> ZoneOffsetForm {
    let scan = || {
        let mut rest = text.strip_prefix(UTC).unwrap_or(text);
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

/// Nanoseconds in a day.
pub(crate) const NANOS_PER_DAY: i128 = 86_400 * 1_000_000_000;

/// Picoseconds in a second.
pub(crate) const PICOS_PER_SECOND: i128 = 1_000_000_000_000;

const PICOS_PER_DAY: i128 = 86_400 * PICOS_PER_SECOND;

/// The `TIMESTAMP` domain in picoseconds since the Unix epoch, from
/// 0001-01-01 00:00:00 to 9999-12-31 23:59:59.999999999999 UTC.
pub(crate) const TIMESTAMP_PICOS: std::ops::RangeInclusive<i128> =
    MIN_EPOCH_DAY as i128 * PICOS_PER_DAY..=(MAX_EPOCH_DAY as i128 + 1) * PICOS_PER_DAY - 1;

/// Whole seconds since midnight; a leap second counts as the next minute's
/// first.
pub fn seconds_of_day(time: TimeParts) -> i64 {
    time.hour * 3600 + time.minute * 60 + time.second
}

/// Whole seconds from 1970-01-01T00:00:00 to the civil date and time.
pub fn civil_seconds(date: DateParts, time: TimeParts) -> i64 {
    i64::from(days_from_civil(date.year, date.month, date.day)) * 86_400 + seconds_of_day(time)
}

/// The fraction of a second in nanoseconds; zero for a leap second, whose
/// fraction BigQuery drops.
pub(crate) fn subsecond_nanos(time: TimeParts) -> i64 {
    if time.second == 60 {
        0
    } else {
        time.subsecond_micros * 1_000
    }
}

/// The civil nanoseconds of `DATETIME` text that [`parse_datetime`] accepts;
/// `None` when it does not parse or falls outside years 1 to 9999.
pub fn datetime_civil_nanos(text: &str) -> Option<i128> {
    let (date, time) = parse_datetime(text)?;
    let seconds = civil_seconds(date, time);
    let day = seconds.div_euclid(SECONDS_PER_DAY);
    (i64::from(MIN_EPOCH_DAY)..=i64::from(MAX_EPOCH_DAY))
        .contains(&day)
        .then(|| i128::from(seconds) * 1_000_000_000 + i128::from(subsecond_nanos(time)))
}

/// The epoch day a civil nanosecond count falls on; `None` outside years 1 to
/// 9999.
pub(crate) fn civil_nanos_epoch_day(nanos: i128) -> Option<i32> {
    i32::try_from(nanos.div_euclid(NANOS_PER_DAY))
        .ok()
        .filter(|days| (MIN_EPOCH_DAY..=MAX_EPOCH_DAY).contains(days))
}

/// A civil nanosecond count split into its epoch day and its nanoseconds
/// since midnight.
///
/// # Panics
///
/// When the day does not fit an `i32`.
pub(crate) fn civil_nanos_parts(nanos: i128) -> (i32, u64) {
    let days = nanos.div_euclid(NANOS_PER_DAY);
    (
        i32::try_from(days).expect("a DATETIME value's day number is inside the DATE domain"),
        nanos_of_day(nanos),
    )
}

/// Nanoseconds since midnight of a civil nanosecond count.
pub(crate) fn nanos_of_day(nanos: i128) -> u64 {
    u64::try_from(nanos.rem_euclid(NANOS_PER_DAY))
        .expect("a remainder modulo one day is non-negative and below 2^47")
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

fn push_date(out: &mut String, days: i64) {
    let (y, m, d) = civil_from_days(days);
    let _ = write!(out, "{y:04}-{m:02}-{d:02}");
}

fn push_time(out: &mut String, seconds: i64, fraction: u64, width: usize) {
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    let _ = write!(out, "{hours:02}:{minutes:02}:{seconds:02}");
    push_fraction(out, fraction, width);
}

/// Renders `seconds` since 1970-01-01T00:00:00 and a `fraction` of `width` digits.
fn render_civil(seconds: i64, fraction: u64, width: usize, separator: char) -> String {
    let mut out = String::with_capacity(32);
    push_date(&mut out, seconds.div_euclid(SECONDS_PER_DAY));
    out.push(separator);
    push_time(
        &mut out,
        seconds.rem_euclid(SECONDS_PER_DAY),
        fraction,
        width,
    );
    out
}

/// The `YYYY-MM-DD` text of an epoch day.
pub fn render_date(days: i32) -> String {
    let mut out = String::with_capacity(10);
    push_date(&mut out, days.into());
    out
}

/// The `HH:MM:SS[.F]` text of a time of day; the fraction keeps at most
/// microseconds, truncating finer digits.
pub fn render_time(nanos_of_day: u64) -> String {
    render_micros_of_day((nanos_of_day / 1_000) as i64)
}

fn render_micros_of_day(micros: i64) -> String {
    let mut out = String::with_capacity(15);
    let fraction = (micros % MICROS_PER_SECOND) as u64;
    push_time(&mut out, micros / MICROS_PER_SECOND, fraction, 6);
    out
}

/// [`render_date`] and [`render_time`] joined by `separator`, ` ` or `T`.
pub(crate) fn render_datetime(days: i32, nanos_of_day: u64, separator: char) -> String {
    let micros = i64::from(days) * MICROS_PER_DAY + (nanos_of_day / 1_000) as i64;
    render_datetime_micros(micros, separator)
}

/// The offset with its seconds dropped, as BigQuery applies an offset to a
/// timestamp.
pub(crate) fn normalized_zone_offset(offset_seconds: i32) -> i32 {
    offset_seconds - offset_seconds % 60
}

/// The text `CAST(ts AS STRING)` returns for `picos` since the Unix epoch at
/// a UTC offset: `YYYY-MM-DD HH:MM:SS[.F]±HH[:MM]`, the minutes omitted when
/// zero. An offset's seconds are dropped, as BigQuery drops them when it
/// applies an offset to a timestamp.
///
/// ```
/// use bigquerysql::encoding::temporal::render_timestamp;
///
/// let noon = 43_200 * 1_000_000_000_000;
/// assert_eq!(render_timestamp(noon, 0), "1970-01-01 12:00:00+00");
/// assert_eq!(render_timestamp(noon, 19_800), "1970-01-01 17:30:00+05:30");
/// assert_eq!(render_timestamp(noon, 19_859), "1970-01-01 17:30:00+05:30");
/// ```
pub fn render_timestamp(picos: i128, offset_seconds: i32) -> String {
    // GoogleSQL normalizes the zone to a whole minute before reading the civil fields
    // (GetNormalizedTimeZone, date_time_util.cc); shifting the instant by the exact offset
    // while rendering the truncated one would put the civil seconds off.
    let offset_seconds = normalized_zone_offset(offset_seconds);
    let mut out = render_civil_picos(picos + i128::from(offset_seconds) * PICOS_PER_SECOND, ' ');
    let magnitude = offset_seconds.unsigned_abs();
    let _ = write!(
        out,
        "{}{:02}:{:02}",
        if offset_seconds < 0 { '-' } else { '+' },
        magnitude / 3600,
        (magnitude / 60) % 60
    );
    if out.ends_with(":00") {
        out.truncate(out.len() - 3);
    }
    out
}

/// `YYYY-MM-DD`, `separator`, then `HH:MM:SS[.F]` for picoseconds since
/// 1970-01-01T00:00:00, with up to twelve fractional digits and no zone.
pub(crate) fn render_civil_picos(civil_picos: i128, separator: char) -> String {
    let seconds = i64::try_from(civil_picos.div_euclid(PICOS_PER_SECOND))
        .expect("a TIMESTAMP's seconds fit an `i64`");
    let picos = civil_picos.rem_euclid(PICOS_PER_SECOND) as u64;
    render_civil(seconds, picos, 12, separator)
}

const SECONDS_PER_DAY: i64 = 86_400;
const MICROS_PER_SECOND: i64 = 1_000_000;
const MICROS_PER_DAY: i64 = SECONDS_PER_DAY * MICROS_PER_SECOND;

/// [`render_time`] for microseconds since midnight, taken modulo a day.
pub fn render_time_micros(micros: i64) -> String {
    render_micros_of_day(micros.rem_euclid(MICROS_PER_DAY))
}

/// [`render_date`] and [`render_time`] joined by `separator`, ` ` or `T`, for
/// civil microseconds since 1970-01-01T00:00:00.
pub fn render_datetime_micros(micros: i64, separator: char) -> String {
    let fraction = micros.rem_euclid(MICROS_PER_SECOND) as u64;
    render_civil(micros.div_euclid(MICROS_PER_SECOND), fraction, 6, separator)
}

/// [`render_timestamp`] for microseconds since the Unix epoch.
pub fn render_timestamp_micros(micros: i64, offset_seconds: i32) -> String {
    render_timestamp(i128::from(micros) * 1_000_000, offset_seconds)
}

#[cfg(test)]
mod tests {
    use super::{
        DateParts, PICOS_PER_SECOND, TIMESTAMP_PICOS, TimeParts, ZoneOffsetForm, epoch_day,
        parse_date, parse_datetime, parse_time, parse_timestamp, parse_zone_offset, render_date,
        render_datetime_micros, render_time_micros, render_timestamp, render_timestamp_micros,
        scan_timestamp,
    };

    #[test]
    fn the_timestamp_domain_spans_every_day_of_the_date_domain() {
        assert_eq!(
            render_timestamp(*TIMESTAMP_PICOS.start(), 0),
            "0001-01-01 00:00:00+00"
        );
        assert_eq!(
            render_timestamp(*TIMESTAMP_PICOS.end(), 0),
            "9999-12-31 23:59:59.999999999999+00"
        );
    }

    #[test]
    fn a_field_naming_no_real_day_scans_but_does_not_parse() {
        for text in [
            "2020-02-30",
            "2021-02-29",
            "2020-13-01",
            "2020-01-32",
            "2020-00-01",
            "2020-01-00",
            "2020-01-01 25:00:00",
            "2020-01-01 00:61:00",
            "2020-01-01 00:00:61",
        ] {
            assert!(scan_timestamp(text).is_some(), "{text} is grammatical");
            assert!(parse_timestamp(text).is_none(), "{text} names no instant");
        }
        for text in [
            "garbage",
            "2020/01/02",
            " 2020-01-02 ",
            "2020-01-02Z",
            "2020-01-02 00:00:00.1234567",
            "2020-01-02 00:00:00.123456789012",
            "2020-01-02 00:00:00.1234567890123",
        ] {
            assert!(scan_timestamp(text).is_none(), "{text} is not grammatical");
        }
    }

    #[test]
    fn a_timestamp_ends_in_a_zone_name_an_offset_or_neither() {
        assert_eq!(parse_timestamp("2020-01-01").map(|p| p.zone), Some(None));
        for (zone, want) in [
            (" UTC Europe/Paris", Some(Some("Europe/Paris"))),
            (" UTC America/New_York", Some(Some("America/New_York"))),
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
            assert_eq!(parse_timestamp(&text).map(|p| p.zone), want, "{zone:?}");
        }
    }

    #[test]
    fn a_second_space_belongs_to_the_zone_name_rather_than_ending_the_grammar() {
        assert_eq!(
            parse_timestamp("2020-01-01 00:00:00 UTC  Europe/Paris").map(|parts| parts.zone),
            Some(Some(" Europe/Paris")),
            "the rejection is a zone no database holds, not a parse failure"
        );
    }

    #[test]
    fn a_five_digit_year_is_a_timestamp_spelling_only() {
        let parts = parse_timestamp("10000-01-01").expect("five digits parse");
        assert!(parse_date("10000-01-01").is_none());
        assert!(parse_datetime("10000-01-01").is_none());
        assert_eq!(
            epoch_day(parts.date),
            None,
            "the DATE domain ends at 9999-12-31"
        );
    }

    #[test]
    fn epoch_day_rejects_invalid_or_out_of_domain_calendar_fields() {
        for (year, month, day) in [
            (2020, 0, 1),
            (2020, 13, 1),
            (2020, 1, 0),
            (2020, 1, 32),
            (2021, 2, 29),
            (2020, 2, 30),
            (2020, u32::MAX, 1),
            (2020, 1, u32::MAX),
            (0, 12, 31),
            (10_000, 1, 1),
            (11_761_191, 1, 1),
            (i32::MIN, 1, 1),
            (i32::MAX, 12, 31),
        ] {
            let date = DateParts { year, month, day };
            assert_eq!(epoch_day(date), None, "{date:?}");
        }
    }

    #[test]
    fn the_date_grammar_takes_one_or_two_digit_months_and_days_inside_the_date_domain() {
        assert_eq!(
            parse_date("2020-1-2"),
            Some(DateParts {
                year: 2020,
                month: 1,
                day: 2
            })
        );
        for (text, want) in [
            ("2020-02-29", Some(Some(18_321))),
            ("0001-01-01", Some(Some(-719_162))),
            ("9999-12-31", Some(Some(2_932_896))),
            ("0000-12-31", Some(None)),
            ("2020-01-32", None),
            ("2019-02-29", None),
            ("2020-01-01 ", None),
        ] {
            assert_eq!(parse_date(text).map(epoch_day), want, "{text}");
        }
    }

    #[test]
    fn the_time_grammar_writes_a_leap_second_and_stops_at_the_microsecond_scale() {
        for (text, want) in [
            ("00:00:00.123456", Some((0, 123_456))),
            ("00:00:00.1", Some((0, 100_000))),
            ("23:59:60", Some((60, 0))),
            ("00:00:00.1234567", None),
            ("00:00:00.", None),
            ("23:59:61", None),
            ("24:00:00", None),
        ] {
            assert_eq!(
                parse_time(text).map(|t| (t.second, t.subsecond_micros)),
                want,
                "{text}"
            );
        }
    }

    #[test]
    fn a_datetime_separator_is_a_space_or_a_t() {
        let noon = TimeParts {
            hour: 12,
            minute: 0,
            second: 0,
            subsecond_micros: 0,
        };
        for (text, want) in [
            ("2020-01-01T12:00:00", Some(noon)),
            ("2020-01-01t12:00:00", Some(noon)),
            ("2020-01-01X12:00:00", None),
            ("2020-01-01 12:00:00 UTC", None),
        ] {
            assert_eq!(parse_datetime(text).map(|(_, t)| t), want, "{text}");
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
    fn temporal_values_render_the_way_bigquery_spells_them() {
        for (days, rendered) in [
            (0, "1970-01-01"),
            (-1, "1969-12-31"),
            (16071, "2014-01-01"),
            (-719162, "0001-01-01"),
            (2932896, "9999-12-31"),
        ] {
            assert_eq!(render_date(days), rendered, "DATE {days}");
        }
        for (micros, rendered) in [
            (0, "1970-01-01 00:00:00+00"),
            (1_388_534_401_011_011, "2014-01-01 00:00:01.011011+00"),
            (1_388_534_401_011_000, "2014-01-01 00:00:01.011+00"),
            (-1_000_000, "1969-12-31 23:59:59+00"),
            (-500_000, "1969-12-31 23:59:59.500+00"),
        ] {
            assert_eq!(
                render_timestamp_micros(micros, 0),
                rendered,
                "TIMESTAMP {micros}"
            );
        }
        for (micros, rendered) in [
            (0, "1970-01-01 00:00:00"),
            (1_388_534_401_011_011, "2014-01-01 00:00:01.011011"),
            (1_388_534_401_011_000, "2014-01-01 00:00:01.011"),
            (-1_000_000, "1969-12-31 23:59:59"),
            (946_774_923_000_000, "2000-01-02 01:02:03"),
            (-62_135_596_800_000_000, "0001-01-01 00:00:00"),
            (253_402_300_799_999_999, "9999-12-31 23:59:59.999999"),
        ] {
            assert_eq!(
                render_datetime_micros(micros, ' '),
                rendered,
                "DATETIME {micros}"
            );
        }
        for (picos, rendered) in [
            (1, "1970-01-01 00:00:00.000000000001+00"),
            (10, "1970-01-01 00:00:00.000000000010+00"),
            (1_000, "1970-01-01 00:00:00.000000001+00"),
            (1_000_000, "1970-01-01 00:00:00.000001+00"),
            (120_000_000_000, "1970-01-01 00:00:00.120+00"),
            (PICOS_PER_SECOND, "1970-01-01 00:00:01+00"),
            (-1, "1969-12-31 23:59:59.999999999999+00"),
            (-1_000_000_000, "1969-12-31 23:59:59.999+00"),
        ] {
            assert_eq!(
                render_timestamp(picos, 0),
                rendered,
                "TIMESTAMP {picos} picoseconds keeps whole groups of three fractional digits"
            );
        }
        for (micros, rendered) in [
            (0, "00:00:00"),
            (3_723_000_000, "01:02:03"),
            (45_296_000_000, "12:34:56"),
            (45_296_500_000, "12:34:56.500"),
            (45_296_000_001, "12:34:56.000001"),
            (86_399_999_999, "23:59:59.999999"),
        ] {
            assert_eq!(render_time_micros(micros), rendered, "TIME {micros}");
        }
    }
}

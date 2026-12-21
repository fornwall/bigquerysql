//! `INTERVAL` values: their parts, ranges, text forms and constructors.
//!
//! An interval keeps months, days and nanoseconds as three independently
//! signed parts, each within BigQuery's range of 10,000 years. Errors are
//! BigQuery's messages.

use super::int64::parse_base_10;
use super::temporal::push_fraction;
use super::{split_sign, take_char, take_digits};
use crate::ascii::is_space_char;
use crate::types::DateTimestampPart;
use std::fmt;

/// An `INTERVAL` value, whose parts are always in range.
///
/// It displays as BigQuery's canonical text, `Y-M D H:M:S[.F]`. The month and time parts carry
/// their own sign, and the fraction has 3, 6 or 9 digits, as many as its nonzero digits need.
///
/// ```
/// use bigquerysql::encoding::interval::Interval;
///
/// let interval = Interval::new(-14, 3, 4_500_000_000)?;
/// assert_eq!(interval.to_string(), "-1-2 3 0:0:4.500");
/// # Ok::<(), String>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Interval {
    months: i64,
    days: i64,
    nanos: i128,
}

impl Interval {
    /// Creates an interval of `months`, `days` and `nanos` nanoseconds.
    ///
    /// # Errors
    ///
    /// BigQuery's message about the first part beyond 10,000 years.
    pub fn new(months: i64, days: i64, nanos: i128) -> Result<Self, String> {
        check_range(months, MAX_MONTHS, "months")?;
        check_range(days, MAX_DAYS, "days")?;
        check_range(nanos, MAX_NANOS, "nanoseconds")?;
        Ok(Self {
            months,
            days,
            nanos,
        })
    }

    /// The year and month part, in months.
    pub const fn months(self) -> i64 {
        self.months
    }

    /// The day part.
    pub const fn days(self) -> i64 {
        self.days
    }

    /// The time part, in nanoseconds.
    pub const fn nanos(self) -> i128 {
        self.nanos
    }
}

impl fmt::Display for Interval {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let sign = |is_negative| if is_negative { "-" } else { "" };
        let total_months = self.months.unsigned_abs();
        let total_nanos = self.nanos.unsigned_abs();
        let seconds = total_nanos / 1_000_000_000;
        let mut fraction = String::new();
        push_fraction(&mut fraction, (total_nanos % 1_000_000_000) as u64, 9);
        write!(
            f,
            "{}{}-{} {} {}{}:{}:{}{fraction}",
            sign(self.months < 0),
            total_months / 12,
            total_months % 12,
            self.days,
            sign(self.nanos < 0),
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60,
        )
    }
}

/// Months in a year.
pub const MONTHS_IN_YEAR: i64 = 12;
const DAYS_IN_WEEK: i64 = 7;
/// Microseconds in a millisecond.
pub const MICROS_IN_MILLI: i64 = 1000;
/// Microseconds in a second.
pub const MICROS_IN_SECOND: i64 = 1_000_000;
const MICROS_IN_MINUTE: i64 = 60 * MICROS_IN_SECOND;
/// Microseconds in an hour.
pub const MICROS_IN_HOUR: i64 = 60 * MICROS_IN_MINUTE;
/// Nanoseconds in a second.
pub const NANOS_IN_SECOND: i128 = 1_000_000_000;
/// Nanoseconds in a minute.
pub const NANOS_IN_MINUTE: i128 = 60 * NANOS_IN_SECOND;
/// Nanoseconds in an hour.
pub const NANOS_IN_HOUR: i128 = 60 * NANOS_IN_MINUTE;

const MAX_YEARS: i64 = 10000;
/// The largest magnitude of the month part: 10,000 years.
const MAX_MONTHS: i64 = 12 * MAX_YEARS;
/// The largest magnitude of the day part: 10,000 years of 366 days.
const MAX_DAYS: i64 = 366 * MAX_YEARS;
/// The largest magnitude of the time part in microseconds: [`MAX_DAYS`] days.
const MAX_MICROS: i64 = 86_400 * MICROS_IN_SECOND * MAX_DAYS;
/// The largest magnitude of the time part in nanoseconds: [`MAX_DAYS`] days.
const MAX_NANOS: i128 = 1000 * MAX_MICROS as i128;

fn parsing_error(input: &str) -> String {
    format!("Invalid INTERVAL value '{input}'")
}

fn check_range<T>(value: T, max: T, field: &str) -> Result<(), String>
where
    T: Copy + PartialOrd + std::ops::Neg<Output = T> + fmt::Display,
{
    if value <= max && value >= -max {
        return Ok(());
    }
    Err(format!(
        "Interval field {field} '{value}' is out of range {} to {max}",
        -max
    ))
}

fn multiply(a: i64, b: i64) -> Result<i64, String> {
    a.checked_mul(b)
        .ok_or_else(|| format!("int64 overflow: {a} * {b}"))
}

fn add(a: i64, b: i64) -> Result<i64, String> {
    a.checked_add(b)
        .ok_or_else(|| format!("int64 overflow: {a} + {b}"))
}

fn time_nanos(hours: i64, minutes: i64, seconds: i64) -> i128 {
    NANOS_IN_HOUR * i128::from(hours)
        + NANOS_IN_MINUTE * i128::from(minutes)
        + NANOS_IN_SECOND * i128::from(seconds)
}

/// The nanoseconds of one to nine digits after a decimal point.
fn fraction_nanos(digits: &str) -> Option<i128> {
    let scale = 9_usize.checked_sub(digits.len())?;
    let fraction: u32 = digits.parse().ok()?;
    Some(i128::from(fraction) * 10_i128.pow(scale as u32))
}

/// Reads the text of a single-part interval literal, `INTERVAL 'text' part`.
///
/// The text is an optionally signed integer, or for `SECOND` a decimal with
/// at most 9 fractional digits, without surrounding whitespace.
///
/// # Errors
///
/// When the text is malformed, `part` is not an interval part, or the result
/// is out of range.
pub(crate) fn parse_from_string(input: &str, part: DateTimestampPart) -> Result<Interval, String> {
    if input.trim_matches(is_space_char) != input {
        return Err(parsing_error(input));
    }
    if part == DateTimestampPart::Second && input.contains('.') {
        let nanos = decimal_seconds(input).ok_or_else(|| parsing_error(input))?;
        return Interval::new(0, 0, nanos);
    }
    let value = parse_base_10(input).ok_or_else(|| parsing_error(input))?;
    of_part(value, part).unwrap_or_else(|| {
        Err(format!(
            "Unsupported interval datetime field {}",
            part.name()
        ))
    })
}

fn decimal_seconds(text: &str) -> Option<i128> {
    let (is_negative, mut rest) = split_sign(text);
    let seconds = match take_digits(&mut rest, usize::MAX) {
        "" => 0,
        digits => digits.parse().ok()?,
    };
    take_char(&mut rest, ['.'])?;
    let nanos = time_nanos(0, 0, seconds) + fraction_nanos(take_digits(&mut rest, usize::MAX))?;
    rest.is_empty()
        .then_some(if is_negative { -nanos } else { nanos })
}

/// `value` of an interval part; `None` for other parts.
fn of_part(value: i64, part: DateTimestampPart) -> Option<Result<Interval, String>> {
    use DateTimestampPart::{
        Day, Hour, Microsecond, Millisecond, Minute, Month, Quarter, Second, Week, Year,
    };
    let months = |unit| Interval::new(multiply(unit, value)?, 0, 0);
    let days = |unit| Interval::new(0, multiply(unit, value)?, 0);
    let micros = |unit| {
        let micros = multiply(unit, value)?;
        check_range(micros, MAX_MICROS, "microseconds")?;
        Interval::new(0, 0, i128::from(micros) * 1000)
    };
    Some(match part {
        Year => months(MONTHS_IN_YEAR),
        Quarter => months(3),
        Month => months(1),
        Week => days(DAYS_IN_WEEK),
        Day => days(1),
        Hour => micros(MICROS_IN_HOUR),
        Minute => micros(MICROS_IN_MINUTE),
        Second => micros(MICROS_IN_SECOND),
        Millisecond => micros(MICROS_IN_MILLI),
        Microsecond => micros(1),
        _ => return None,
    })
}

/// The interval `INTERVAL value part` denotes for an integer `value`.
///
/// # Errors
///
/// When `part` is not an interval part or the result is out of range.
pub fn from_integer(value: i64, part: DateTimestampPart) -> Result<Interval, String> {
    // BigQuery words the overflow of these differently than for a quoted value.
    match part {
        DateTimestampPart::Year => from_ymdhms(value, 0, 0, 0, 0, 0),
        DateTimestampPart::Hour => from_ymdhms(0, 0, 0, value, 0, 0),
        DateTimestampPart::Minute => from_ymdhms(0, 0, 0, 0, value, 0),
        DateTimestampPart::Second => from_ymdhms(0, 0, 0, 0, 0, value),
        _ => of_part(value, part)
            .unwrap_or_else(|| Err(format!("Invalid interval datetime field {}", part.name()))),
    }
}

/// The interval `MAKE_INTERVAL(years, months, days, hours, minutes, seconds)`
/// returns.
///
/// # Errors
///
/// When a part overflows or is out of range.
pub fn from_ymdhms(
    years: i64,
    months: i64,
    days: i64,
    hours: i64,
    minutes: i64,
    seconds: i64,
) -> Result<Interval, String> {
    let months = add(months, multiply(years, MONTHS_IN_YEAR)?)?;
    Interval::new(months, days, time_nanos(hours, minutes, seconds))
}

/// Reads the text of a ranged interval literal, `INTERVAL 'text' from TO to`,
/// such as `INTERVAL '1-2 3' YEAR TO DAY`.
///
/// # Errors
///
/// When `from TO to` is not a supported pair, the text does not match it, or
/// the result is out of range.
pub fn parse_range_from_string(
    input: &str,
    from: DateTimestampPart,
    to: DateTimestampPart,
) -> Result<Interval, String> {
    use DateTimestampPart::{Day, Hour, Minute, Month, Second, Year};
    let index = |part| {
        [Year, Month, Day, Hour, Minute, Second]
            .iter()
            .position(|&field| field == part)
    };
    let (first, last) = match (index(from), index(to)) {
        (Some(first), Some(last)) if first < last => (first, last),
        _ => {
            return Err(format!(
                "Invalid interval datetime fields: {} TO {}",
                from.name(),
                to.name()
            ));
        }
    };
    let fields = scan_fields(input, first, last).ok_or_else(|| parsing_error(input))?;
    let [years, months, days, hours, minutes, seconds] = fields.values;

    let mut months = add(multiply(MONTHS_IN_YEAR, years)?, months)?;
    if fields.negative_months {
        months = -months;
    }
    let mut nanos = time_nanos(hours, minutes, seconds);
    if let Some(digits) = fields.fraction {
        nanos += fraction_nanos(digits).ok_or_else(|| parsing_error(input))?;
    }
    if fields.negative_time {
        nanos = -nanos;
    }
    Interval::new(months, days, nanos)
}

#[derive(Default)]
struct Fields<'a> {
    /// The years, months, days, hours, minutes and seconds.
    values: [i64; 6],
    /// The digits after the seconds' decimal point.
    fraction: Option<&'a str>,
    negative_months: bool,
    negative_time: bool,
}

/// Reads the fields of `values` with the indexes `first..=last`, separated as in `Y-M D H:M:S`.
fn scan_fields(mut text: &str, first: usize, last: usize) -> Option<Fields<'_>> {
    const DAYS: usize = 2;
    const HOURS: usize = 3;
    const SEPARATORS: [char; 6] = [' ', '-', ' ', ' ', ':', ':'];

    let has_fraction = last == 5 && text.contains('.');
    let mut fields = Fields::default();
    for index in first..=last {
        if index > first {
            take_char(&mut text, [SEPARATORS[index]])?;
        }
        fields.values[index] = if index == DAYS {
            take_signed(&mut text)?
        } else {
            if index == first || index == HOURS {
                let (is_negative, unsigned) = split_sign(text);
                text = unsigned;
                if index < DAYS {
                    fields.negative_months = is_negative;
                } else {
                    fields.negative_time = is_negative;
                }
            }
            take_digits(&mut text, usize::MAX).parse().ok()?
        };
    }
    if has_fraction {
        take_char(&mut text, ['.'])?;
        let digits = take_digits(&mut text, usize::MAX);
        fields.fraction = (!digits.is_empty()).then_some(digits);
        fields.fraction?;
    }
    text.is_empty().then_some(fields)
}

fn take_signed(text: &mut &str) -> Option<i64> {
    let (_, mut rest) = split_sign(text);
    let digits = take_digits(&mut rest, usize::MAX);
    // BigQuery takes any number of leading zeros, but not after a `+`.
    if text.starts_with('+') && digits.len() > 31 {
        return None;
    }
    let number = text[..text.len() - rest.len()].parse().ok()?;
    *text = rest;
    Some(number)
}

/// Parses `input` as `CAST(input AS INTERVAL)` does: an ISO 8601 duration
/// starting with `P`, or the form that [`Interval`] displays, possibly with
/// leading or trailing parts omitted (`1-2 3 4:5:6`, `1-2 3`, `3 4:5`,
/// `4:5:6`), which its punctuation tells apart.
///
/// # Errors
///
/// When `input` is neither form or the result is out of range.
pub fn parse(input: &str) -> Result<Interval, String> {
    use DateTimestampPart::{Day, Hour, Minute, Month, Second, Year};

    if let Some(iso8601) = input.strip_prefix('P') {
        return parse_iso8601(input, iso8601);
    }
    let count = |separator| input.matches(separator).count();
    let is_dash = |pair: &&[u8]| pair[0].is_ascii_digit() && pair[1] == b'-';
    let dashes = input.as_bytes().windows(2).filter(is_dash).count();
    let (from, to) = match (count(' '), count(':'), dashes) {
        (2, 2, 1) => (Year, Second),
        (2, 1, 1) => (Year, Minute),
        (2, 0, 1) => (Year, Hour),
        (1, 0, 1) => (Year, Day),
        (0, 0, 1) => (Year, Month),
        (2, 0, 0) => (Month, Hour),
        (2, 1, 0) => (Month, Minute),
        (2, 2, 0) => (Month, Second),
        (1, 1, 0) => (Day, Minute),
        (1, 2, 0) => (Day, Second),
        (0, 2, 0) => (Hour, Second),
        _ => return Err(parsing_error(input)),
    };
    parse_range_from_string(input, from, to)
}

/// Parses `text`, the ISO 8601 duration `input` after its `P`.
fn parse_iso8601(input: &str, mut text: &str) -> Result<Interval, String> {
    // BigQuery also stops at a NUL character.
    const END: char = '\0';
    let quoted = |c| match c {
        END => "end of input".to_string(),
        c => format!("'{c}'"),
    };
    let error = |detail: String| Err(format!("{}: {detail}", parsing_error(input)));
    if text.is_empty() {
        return error("At least one datetime part must be defined in the interval".to_string());
    }

    let [mut years, mut months, mut weeks, mut days] = [0; 4];
    let [mut hours, mut minutes, mut seconds] = [0; 3];
    let mut fraction_nanoseconds = 0;
    let mut in_time = false;
    loop {
        let next = text.chars().next().unwrap_or(END);
        if next == END {
            break;
        }
        if !next.is_ascii_digit() {
            text = &text[next.len_utf8()..];
        }
        match next {
            '0'..='9' | '-' => {}
            'T' if in_time => {
                return error("Unexpected duplicate time separator 'T'".to_string());
            }
            'T' => {
                in_time = true;
                continue;
            }
            _ => return error(format!("Unexpected {}", quoted(next))),
        }

        let digits = take_digits(&mut text, usize::MAX);
        if digits.is_empty() {
            let found = text
                .chars()
                .next()
                .map_or_else(|| "end of string".to_string(), quoted);
            return error(format!("Expected number at {found}"));
        }
        let fraction =
            take_char(&mut text, ['.', ',']).map(|()| take_digits(&mut text, usize::MAX));
        let Ok(number) = digits.parse::<i64>() else {
            return error(format!("Cannot convert '{digits}' to integer"));
        };
        let unit = text.chars().next().unwrap_or(END);
        text = text.get(unit.len_utf8()..).unwrap_or("");
        let total = match (in_time, unit) {
            (false, 'Y') => &mut years,
            (false, 'M') => &mut months,
            (false, 'W') => &mut weeks,
            (false, 'D') => &mut days,
            (true, 'H') => &mut hours,
            (true, 'M') => &mut minutes,
            (true, 'S') => &mut seconds,
            _ => {
                let portion = if in_time { "time" } else { "date" };
                let unit = quoted(unit);
                return error(format!(
                    "Unexpected {unit} in the {portion} portion of interval"
                ));
            }
        };
        let sign = if next == '-' { -1 } else { 1 };
        *total = add(*total, sign * number)?;
        if let Some(digits) = fraction {
            if unit != 'S' {
                return error(format!(
                    "Fractional values are only allowed for seconds part 'S', but were used for {}",
                    quoted(unit)
                ));
            }
            // BigQuery's message quotes only what follows the number.
            let nanos = fraction_nanos(digits).ok_or_else(|| parsing_error(text))?;
            fraction_nanoseconds += i128::from(sign) * nanos;
        }
    }

    let months = add(months, multiply(MONTHS_IN_YEAR, years)?)?;
    let days = add(days, multiply(DAYS_IN_WEEK, weeks)?)?;
    let nanos = time_nanos(hours, minutes, seconds) + fraction_nanoseconds;
    Interval::new(months, days, nanos)
}

#[cfg(test)]
mod tests {
    use super::{
        DateTimestampPart as P, Interval, MAX_DAYS, MAX_MONTHS, MAX_NANOS, from_integer, parse,
        parse_from_string, parse_range_from_string,
    };

    fn triple(r: Result<Interval, String>) -> Result<(i64, i64, i128), String> {
        r.map(|v| (v.months(), v.days(), v.nanos()))
    }

    #[test]
    fn a_part_reads_its_text() {
        #[rustfmt::skip]
        let cases = [
            ("0.123456789", P::Second, Ok((0, 0, 123_456_789))),
            ("0.123456", P::Second, Ok((0, 0, 123_456_000))),
            ("0.1234567890", P::Second, Err("Invalid INTERVAL value '0.1234567890'".to_string())),
            ("1", P::DayOfWeek, Err("Unsupported interval datetime field DAYOFWEEK".to_string())),
        ];
        for (text, part, want) in cases {
            assert_eq!(
                triple(parse_from_string(text, part)),
                want,
                "{text:?} {part:?}"
            );
        }
    }

    #[test]
    fn an_integer_builds_the_interval_its_decimal_spelling_parses_to() {
        for &part in P::ALL {
            for value in [0, 1, -1, 7, 10_001, -120_001, i64::MAX, i64::MIN] {
                assert_eq!(
                    triple(from_integer(value, part)).ok(),
                    triple(parse_from_string(&value.to_string(), part)).ok(),
                    "{value} {part:?}"
                );
            }
        }
    }

    #[test]
    fn an_integer_and_its_quoted_text_fail_with_different_messages() {
        // Both columns are BigQuery's answers (bigquerytest-503519, 2026-10-14), without the
        // `; error in INTERVAL expression` it appends to the first.
        let max = i64::MAX;
        #[rustfmt::skip]
        let cases = [
            (P::Year, max, format!("int64 overflow: {max} * 12"), format!("int64 overflow: 12 * {max}")),
            (P::Quarter, max, format!("int64 overflow: 3 * {max}"), format!("int64 overflow: 3 * {max}")),
            (P::Week, max, format!("int64 overflow: 7 * {max}"), format!("int64 overflow: 7 * {max}")),
            (P::Millisecond, max, format!("int64 overflow: 1000 * {max}"), format!("int64 overflow: 1000 * {max}")),
            (
                P::Hour,
                100_000_000_000,
                "Interval field nanoseconds '360000000000000000000000' is out of range \
                 -316224000000000000000 to 316224000000000000000".to_string(),
                "int64 overflow: 3600000000 * 100000000000".to_string(),
            ),
            (P::Nanosecond, 1, "Invalid interval datetime field NANOSECOND".to_string(), "Unsupported interval datetime field NANOSECOND".to_string()),
            (P::DayOfWeek, 1, "Invalid interval datetime field DAYOFWEEK".to_string(), "Unsupported interval datetime field DAYOFWEEK".to_string()),
        ];
        for (part, value, integer, quoted) in cases {
            assert_eq!(triple(from_integer(value, part)), Err(integer));
            assert_eq!(
                triple(parse_from_string(&value.to_string(), part)),
                Err(quoted)
            );
        }
    }

    #[test]
    fn surrounding_whitespace_is_rejected() {
        for input in [
            " 1", "1 ", "", " ", "\t1", "1\t", "\n1", "\x0b1", "1\x0b", "\x0c1", "1\x0c", "\r1",
            "1\x0b1",
        ] {
            assert!(parse_from_string(input, P::Day).is_err(), "{input:?}");
        }
    }

    #[test]
    fn a_range_literal_reads_the_parts_it_names() {
        for (text, from, to, want) in [
            ("1-2 3 4:5:6.789", P::Year, P::Second, "1-2 3 4:5:6.789"),
            ("-1-2 3 -4:5:6", P::Year, P::Second, "-1-2 3 -4:5:6"),
            ("1-2", P::Year, P::Month, "1-2 0 0:0:0"),
            ("1-2 3", P::Year, P::Day, "1-2 3 0:0:0"),
            ("1-2 3 4", P::Year, P::Hour, "1-2 3 4:0:0"),
            ("1-2 3 4:5", P::Year, P::Minute, "1-2 3 4:5:0"),
            ("1 2", P::Month, P::Day, "0-1 2 0:0:0"),
            ("1 2 3", P::Month, P::Hour, "0-1 2 3:0:0"),
            ("1 2 3:4", P::Month, P::Minute, "0-1 2 3:4:0"),
            ("1 2 3:4:5", P::Month, P::Second, "0-1 2 3:4:5"),
            ("1 2", P::Day, P::Hour, "0-0 1 2:0:0"),
            ("1 2:3", P::Day, P::Minute, "0-0 1 2:3:0"),
            ("1 2:3:4.5", P::Day, P::Second, "0-0 1 2:3:4.500"),
            ("1 -2:0:0", P::Day, P::Second, "0-0 1 -2:0:0"),
            ("-1 2:0:0", P::Day, P::Second, "0-0 -1 2:0:0"),
            ("1:2", P::Hour, P::Minute, "0-0 0 1:2:0"),
            ("1:2:3", P::Hour, P::Second, "0-0 0 1:2:3"),
            ("1:2", P::Minute, P::Second, "0-0 0 0:1:2"),
            ("1:2.5", P::Minute, P::Second, "0-0 0 0:1:2.500"),
        ] {
            let interval = parse_range_from_string(text, from, to).unwrap();
            assert_eq!(interval.to_string(), want, "{text:?} {from:?} TO {to:?}");
        }
        for (text, from, to) in [
            ("1:2.5", P::Hour, P::Minute),
            ("1-2", P::Day, P::Second),
            ("0:0:0.1234567890", P::Hour, P::Second),
        ] {
            assert_eq!(
                parse_range_from_string(text, from, to),
                Err(format!("Invalid INTERVAL value '{text}'"))
            );
        }
    }

    #[test]
    fn an_unlisted_part_pair_is_named_rather_than_reported_as_a_bad_value() {
        for (from, to, want) in [
            (P::Year, P::Year, "YEAR TO YEAR"),
            (P::Day, P::Day, "DAY TO DAY"),
            (P::Second, P::Minute, "SECOND TO MINUTE"),
            (P::Year, P::Week, "YEAR TO WEEK"),
            (P::Second, P::Second, "SECOND TO SECOND"),
        ] {
            let input = if to == P::Second { "1.5" } else { "1" };
            assert_eq!(
                triple(parse_range_from_string(input, from, to)),
                Err(format!("Invalid interval datetime fields: {want}")),
                "{from:?} TO {to:?}"
            );
        }
    }

    #[test]
    fn each_component_signs_itself_and_every_component_must_fit_an_int64() {
        #[rustfmt::skip]
        let cases = [
            ("-1 -2 -3", P::Month, P::Hour, Ok((-1, -2, -3 * 3_600_000_000_000))),
            ("-1:2:3.456", P::Hour, P::Second, Ok((0, 0, -3_723_456_000_000))),
            ("99999999999999999999-1", P::Year, P::Month,
             Err("Invalid INTERVAL value '99999999999999999999-1'".to_string())),
        ];
        for (text, from, to, want) in cases {
            assert_eq!(
                triple(parse_range_from_string(text, from, to)),
                want,
                "{text:?}"
            );
        }
    }

    #[test]
    fn signed_integer_fields_preserve_boundaries_and_the_remaining_input() {
        for (input, value, remaining) in [
            ("-9223372036854775808 rest", Some(i64::MIN), " rest"),
            ("9223372036854775807:", Some(i64::MAX), ":"),
            ("+9223372036854775807é", Some(i64::MAX), "é"),
            ("-000000000000000000000000000000001!", Some(-1), "!"),
            ("+0000000000000000000000000000001!", Some(1), "!"),
            ("-0", Some(0), ""),
            ("-9223372036854775809", None, "-9223372036854775809"),
            ("9223372036854775808", None, "9223372036854775808"),
            (
                "+00000000000000000000000000000001",
                None,
                "+00000000000000000000000000000001",
            ),
            ("--1", None, "--1"),
            ("-", None, "-"),
            ("é", None, "é"),
        ] {
            let mut rest = input;
            assert_eq!(super::take_signed(&mut rest), value, "{input:?}");
            assert_eq!(rest, remaining, "{input:?}");
        }
    }

    #[test]
    fn the_punctuation_tells_the_parts() {
        let nanos_per_hour = 3_600_000_000_000i128;
        for (text, want) in [
            ("1-2 3 4:5:6", (14, 3, 14_706 * 1_000_000_000)),
            ("-1-2 -3 +4:5:6.78900", (-14, -3, 14_706_789_000_000)),
            ("1-2 3 4:5", (14, 3, 14_700 * 1_000_000_000)),
            ("1-2 3 -4", (14, 3, -4 * nanos_per_hour)),
            ("-1-2 -3", (-14, -3, 0)),
            ("+1-2", (14, 0, 0)),
            ("1 2 3", (1, 2, 3 * nanos_per_hour)),
            ("-1 -2 -3", (-1, -2, -3 * nanos_per_hour)),
            ("1 2 -3:4", (1, 2, -11_040 * 1_000_000_000)),
            ("1 2 -3:4:5.6", (1, 2, -11_045_600_000_000)),
            ("-1 -2:3", (0, -1, -7_380 * 1_000_000_000)),
            ("-1 2:3:4.5678", (0, -1, 7_384_567_800_000)),
            ("-1:2:3", (0, 0, -3_723 * 1_000_000_000)),
        ] {
            assert_eq!(triple(parse(text)), Ok(want), "{text:?}");
        }

        for text in ["10", "0", "1 2", "1:2", "bogus"] {
            assert_eq!(
                triple(parse(text)),
                Err(format!("Invalid INTERVAL value '{text}'")),
                "{text:?}"
            );
        }
        for text in ["1:2:3 2", "1-2  1:2:3", "1-2-3", "1:2<3", "  1-2  "] {
            assert!(parse(text).is_err(), "{text:?}");
        }
    }

    #[test]
    fn only_some_combinations_of_punctuation_name_parts() {
        #[rustfmt::skip]
        const ROWS: [(i64, i64, i64); 11] = [
            (2, 2, 1), (2, 1, 1), (2, 0, 1), (1, 0, 1), (0, 0, 1), (2, 0, 0),
            (2, 1, 0), (2, 2, 0), (1, 1, 0), (1, 2, 0), (0, 2, 0),
        ];
        let alphabet = *b"1-: .";
        let mut reached: Vec<(i64, i64, i64)> = Vec::new();
        for len in 0..=7u32 {
            let mut bytes = vec![b'1'; len as usize];
            for n in 0..alphabet.len().pow(len) {
                let mut n = n;
                for slot in &mut bytes {
                    *slot = alphabet[n % alphabet.len()];
                    n /= alphabet.len();
                }
                let text = std::str::from_utf8(&bytes).unwrap();
                if parse(text).is_err() {
                    continue;
                }
                let mut p = 0u8;
                let mut counts = (0i64, 0i64, 0i64);
                for &c in &bytes {
                    match c {
                        b' ' => counts.0 += 1,
                        b':' => counts.1 += 1,
                        b'-' if p.is_ascii_digit() => counts.2 += 1,
                        _ => {}
                    }
                    p = c;
                }
                assert!(
                    ROWS.contains(&counts),
                    "{text:?} parsed with the non-canonical counts {counts:?}"
                );
                reached.push(counts);
            }
        }
        reached.sort_unstable();
        reached.dedup();
        #[rustfmt::skip]
        let canonical = [
            (0, 0, 1), (0, 2, 0), (1, 0, 1), (1, 1, 0),
            (1, 2, 0), (2, 0, 0), (2, 0, 1), (2, 1, 0),
        ];
        assert_eq!(reached, canonical);
    }

    #[test]
    fn an_iso8601_duration_starts_with_p() {
        #[rustfmt::skip]
        let accepted = [
            ("PT", (0, 0, 0)), ("P-1Y2Y-1Y", (0, 0, 0)), ("P100Y1M-1M-99Y", (12, 0, 0)),
            ("P25M", (25, 0, 0)), ("P1Y-1M", (11, 0, 0)), ("P10W", (0, 70, 0)),
            ("PT3H60M", (0, 0, 4 * 3_600_000_000_000)), ("PT5M-10M", (0, 0, -300_000_000_000)),
            ("PT-0,1S", (0, 0, -100_000_000)), ("P3D2M1YT6,789S5M4H", (14, 3, 14_706_789_000_000)),
            ("P-3D-2M-1YT-6.789S-5M-4H", (-14, -3, -14_706_789_000_000)),
            ("P10000Y100Y-200Y", (118_800, 0, 0)), ("P-3660000D-1D2D", (0, -3_659_999, 0)),
        ];
        for (text, want) in accepted {
            assert_eq!(triple(parse(text)), Ok(want), "{text:?}");
        }

        #[rustfmt::skip]
        let rejected = [
            ("P", "At least one datetime part must be defined in the interval"),
            ("P--1Y", "Expected number at '-'"),
            ("P-", "Expected number at end of string"),
            ("P1", "Unexpected end of input in the date portion of interval"),
            ("PTT", "Unexpected duplicate time separator 'T'"),
            ("PT1HT1M", "Unexpected duplicate time separator 'T'"),
            ("P1YM", "Unexpected 'M'"),
            ("P1M ", "Unexpected ' '"),
            ("PT.1S", "Unexpected '.'"),
            ("P-1S", "Unexpected 'S' in the date portion of interval"),
            ("PT1D", "Unexpected 'D' in the time portion of interval"),
            ("P1Y2M<3D", "Unexpected '<'"),
            ("P-aY2M3D", "Expected number at 'a'"),
            ("P1.Y", "Fractional values are only allowed for seconds part 'S', but were used for 'Y'"),
            ("PT99999999999999999999999999999H",
             "Cannot convert '99999999999999999999999999999' to integer"),
        ];
        for (text, want) in rejected {
            assert_eq!(
                triple(parse(text)),
                Err(format!("Invalid INTERVAL value '{text}': {want}")),
                "{text:?}"
            );
        }

        #[rustfmt::skip]
        let out_of_range = [
            ("P9223372036854775807Y", "int64 overflow: 12 * 9223372036854775807"),
            ("P-10001Y", "Interval field months '-120012' is out of range -120000 to 120000"),
            ("PT0.1234567890S", "Invalid INTERVAL value ''"),
            ("PT0.1234567890S5H", "Invalid INTERVAL value '5H'"),
        ];
        for (text, message) in out_of_range {
            assert_eq!(triple(parse(text)), Err(message.to_string()), "{text:?}");
        }

        for text in ["p1Y", " P1Y"] {
            assert_eq!(
                triple(parse(text)),
                Err(format!("Invalid INTERVAL value '{text}'")),
                "{text:?}"
            );
        }
    }

    #[test]
    fn an_iso8601_duration_ends_at_a_nul_character() {
        assert_eq!(triple(parse("P\u{0}1Y")), Ok((0, 0, 0)));
        assert_eq!(triple(parse("P1Y\u{0}")), Ok((12, 0, 0)));
        assert_eq!(
            triple(parse("\u{0}P1Y")),
            Err("Invalid INTERVAL value '\u{0}P1Y'".to_string())
        );
    }

    #[test]
    fn each_part_has_its_own_range() {
        assert!(Interval::new(MAX_MONTHS, MAX_DAYS, MAX_NANOS).is_ok());
        assert!(Interval::new(-MAX_MONTHS, -MAX_DAYS, -MAX_NANOS).is_ok());
        for (months, days, nanos, message) in [
            (
                120_001,
                0,
                0,
                "Interval field months '120001' is out of range -120000 to 120000",
            ),
            (
                0,
                -3_660_001,
                0,
                "Interval field days '-3660001' is out of range -3660000 to 3660000",
            ),
            (
                0,
                0,
                MAX_NANOS + 1,
                "Interval field nanoseconds '316224000000000000001' is out of range \
                 -316224000000000000000 to 316224000000000000000",
            ),
        ] {
            assert_eq!(Interval::new(months, days, nanos), Err(message.to_owned()));
        }
    }

    #[test]
    fn an_interval_renders_in_the_fully_expanded_form() {
        #[rustfmt::skip]
        let cases = [
            (0, 0, 0, "0-0 0 0:0:0"),
            (-1, 0, 0, "-0-1 0 0:0:0"),
            (1, 0, 0, "0-1 0 0:0:0"),
            (12, 0, 0, "1-0 0 0:0:0"),
            (13, 0, 0, "1-1 0 0:0:0"),
            (-12, 0, 0, "-1-0 0 0:0:0"),
            (12345, 0, 0, "1028-9 0 0:0:0"),
            (0, -100_000, 0, "0-0 -100000 0:0:0"),
            (0, 0, 1, "0-0 0 0:0:0.000000001"),
            (0, 0, -999, "0-0 0 -0:0:0.000000999"),
            (0, 0, 1_000, "0-0 0 0:0:0.000001"),
            (0, 0, 1_001, "0-0 0 0:0:0.000001001"),
            (0, 0, 100_000, "0-0 0 0:0:0.000100"),
            (0, 0, 1_000_000, "0-0 0 0:0:0.001"),
            (0, 0, 601 * 60 * 1_000_000_000, "0-0 0 10:1:0"),
            (0, 0, -90 * 1_000_000_000, "0-0 0 -0:1:30"),
            (0, 0, -100 * 3_600_000_000_000, "0-0 0 -100:0:0"),
            (123, 4567, 89 * 3_600_000_000_000 + 12 * 60_000_000_000 + 34_000_056_789,
             "10-3 4567 89:12:34.000056789"),
            (123, -4567, 89 * 3_600_000_000_000 + 12 * 60_000_000_000 + 34_000_056_789,
             "10-3 -4567 89:12:34.000056789"),
            (-123, 4567, -(89 * 3_600_000_000_000 + 12 * 60_000_000_000 + 34_000_056_789),
             "-10-3 4567 -89:12:34.000056789"),
        ];
        for (months, days, nanos, want) in cases {
            let interval = Interval::new(months, days, nanos).unwrap();
            assert_eq!(interval.to_string(), want);
        }
    }

    #[test]
    fn a_rendered_interval_parses_back_to_itself() {
        #[rustfmt::skip]
        let cases = [
            (0, 0, 0), (14, 3, 14_706_789_000_000), (-14, -3, -14_706_789_000_000),
            (-1, 2, -3), (120_000, 3_660_000, 1_000), (-120_000, -3_660_000, -100_000),
        ];
        for (months, days, nanos) in cases {
            let interval = Interval::new(months, days, nanos).unwrap();
            assert_eq!(parse(&interval.to_string()), Ok(interval));
        }
    }

    #[test]
    fn the_fraction_limit_is_nine_digits_through_the_cast_entry_point() {
        assert_eq!(triple(parse("0:0:0.000000001")), Ok((0, 0, 1)), "nine");
        assert!(parse("0:0:0.0000000001").is_err(), "ten");
        assert_eq!(triple(parse("PT0.000000001S")), Ok((0, 0, 1)));
        assert!(parse("PT0.0000000001S").is_err());
    }

    #[test]
    fn the_spelled_out_weekdays_parse_and_are_then_rejected() {
        assert_eq!(P::parse("week_monday"), Some(P::WeekMonday));
        assert!(P::parse("WEEK_MONDAY").unwrap().is_named_weekday());
        assert!(!P::parse("WEEK").unwrap().is_named_weekday());
        assert_eq!(P::parse("MOMENT"), None);
    }
}

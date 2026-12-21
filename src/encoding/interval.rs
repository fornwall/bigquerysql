//! `INTERVAL` values: their parts, ranges, text forms and constructors.
//!
//! An interval keeps months, days and nanoseconds as three independently
//! signed parts, each within BigQuery's range of 10,000 years. Errors are
//! BigQuery's messages.

use super::int64::parse_base_10;
use crate::ascii::is_space;

use crate::types::DateTimestampPart;

/// An `INTERVAL` value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Interval {
    /// The year and month part, in months, within `±`[`MAX_MONTHS`].
    pub months: i64,
    /// The day part, within `±`[`MAX_DAYS`].
    pub days: i64,
    /// The time part, in nanoseconds, within `±`[`MAX_NANOS`].
    pub nanos: i128,
}

/// Months in a year.
pub const MONTHS_IN_YEAR: i64 = 12;
const MONTHS_IN_QUARTER: i64 = 3;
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
pub const MAX_MONTHS: i64 = 12 * MAX_YEARS;
/// The largest magnitude of the day part: 10,000 years of 366 days.
pub const MAX_DAYS: i64 = 366 * MAX_YEARS;
/// The largest magnitude of the time part in microseconds: [`MAX_DAYS`] days.
pub(crate) const MAX_MICROS: i64 = 86_400 * MICROS_IN_SECOND * MAX_DAYS;
/// The largest magnitude of the time part in nanoseconds: [`MAX_DAYS`] days.
pub const MAX_NANOS: i128 = 1000 * MAX_MICROS as i128;

fn parsing_error(input: &str) -> String {
    format!("Invalid INTERVAL value '{input}'")
}

/// Checks that the interval part `field` lies within `min..=max`.
///
/// # Errors
///
/// BigQuery's out-of-range message naming `field` and the bounds.
pub fn validate<T: PartialOrd + std::fmt::Display>(
    value: T,
    min: T,
    max: T,
    field: &str,
) -> Result<(), String> {
    if value <= max && value >= min {
        return Ok(());
    }
    Err(format!(
        "Interval field {field} '{value}' is out of range {min} to {max}"
    ))
}

fn from_months(months: i64) -> Result<Interval, String> {
    from_months_days_nanos(months, 0, 0)
}

fn from_days(days: i64) -> Result<Interval, String> {
    from_months_days_nanos(0, days, 0)
}

fn from_micros(micros: i64) -> Result<Interval, String> {
    validate(micros, -MAX_MICROS, MAX_MICROS, "microseconds")?;
    Ok(Interval {
        months: 0,
        days: 0,
        nanos: i128::from(micros) * 1000,
    })
}

fn from_months_days_nanos(months: i64, days: i64, nanos: i128) -> Result<Interval, String> {
    validate(months, -MAX_MONTHS, MAX_MONTHS, "months")?;
    validate(days, -MAX_DAYS, MAX_DAYS, "days")?;
    validate(nanos, -MAX_NANOS, MAX_NANOS, "nanoseconds")?;
    Ok(Interval {
        months,
        days,
        nanos,
    })
}

fn multiply(a: i64, b: i64) -> Result<i64, String> {
    a.checked_mul(b)
        .ok_or_else(|| format!("int64 overflow: {a} * {b}"))
}

fn add(a: i64, b: i64) -> Result<i64, String> {
    a.checked_add(b)
        .ok_or_else(|| format!("int64 overflow: {a} + {b}"))
}

/// BigQuery's canonical text of an interval, `Y-M D H:M:S[.F]`.
///
/// The month and time parts carry their own sign. The fraction has 3, 6 or 9
/// digits, as many as its nonzero digits need.
///
/// ```
/// use bigquerysql::encoding::interval::render;
///
/// assert_eq!(render(-14, 3, 4_500_000_000), "-1-2 3 0:0:4.500");
/// ```
pub fn render(months: i64, days: i64, nanos: i128) -> String {
    use std::fmt::Write as _;

    let total_months = months.unsigned_abs();
    let years = total_months / 12;
    let rem_months = total_months % 12;

    let negative_nanos = nanos < 0;
    let mut total_nanos = nanos.unsigned_abs();
    let nanos_in_hour = NANOS_IN_HOUR.unsigned_abs();
    let nanos_in_minute = NANOS_IN_MINUTE.unsigned_abs();
    let nanos_in_second = NANOS_IN_SECOND.unsigned_abs();
    let hours = total_nanos / nanos_in_hour;
    total_nanos -= hours * nanos_in_hour;
    let minutes = total_nanos / nanos_in_minute;
    total_nanos -= minutes * nanos_in_minute;
    let seconds = total_nanos / nanos_in_second;
    total_nanos -= seconds * nanos_in_second;

    let mut out = format!(
        "{}{years}-{rem_months} {days} {}{hours}:{minutes}:{seconds}",
        if months < 0 { "-" } else { "" },
        if negative_nanos { "-" } else { "" },
    );
    if total_nanos != 0 {
        let millis = total_nanos / 1_000_000;
        total_nanos -= millis * 1_000_000;
        let _ = write!(out, ".{millis:03}");
        if total_nanos != 0 {
            let micros = total_nanos / 1000;
            let nanos = total_nanos % 1000;
            let _ = write!(out, "{micros:03}");
            if nanos != 0 {
                let _ = write!(out, "{nanos:03}");
            }
        }
    }
    out
}

const MAX_FRACTION_DIGITS: usize = 9;

fn nanos_from_fraction_digits(input: &str, digits: &str) -> Result<i128, String> {
    let Some(nano_fractions) = parse_base_10(digits) else {
        return Err(parsing_error(input));
    };
    let Some(widen) = MAX_FRACTION_DIGITS.checked_sub(digits.len()) else {
        return Err(parsing_error(input));
    };
    Ok(i128::from(nano_fractions) * 10i128.pow(widen as u32))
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
    use DateTimestampPart::{
        Day, Hour, Microsecond, Millisecond, Minute, Month, Quarter, Second, Week, Year,
    };
    let bytes = input.as_bytes();
    if bytes.is_empty() || is_space(bytes[0]) || is_space(bytes[bytes.len() - 1]) {
        return Err(parsing_error(input));
    }
    if part == DateTimestampPart::Second && input.contains('.') {
        let mut s = input;
        let sign = take_sign(&mut s);
        let seconds_text = split_digits(&mut s).unwrap_or("");
        let Some(digits) = fraction(&mut s) else {
            return Err(parsing_error(input));
        };
        if !s.is_empty() {
            return Err(parsing_error(input));
        }
        let seconds = match seconds_text {
            "" => 0,
            digits => parse_base_10(digits).ok_or_else(|| parsing_error(input))?,
        };
        let nano_fractions = nanos_from_fraction_digits(input, digits)?;
        let mut nanos = NANOS_IN_SECOND * i128::from(seconds) + nano_fractions;
        if sign == Some('-') {
            nanos = -nanos;
        }
        return from_months_days_nanos(0, 0, nanos);
    }

    let Some(value) = parse_base_10(input) else {
        return Err(parsing_error(input));
    };
    match part {
        Year => from_months(multiply(MONTHS_IN_YEAR, value)?),
        Quarter => from_months(multiply(MONTHS_IN_QUARTER, value)?),
        Month => from_months(value),
        Week => from_days(multiply(DAYS_IN_WEEK, value)?),
        Day => from_days(value),
        Hour => from_micros(multiply(MICROS_IN_HOUR, value)?),
        Minute => from_micros(multiply(MICROS_IN_MINUTE, value)?),
        Second => from_micros(multiply(MICROS_IN_SECOND, value)?),
        Millisecond => from_micros(multiply(MICROS_IN_MILLI, value)?),
        Microsecond => from_micros(value),
        other => Err(format!(
            "Unsupported interval datetime field {}",
            other.name()
        )),
    }
}

/// The interval `INTERVAL value part` denotes for an integer `value`.
///
/// # Errors
///
/// When `part` is not an interval part or the result is out of range.
pub fn from_integer(value: i64, part: DateTimestampPart) -> Result<Interval, String> {
    use DateTimestampPart::{
        Day, Hour, Microsecond, Millisecond, Minute, Month, Quarter, Second, Week, Year,
    };
    match part {
        Year => from_ymdhms(value, 0, 0, 0, 0, 0),
        Quarter => from_ymdhms(0, multiply(MONTHS_IN_QUARTER, value)?, 0, 0, 0, 0),
        Month => from_ymdhms(0, value, 0, 0, 0, 0),
        Week => from_ymdhms(0, 0, multiply(DAYS_IN_WEEK, value)?, 0, 0, 0),
        Day => from_ymdhms(0, 0, value, 0, 0, 0),
        Hour => from_ymdhms(0, 0, 0, value, 0, 0),
        Minute => from_ymdhms(0, 0, 0, 0, value, 0),
        Second => from_ymdhms(0, 0, 0, 0, 0, value),
        Millisecond => from_micros(multiply(MICROS_IN_MILLI, value)?),
        Microsecond => from_micros(value),
        other => Err(format!("Invalid interval datetime field {}", other.name())),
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
    let nanos = NANOS_IN_HOUR * i128::from(hours)
        + NANOS_IN_MINUTE * i128::from(minutes)
        + NANOS_IN_SECOND * i128::from(seconds);
    from_months_days_nanos(months, days, nanos)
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
    let invalid_fields = || {
        Err(format!(
            "Invalid interval datetime fields: {} TO {}",
            from.name(),
            to.name()
        ))
    };
    let mut f = Fields::default();
    let mut s = input;
    let has_fraction = to == Second && input.contains('.');
    let mut parsed = match (from, to) {
        (Year, Month) => year_head(&mut s, &mut f),
        (Year, Day) => year_head(&mut s, &mut f).and_then(|()| space_days(&mut s, &mut f)),
        (Year, Hour | Minute | Second) => year_head(&mut s, &mut f)
            .and_then(|()| space_days(&mut s, &mut f))
            .and_then(|()| space_time(&mut s, &mut f, time_to(to))),
        (Month, Day) => month_head(&mut s, &mut f).and_then(|()| space_days(&mut s, &mut f)),
        (Month, Hour | Minute | Second) => month_head(&mut s, &mut f)
            .and_then(|()| space_days(&mut s, &mut f))
            .and_then(|()| space_time(&mut s, &mut f, time_to(to))),
        (Day, Hour | Minute | Second) => {
            days_field(&mut s, &mut f).and_then(|()| space_time(&mut s, &mut f, time_to(to)))
        }
        (Hour, Minute | Second) => time_run(&mut s, &mut f, TimeFrom::Hour, time_to(to)),
        (Minute, Second) => time_run(&mut s, &mut f, TimeFrom::Minute, TimeTo::Second),
        _ => return invalid_fields(),
    };
    if has_fraction {
        parsed = parsed.and_then(|()| fraction_tail(&mut s, &mut f));
    }
    if parsed.is_none() || !s.is_empty() {
        return Err(parsing_error(input));
    }

    let years_as_months = multiply(MONTHS_IN_YEAR, f.years)?;
    let mut months = add(years_as_months, f.months)?;
    if f.sign_months == Some('-') {
        months = -months;
    }
    let mut nanos = NANOS_IN_HOUR * i128::from(f.hours)
        + NANOS_IN_MINUTE * i128::from(f.minutes)
        + NANOS_IN_SECOND * i128::from(f.seconds);
    if !f.fraction_digits.is_empty() {
        nanos += nanos_from_fraction_digits(input, f.fraction_digits)?;
    }
    if f.sign_nanos == Some('-') {
        nanos = -nanos;
    }
    from_months_days_nanos(months, f.days, nanos)
}

fn time_to(to: DateTimestampPart) -> TimeTo {
    match to {
        DateTimestampPart::Hour => TimeTo::Hour,
        DateTimestampPart::Minute => TimeTo::Minute,
        _ => TimeTo::Second,
    }
}

/// Parses `input` as `CAST(input AS INTERVAL)` does: an ISO 8601 duration
/// starting with `P`, or the form that [`render`] produces, possibly with
/// leading or trailing parts omitted (`1-2 3 4:5:6`, `1-2 3`, `3 4:5`,
/// `4:5:6`), the shape read off its punctuation.
///
/// # Errors
///
/// When `input` is neither form or the result is out of range.
pub fn parse(input: &str) -> Result<Interval, String> {
    if input.starts_with('P') {
        return Iso8601Parser::default().parse(input);
    }
    parse_inferring_parts(input)
}

fn parse_inferring_parts(input: &str) -> Result<Interval, String> {
    use DateTimestampPart::{Day, Hour, Minute, Month, Second, Year};

    let mut previous = 0u8;
    let mut spaces = 0usize;
    let mut colons = 0usize;
    let mut dashes = 0usize;
    for &c in input.as_bytes() {
        if c == b' ' {
            spaces += 1;
        } else if c == b':' {
            colons += 1;
        } else if c == b'-' && previous.is_ascii_digit() {
            dashes += 1;
        }
        previous = c;
    }

    let (from, to) = match (spaces, colons, dashes) {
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

#[derive(Default)]
struct Iso8601Parser<'a> {
    input: &'a str,
    digits: &'a str,
    decimal_point: &'a str,
    decimal_digits: &'a str,
}

const EOF: char = '\0';

fn print_char(c: char) -> String {
    if c == EOF {
        return "end of input".to_string();
    }
    format!("'{c}'")
}

impl<'a> Iso8601Parser<'a> {
    fn parse(&mut self, input: &'a str) -> Result<Interval, String> {
        let iso = |detail: &str| Err(format!("{}: {detail}", parsing_error(input)));
        self.input = input;
        if self.get_char() != 'P' {
            return iso("Interval must start with 'P'");
        }
        if self.input.is_empty() {
            return iso("At least one datetime part must be defined in the interval");
        }

        let mut in_time_part = false;
        let mut years: i64 = 0;
        let mut months: i64 = 0;
        let mut weeks: i64 = 0;
        let mut days: i64 = 0;
        let mut hours: i64 = 0;
        let mut minutes: i64 = 0;
        let mut seconds: i64 = 0;
        let mut nano_fractions: i128 = 0;
        loop {
            let mut sign = false;
            let c = self.input.chars().next().unwrap_or(EOF);
            if c == EOF {
                break;
            }
            if !c.is_ascii_digit() {
                let c = self.get_char();
                if c == '-' {
                    sign = true;
                } else if c == 'T' {
                    if in_time_part {
                        return iso("Unexpected duplicate time separator 'T'");
                    }
                    in_time_part = true;
                    continue;
                } else {
                    return iso(&format!("Unexpected {}", print_char(c)));
                }
            }
            self.parse_number(input)?;
            let Some(number) = parse_base_10(self.digits) else {
                return iso(&format!("Cannot convert '{}' to integer", self.digits));
            };
            let number = if sign { -number } else { number };
            let c = self.get_char();
            if in_time_part {
                match c {
                    'H' => hours = add(hours, number)?,
                    'M' => minutes = add(minutes, number)?,
                    'S' => {
                        seconds = add(seconds, number)?;
                        if !self.decimal_point.is_empty() {
                            let fraction =
                                nanos_from_fraction_digits(self.input, self.decimal_digits)?;
                            nano_fractions += if sign { -fraction } else { fraction };
                        }
                    }
                    _ => {
                        return iso(&format!(
                            "Unexpected {} in the time portion of interval",
                            print_char(c)
                        ));
                    }
                }
            } else {
                match c {
                    'Y' => years = add(years, number)?,
                    'M' => months = add(months, number)?,
                    'W' => weeks = add(weeks, number)?,
                    'D' => days = add(days, number)?,
                    _ => {
                        return iso(&format!(
                            "Unexpected {} in the date portion of interval",
                            print_char(c)
                        ));
                    }
                }
            }
            if !self.decimal_point.is_empty() && c != 'S' {
                return iso(&format!(
                    "Fractional values are only allowed for seconds part 'S', but were used for {}",
                    print_char(c)
                ));
            }
        }

        let year_months = multiply(MONTHS_IN_YEAR, years)?;
        let months = add(months, year_months)?;
        let week_days = multiply(DAYS_IN_WEEK, weeks)?;
        let days = add(days, week_days)?;
        let nanos = NANOS_IN_HOUR * i128::from(hours)
            + NANOS_IN_MINUTE * i128::from(minutes)
            + NANOS_IN_SECOND * i128::from(seconds)
            + nano_fractions;
        from_months_days_nanos(months, days, nanos)
    }

    fn parse_number(&mut self, full_input_for_error: &str) -> Result<(), String> {
        self.digits = "";
        self.decimal_point = "";
        self.decimal_digits = "";
        let mut rest = self.input;
        let Some(digits) = split_digits(&mut rest) else {
            return Err(format!(
                "{}: Expected number at {}",
                parsing_error(full_input_for_error),
                match self.input.chars().next() {
                    None => "end of string".to_string(),
                    Some(c) => print_char(c),
                }
            ));
        };
        self.digits = digits;
        if let Some(separator) = rest.get(..1).filter(|s| *s == "." || *s == ",") {
            self.decimal_point = separator;
            rest = &rest[1..];
            self.decimal_digits = split_digits(&mut rest).unwrap_or("");
        }
        self.input = rest;
        Ok(())
    }

    fn get_char(&mut self) -> char {
        match self.input.chars().next() {
            None => EOF,
            Some(c) => {
                self.input = &self.input[c.len_utf8()..];
                c
            }
        }
    }
}

fn take_sign(s: &mut &str) -> Option<char> {
    let c = s.as_bytes().first().copied()?;
    if c == b'-' || c == b'+' {
        *s = &s[1..];
        return Some(char::from(c));
    }
    None
}

fn split_digits<'a>(s: &mut &'a str) -> Option<&'a str> {
    let end = s
        .as_bytes()
        .iter()
        .position(|c| !c.is_ascii_digit())
        .unwrap_or(s.len());
    if end == 0 {
        return None;
    }
    let (digits, rest) = s.split_at(end);
    *s = rest;
    Some(digits)
}

fn take_uint(s: &mut &str) -> Option<i64> {
    let mut rest = *s;
    let digits = split_digits(&mut rest)?;
    let value = digits.parse::<i64>().ok()?;
    *s = rest;
    Some(value)
}

fn take_int(s: &mut &str) -> Option<i64> {
    let mut rest = *s;
    let sign = take_sign(&mut rest);
    let digits = split_digits(&mut rest)?;
    if sign == Some('+') && digits.len() + 1 > 32 {
        return None;
    }
    let value = s[..s.len() - rest.len()].parse::<i64>().ok()?;
    *s = rest;
    Some(value)
}

fn expect(s: &mut &str, c: char) -> Option<()> {
    let rest = s.strip_prefix(c)?;
    *s = rest;
    Some(())
}

#[derive(Default)]
struct Fields<'a> {
    sign_months: Option<char>,
    sign_nanos: Option<char>,
    years: i64,
    months: i64,
    days: i64,
    hours: i64,
    minutes: i64,
    seconds: i64,
    fraction_digits: &'a str,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TimeFrom {
    Hour,
    Minute,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TimeTo {
    Hour,
    Minute,
    Second,
}

fn year_head(s: &mut &str, f: &mut Fields) -> Option<()> {
    f.sign_months = take_sign(s);
    f.years = take_uint(s)?;
    expect(s, '-')?;
    f.months = take_uint(s)?;
    Some(())
}

fn month_head(s: &mut &str, f: &mut Fields) -> Option<()> {
    f.sign_months = take_sign(s);
    f.months = take_uint(s)?;
    Some(())
}

fn days_field(s: &mut &str, f: &mut Fields) -> Option<()> {
    f.days = take_int(s)?;
    Some(())
}

fn space_days(s: &mut &str, f: &mut Fields) -> Option<()> {
    expect(s, ' ')?;
    days_field(s, f)
}

fn time_run(s: &mut &str, f: &mut Fields, from: TimeFrom, to: TimeTo) -> Option<()> {
    f.sign_nanos = take_sign(s);
    match from {
        TimeFrom::Hour => {
            f.hours = take_uint(s)?;
            if to == TimeTo::Hour {
                return Some(());
            }
            expect(s, ':')?;
            f.minutes = take_uint(s)?;
            if to == TimeTo::Minute {
                return Some(());
            }
            expect(s, ':')?;
            f.seconds = take_uint(s)?;
        }
        TimeFrom::Minute => {
            f.minutes = take_uint(s)?;
            expect(s, ':')?;
            f.seconds = take_uint(s)?;
        }
    }
    Some(())
}

fn space_time(s: &mut &str, f: &mut Fields, to: TimeTo) -> Option<()> {
    expect(s, ' ')?;
    time_run(s, f, TimeFrom::Hour, to)
}

fn fraction<'a>(s: &mut &'a str) -> Option<&'a str> {
    expect(s, '.')?;
    split_digits(s)
}

fn fraction_tail<'a>(s: &mut &'a str, f: &mut Fields<'a>) -> Option<()> {
    f.fraction_digits = fraction(s)?;
    Some(())
}

#[cfg(test)]
mod tests {
    use super::{
        DateTimestampPart as P, from_integer, parse, parse_from_string, parse_range_from_string,
        render,
    };

    fn triple(r: Result<super::Interval, String>) -> Result<(i64, i64, i128), String> {
        r.map(|v| (v.months, v.days, v.nanos))
    }

    #[test]
    fn a_part_qualified_image_is_read_against_that_part() {
        #[rustfmt::skip]
        let cases = [
            ("0.123456789", P::Second, Ok((0, 0, 123_456_789))),
            ("0.123456", P::Second, Ok((0, 0, 123_456_000))),
            ("0.1234567890", P::Second, Err("Invalid INTERVAL value '0.1234567890'".to_string())),
            ("1", P::DayOfWeek, Err("Unsupported interval datetime field DAYOFWEEK".to_string())),
        ];
        for (image, part, want) in cases {
            assert_eq!(
                triple(parse_from_string(image, part)),
                want,
                "{image:?} {part:?}: an INTERVAL keeps nanoseconds, because BigQuery has neither \
                 TIMESTAMP_NANOS nor ENFORCE_MICROS_MODE_IN_INTERVAL_TYPE, and the enforcement \
                 wants the second"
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
                    "{value} {part:?}: the two accept the same integers, and only their rejections \
                     are worded apart"
                );
            }
        }
    }

    #[test]
    fn an_integer_and_its_quoted_spelling_are_rejected_in_different_words() {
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
            let part_name = part.name();
            assert_eq!(
                triple(from_integer(value, part)),
                Err(integer.clone()),
                "real_bigquery on bigquerytest-503519, 2026-10-14: `SELECT INTERVAL {value} \
                 {part_name}` executes to `{integer}; error in INTERVAL expression`"
            );
            assert_eq!(
                triple(parse_from_string(&value.to_string(), part)),
                Err(quoted.clone()),
                "real_bigquery on bigquerytest-503519, 2026-10-14: `SELECT INTERVAL '{value}' \
                 {part_name}` is rejected at [1:8] with `{quoted}`"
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
    fn an_unlisted_part_pair_is_named_rather_than_reported_as_a_bad_value() {
        for (from, to, want) in [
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
        for (image, from, to, want) in cases {
            assert_eq!(
                triple(parse_range_from_string(image, from, to)),
                want,
                "{image:?}"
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
            assert_eq!(super::take_int(&mut rest), value, "{input:?}");
            assert_eq!(rest, remaining, "{input:?}");
        }
    }

    #[test]
    fn the_part_inferring_overload_reads_the_shape_off_the_punctuation() {
        let nanos_per_hour = 3_600_000_000_000i128;
        for (image, want) in [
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
            assert_eq!(triple(parse(image)), Ok(want), "{image:?}");
        }

        for image in ["10", "0", "1 2", "1:2"] {
            assert_eq!(
                triple(parse(image)),
                Err(format!("Invalid INTERVAL value '{image}'")),
                "{image:?}"
            );
        }
        for image in ["1:2:3 2", "1-2  1:2:3", "1-2-3", "1:2<3", "  1-2  "] {
            assert!(parse(image).is_err(), "{image:?}");
        }
    }

    #[test]
    fn inferred_parts_accept_only_supported_punctuation_shapes() {
        #[rustfmt::skip]
        const ROWS: [(i64, i64, i64); 11] = [
            (2, 2, 1), (2, 1, 1), (2, 0, 1), (1, 0, 1), (0, 0, 1), (2, 0, 0),
            (2, 1, 0), (2, 2, 0), (1, 1, 0), (1, 2, 0), (0, 2, 0),
        ];
        let alphabet = *b"1-: .";
        let mut reached: Vec<(i64, i64, i64)> = Vec::new();
        for len in 0..=7u32 {
            let mut image = vec![b'1'; len as usize];
            for n in 0..alphabet.len().pow(len) {
                let mut n = n;
                for slot in &mut image {
                    *slot = alphabet[n % alphabet.len()];
                    n /= alphabet.len();
                }
                let text = std::str::from_utf8(&image).expect("ASCII");
                if parse(text).is_err() {
                    continue;
                }
                let mut p = 0u8;
                let mut counts = (0i64, 0i64, 0i64);
                for &c in &image {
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
    fn an_iso8601_image_is_recognised_by_its_leading_p() {
        #[rustfmt::skip]
        let accepted = [
            ("PT", (0, 0, 0)), ("P-1Y2Y-1Y", (0, 0, 0)), ("P100Y1M-1M-99Y", (12, 0, 0)),
            ("P25M", (25, 0, 0)), ("P1Y-1M", (11, 0, 0)), ("P10W", (0, 70, 0)),
            ("PT3H60M", (0, 0, 4 * 3_600_000_000_000)), ("PT5M-10M", (0, 0, -300_000_000_000)),
            ("PT-0,1S", (0, 0, -100_000_000)), ("P3D2M1YT6,789S5M4H", (14, 3, 14_706_789_000_000)),
            ("P-3D-2M-1YT-6.789S-5M-4H", (-14, -3, -14_706_789_000_000)),
            ("P10000Y100Y-200Y", (118_800, 0, 0)), ("P-3660000D-1D2D", (0, -3_659_999, 0)),
        ];
        for (image, want) in accepted {
            assert_eq!(triple(parse(image)), Ok(want), "{image:?}");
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
        for (image, want) in rejected {
            assert_eq!(
                triple(parse(image)),
                Err(format!("Invalid INTERVAL value '{image}': {want}")),
                "{image:?}"
            );
        }

        #[rustfmt::skip]
        let out_of_range = [
            ("P9223372036854775807Y", "int64 overflow: 12 * 9223372036854775807"),
            ("P-10001Y", "Interval field months '-120012' is out of range -120000 to 120000"),
            ("PT0.1234567890S", "Invalid INTERVAL value ''"),
        ];
        for (image, message) in out_of_range {
            assert_eq!(triple(parse(image)), Err(message.to_string()), "{image:?}");
        }

        for image in ["p1Y", " P1Y"] {
            assert_eq!(
                triple(parse(image)),
                Err(format!("Invalid INTERVAL value '{image}'")),
                "{image:?}"
            );
        }
    }

    #[test]
    fn bigquery_ends_an_iso8601_interval_image_at_a_nul_byte() {
        assert_eq!(triple(parse("P\u{0}1Y")), Ok((0, 0, 0)));
        assert_eq!(triple(parse("P1Y\u{0}")), Ok((12, 0, 0)));
        assert_eq!(
            triple(parse("\u{0}P1Y")),
            Err("Invalid INTERVAL value '\u{0}P1Y'".to_string())
        );
    }

    #[test]
    fn an_interval_renders_in_the_fully_expanded_form() {
        #[rustfmt::skip]
        let cases = [
            (0, 0, 0, "0-0 0 0:0:0"),
            (-1, 0, 0, "-0-1 0 0:0:0"),
            (12, 0, 0, "1-0 0 0:0:0"),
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
            (0, 0, -100 * 3_600_000_000_000, "0-0 0 -100:0:0"),
            (123, 4567, 89 * 3_600_000_000_000 + 12 * 60_000_000_000 + 34_000_056_789,
             "10-3 4567 89:12:34.000056789"),
            (123, -4567, 89 * 3_600_000_000_000 + 12 * 60_000_000_000 + 34_000_056_789,
             "10-3 -4567 89:12:34.000056789"),
            (-123, 4567, -(89 * 3_600_000_000_000 + 12 * 60_000_000_000 + 34_000_056_789),
             "-10-3 4567 -89:12:34.000056789"),
        ];
        for (months, days, nanos, want) in cases {
            assert_eq!(render(months, days, nanos), want, "{months} {days} {nanos}");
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
            let image = render(months, days, nanos);
            assert_eq!(triple(parse(&image)), Ok((months, days, nanos)), "{image}");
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
        assert!(P::parse("WEEK_MONDAY").unwrap().is_spelled_out_weekday());
        assert!(!P::parse("WEEK").unwrap().is_spelled_out_weekday());
        assert_eq!(P::parse("MOMENT"), None);
    }
}

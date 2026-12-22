//! `RANGE` values: their endpoints, text and JSON forms, and parser.

use super::{temporal, trim_ascii_space};
use crate::ascii::EqIgnoreCase as _;
use std::cmp::Ordering;
use std::fmt;

/// The element type of a `RANGE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RangeElement {
    /// `RANGE<DATE>`.
    Date,
    /// `RANGE<DATETIME>`.
    Datetime,
    /// `RANGE<TIMESTAMP>`.
    Timestamp,
}

impl RangeElement {
    /// The element type's SQL name, such as `DATE`.
    pub fn name(self) -> &'static str {
        match self {
            RangeElement::Date => "DATE",
            RangeElement::Datetime => "DATETIME",
            RangeElement::Timestamp => "TIMESTAMP",
        }
    }

    /// An endpoint's date, and time after `separator`, in UTC.
    fn civil_text(self, value: i128, separator: char) -> String {
        match self {
            RangeElement::Date => temporal::render_date(
                i32::try_from(value).expect("a DATE endpoint is inside the DATE domain"),
            ),
            RangeElement::Datetime => {
                let (days, nanos) = temporal::civil_nanos_parts(value);
                temporal::render_datetime(days, nanos, separator)
            }
            RangeElement::Timestamp => temporal::render_civil_picos(value, separator),
        }
    }

    fn invalid_endpoint(self, text: &str) -> String {
        match self {
            RangeElement::Date => format!("Invalid date: '{text}'"),
            RangeElement::Datetime => format!("Invalid datetime string \"{text}\""),
            RangeElement::Timestamp => format!("Invalid timestamp: '{text}'"),
        }
    }
}

/// A `RANGE` value, the half-open interval `[start, end)`.
///
/// Endpoints count days since 1970-01-01 for `DATE`, nanoseconds since
/// 1970-01-01T00:00:00 for `DATETIME`, and picoseconds since the Unix epoch
/// for `TIMESTAMP`. `None` is an unbounded endpoint.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct RangeValue {
    /// The element type, which sets the endpoints' unit.
    pub element: RangeElement,
    /// The inclusive start, or `None` when unbounded.
    pub start: Option<i128>,
    /// The exclusive end, or `None` when unbounded.
    pub end: Option<i128>,
}

/// How range text spells an unbounded endpoint.
const UNBOUNDED: &str = "UNBOUNDED";

/// BigQuery's message for a range whose start is not before its end.
pub(crate) const UNORDERED: &str = "Range start element must be smaller than range end element";

impl RangeValue {
    /// Whether the start is before the end; always true when either is
    /// unbounded.
    pub fn is_ordered(&self) -> bool {
        match (self.start, self.end) {
            (Some(start), Some(end)) => start < end,
            _ => true,
        }
    }

    /// The text `CAST(range AS STRING)` returns, `[start, end)`, with
    /// `UNBOUNDED` for open endpoints and `TIMESTAMP` endpoints printed at the
    /// UTC offsets given in seconds.
    pub fn sql_text(&self, start_offset_seconds: i32, end_offset_seconds: i32) -> String {
        let text = |endpoint, offset_seconds| match (self.element, endpoint) {
            (_, None) => UNBOUNDED.to_string(),
            (RangeElement::Timestamp, Some(picos)) => {
                temporal::render_timestamp(picos, offset_seconds)
            }
            (element, Some(value)) => element.civil_text(value, ' '),
        };
        format!(
            "[{}, {})",
            text(self.start, start_offset_seconds),
            text(self.end, end_offset_seconds)
        )
    }

    /// The text `FORMAT('%T', range)` returns, such as
    /// `RANGE<DATE> "[2024-01-01, UNBOUNDED)"`.
    pub fn format_t(&self, start_offset_seconds: i32, end_offset_seconds: i32) -> String {
        format!(
            "RANGE<{}> \"{}\"",
            self.element.name(),
            self.sql_text(start_offset_seconds, end_offset_seconds)
        )
    }

    /// The range as `TO_JSON_STRING` writes it: `{"start":...,"end":...}` with
    /// ISO 8601 endpoint strings (UTC with `Z` for `TIMESTAMP`) and `null`
    /// for unbounded ones.
    pub fn json_object(&self) -> String {
        let (start, end) = (self.json_endpoint(self.start), self.json_endpoint(self.end));
        format!("{{\"start\":{start},\"end\":{end}}}")
    }

    /// [`json_object`](Self::json_object) with its members in key order, as a
    /// stored `JSON` value keeps them.
    pub fn json_object_sorted(&self) -> String {
        let (start, end) = (self.json_endpoint(self.start), self.json_endpoint(self.end));
        format!("{{\"end\":{end},\"start\":{start}}}")
    }

    fn json_endpoint(&self, endpoint: Option<i128>) -> String {
        let zone = match self.element {
            RangeElement::Timestamp => "Z",
            RangeElement::Date | RangeElement::Datetime => "",
        };
        match endpoint {
            Some(value) => format!("\"{}{zone}\"", self.element.civil_text(value, 'T')),
            None => "null".to_string(),
        }
    }
}

fn stored_unit(element: RangeElement) -> i128 {
    match element {
        RangeElement::Date => 1,
        RangeElement::Datetime => 1_000,
        RangeElement::Timestamp => 1_000_000,
    }
}

/// The endpoints in microseconds for `DATETIME` and `TIMESTAMP` (days for
/// `DATE`), the precision BigQuery stores.
///
/// `None` when an endpoint has a finer fraction or does not fit an `i64`.
pub fn stored_endpoints(value: &RangeValue) -> Option<(Option<i64>, Option<i64>)> {
    let unit = stored_unit(value.element);
    let narrow = |endpoint: Option<i128>| match endpoint {
        None => Some(None),
        Some(v) if v % unit != 0 => None,
        Some(v) => i64::try_from(v / unit).ok().map(Some),
    };
    Some((narrow(value.start)?, narrow(value.end)?))
}

/// The range whose endpoints [`stored_endpoints`] returns as `start` and
/// `end`.
pub fn from_stored_endpoints(
    element: RangeElement,
    start: Option<i64>,
    end: Option<i64>,
) -> RangeValue {
    let unit = stored_unit(element);
    let widen = |v: Option<i64>| v.map(|v| i128::from(v) * unit);
    RangeValue {
        element,
        start: widen(start),
        end: widen(end),
    }
}

impl PartialOrd for RangeValue {
    fn partial_cmp(&self, other: &RangeValue) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for RangeValue {
    fn cmp(&self, other: &RangeValue) -> Ordering {
        self.element
            .cmp(&other.element)
            .then_with(|| self.start.cmp(&other.start))
            .then_with(|| (self.end.is_none(), self.end).cmp(&(other.end.is_none(), other.end)))
    }
}

impl fmt::Debug for RangeValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.format_t(0, 0))
    }
}

/// What the caller's decoder made of a `TIMESTAMP` endpoint's text.
#[derive(Debug)]
pub enum Decoded {
    /// Picoseconds since the Unix epoch.
    To(i128),
    /// The text is not a timestamp.
    Invalid,
    /// The timestamp is outside `TIMESTAMP`'s range.
    OutOfRange,
    /// The text names this time zone, and the decoder cannot resolve it.
    Undecidable(String),
}

/// Why [`parse`] produced no range.
#[derive(Debug)]
pub enum ParseFailure {
    /// The text is invalid; the message is BigQuery's.
    Invalid(String),
    /// A `TIMESTAMP` endpoint names this time zone, which the decoder could
    /// not resolve.
    Undecidable(String),
}

/// Parses `body` as `CAST(body AS RANGE<element>)` does.
///
/// `body` is `[START, END)` with exactly one space after the comma; each
/// endpoint is `UNBOUNDED`, `NULL` or a value of the element type.
/// `decode_timestamp` decodes `TIMESTAMP` endpoints, so the caller decides how
/// to resolve time zone names; `DATE` and `DATETIME` endpoints are decoded
/// here.
///
/// # Errors
///
/// [`ParseFailure::Invalid`] for malformed or unordered ranges, and
/// [`ParseFailure::Undecidable`] when `decode_timestamp` cannot resolve a
/// zone.
pub fn parse(
    body: &str,
    element: RangeElement,
    decode_timestamp: &mut dyn FnMut(&str) -> Decoded,
) -> Result<RangeValue, ParseFailure> {
    let (start, end) = split(body)?;
    let value = RangeValue {
        element,
        start: parse_endpoint(start, element, decode_timestamp)?,
        end: parse_endpoint(end, element, decode_timestamp)?,
    };
    if !value.is_ordered() {
        return Err(ParseFailure::Invalid(UNORDERED.to_string()));
    }
    Ok(value)
}

fn split(body: &str) -> Result<(&str, &str), ParseFailure> {
    let error = |detail: String| {
        ParseFailure::Invalid(format!(
            "Failed to parse range: range must be formatted exactly as [START, END) {detail}"
        ))
    };
    let not_two_parts = || error("with two parts, START and END, divided with \", \"".to_string());
    let (start, after_comma) = body
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(')'))
        .ok_or_else(|| error(format!("(found {body})")))?
        .split_once(',')
        .filter(|(_, rest)| !rest.contains(','))
        .ok_or_else(not_two_parts)?;
    let end = after_comma.strip_prefix(' ').ok_or_else(not_two_parts)?;
    for (name, part, found) in [("START", start, start), ("END", end, after_comma)] {
        if part != trim_ascii_space(part) {
            return Err(error(format!(
                "with {name} having no leading or trailing spaces, but found: \"{found}\""
            )));
        }
    }
    Ok((start, end))
}

fn parse_endpoint(
    text: &str,
    element: RangeElement,
    decode_timestamp: &mut dyn FnMut(&str) -> Decoded,
) -> Result<Option<i128>, ParseFailure> {
    if text.eq_ignore_case(UNBOUNDED) || text.eq_ignore_case("NULL") {
        return Ok(None);
    }
    let decoded = match element {
        RangeElement::Date => temporal::parse_date(text)
            .and_then(temporal::epoch_day)
            .map_or(Decoded::Invalid, |days| Decoded::To(i128::from(days))),
        RangeElement::Datetime => {
            temporal::datetime_civil_nanos(text).map_or(Decoded::Invalid, Decoded::To)
        }
        RangeElement::Timestamp => decode_timestamp(text),
    };
    match decoded {
        Decoded::To(value) => Ok(Some(value)),
        Decoded::Invalid => Err(ParseFailure::Invalid(element.invalid_endpoint(text))),
        Decoded::OutOfRange => Err(ParseFailure::Invalid(format!(
            "Invalid timestamp string \"{text}\""
        ))),
        Decoded::Undecidable(zone) => Err(ParseFailure::Undecidable(zone)),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Decoded, ParseFailure, RangeElement, RangeValue, from_stored_endpoints, parse,
        stored_endpoints,
    };

    #[test]
    fn a_range_renders_as_sql_and_as_json() {
        use RangeElement::{Date, Datetime, Timestamp};
        for (element, start, end, sql, start_json, end_json) in [
            (
                Date,
                Some(-719_162),
                Some(2_932_896),
                "[0001-01-01, 9999-12-31)",
                r#""0001-01-01""#,
                r#""9999-12-31""#,
            ),
            // A stored range is a value whatever the order of its endpoints.
            (
                Date,
                Some(18_293),
                Some(18_262),
                "[2020-02-01, 2020-01-01)",
                r#""2020-02-01""#,
                r#""2020-01-01""#,
            ),
            (
                Datetime,
                Some(-1000),
                None,
                "[1969-12-31 23:59:59.999999, UNBOUNDED)",
                r#""1969-12-31T23:59:59.999999""#,
                "null",
            ),
            (
                Timestamp,
                None,
                Some(1),
                "[UNBOUNDED, 1970-01-01 00:00:00.000000000001+00)",
                "null",
                r#""1970-01-01T00:00:00.000000000001Z""#,
            ),
        ] {
            let range = RangeValue {
                element,
                start,
                end,
            };
            assert_eq!(range.sql_text(0, 0), sql);
            assert_eq!(
                range.format_t(0, 0),
                format!("RANGE<{}> \"{sql}\"", element.name())
            );
            assert_eq!(
                range.json_object(),
                format!(r#"{{"start":{start_json},"end":{end_json}}}"#)
            );
            assert_eq!(
                range.json_object_sorted(),
                format!(r#"{{"end":{end_json},"start":{start_json}}}"#)
            );
        }
    }

    #[test]
    fn a_timestamp_endpoint_is_decoded_by_the_caller_and_rendered_with_its_offset() {
        let midnight_2020 = 1_577_836_800_i128 * 1_000_000_000_000;
        let mut decode = |text: &str| match text {
            "2020-01-01 00:00:00+00" => Decoded::To(midnight_2020),
            "elsewhere" => Decoded::Undecidable("America/New_York".to_string()),
            _ => Decoded::Invalid,
        };
        let value = parse(
            "[2020-01-01 00:00:00+00, UNBOUNDED)",
            RangeElement::Timestamp,
            &mut decode,
        )
        .unwrap();
        assert_eq!(value.sql_text(0, 0), "[2020-01-01 00:00:00+00, UNBOUNDED)");
        assert_eq!(
            value.sql_text(-5 * 3600, 0),
            "[2019-12-31 19:00:00-05, UNBOUNDED)"
        );

        assert!(matches!(
            parse("[elsewhere, UNBOUNDED)", RangeElement::Timestamp, &mut decode),
            Err(ParseFailure::Undecidable(zone)) if zone == "America/New_York"
        ));
        assert!(matches!(
            parse("[bogus, UNBOUNDED)", RangeElement::Timestamp, &mut decode),
            Err(ParseFailure::Invalid(message)) if message == "Invalid timestamp: 'bogus'"
        ));
    }

    #[test]
    fn an_unbounded_start_sorts_below_and_an_unbounded_end_above_every_value() {
        let of = |start, end| RangeValue {
            element: RangeElement::Date,
            start,
            end,
        };
        let mut ranges = vec![
            of(Some(2), None),
            of(Some(1), Some(3)),
            of(None, Some(0)),
            of(Some(1), Some(2)),
        ];
        ranges.sort();
        assert_eq!(
            ranges,
            vec![
                of(None, Some(0)),
                of(Some(1), Some(2)),
                of(Some(1), Some(3)),
                of(Some(2), None),
            ]
        );
        assert!(of(None, None) < of(Some(i128::MIN + 1), None));
        assert!(of(Some(1), None) > of(Some(1), Some(i128::MAX)));
    }

    #[test]
    fn a_range_is_stored_in_days_or_whole_microseconds() {
        for (element, endpoint, stored) in [
            (RangeElement::Date, 18_262, Some(18_262)),
            (
                RangeElement::Datetime,
                1_577_836_800_000_789_000,
                Some(1_577_836_800_000_789),
            ),
            (RangeElement::Datetime, 999, None),
            (
                RangeElement::Timestamp,
                1_577_836_800_000_789_000_000,
                Some(1_577_836_800_000_789),
            ),
            (RangeElement::Timestamp, 999_999, None),
        ] {
            let range = RangeValue {
                element,
                start: Some(endpoint),
                end: None,
            };
            assert_eq!(
                stored_endpoints(&range),
                stored.map(|start| (Some(start), None))
            );
            if stored.is_some() {
                assert_eq!(from_stored_endpoints(element, stored, None), range);
            }
        }
    }
}

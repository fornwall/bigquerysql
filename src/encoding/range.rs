//! `RANGE` values: their endpoints, text and JSON forms, and parser.

use super::temporal;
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
pub const UNBOUNDED: &str = "UNBOUNDED";

/// BigQuery's message for a range whose start is not before its end.
pub const UNORDERED: &str = "Range start element must be smaller than range end element";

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
        format!(
            "[{}, {})",
            self.endpoint_sql(self.start, start_offset_seconds),
            self.endpoint_sql(self.end, end_offset_seconds)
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
        format!(
            "{{\"start\":{},\"end\":{}}}",
            self.endpoint_json(self.start),
            self.endpoint_json(self.end)
        )
    }

    /// [`json_object`](Self::json_object) with its members in key order, as a
    /// stored `JSON` value keeps them.
    pub fn json_object_sorted(&self) -> String {
        format!(
            "{{\"end\":{},\"start\":{}}}",
            self.endpoint_json(self.end),
            self.endpoint_json(self.start)
        )
    }

    fn endpoint_sql(&self, endpoint: Option<i128>, offset_seconds: i32) -> String {
        let Some(value) = endpoint else {
            return UNBOUNDED.to_string();
        };
        match self.element {
            RangeElement::Date => temporal::render_date(date_of(value)),
            RangeElement::Datetime => {
                let (days, nanos) = temporal::civil_nanos_parts(value);
                temporal::render_datetime(days, nanos, ' ')
            }
            RangeElement::Timestamp => {
                temporal::render_timestamp(value, temporal::normalized_zone_offset(offset_seconds))
            }
        }
    }

    fn endpoint_json(&self, endpoint: Option<i128>) -> String {
        let Some(value) = endpoint else {
            return "null".to_string();
        };
        let mut civil = match self.element {
            RangeElement::Date => temporal::render_date(date_of(value)),
            RangeElement::Datetime => {
                let (days, nanos) = temporal::civil_nanos_parts(value);
                temporal::render_datetime(days, nanos, 'T')
            }
            RangeElement::Timestamp => {
                let mut utc = temporal::render_civil_picos(value, 'T');
                utc.push('Z');
                utc
            }
        };
        civil.insert(0, '"');
        civil.push('"');
        civil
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

fn date_of(value: i128) -> i32 {
    i32::try_from(value).expect("a DATE endpoint is an epoch day inside the DATE domain")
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
    Refused(String),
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
/// [`ParseFailure::Refused`] for malformed or unordered ranges, and
/// [`ParseFailure::Undecidable`] when `decode_timestamp` cannot resolve a
/// zone.
pub fn parse(
    body: &str,
    element: RangeElement,
    decode_timestamp: &mut dyn FnMut(&str) -> Decoded,
) -> Result<RangeValue, ParseFailure> {
    let (start_text, end_text) = split(body)?;
    let start = endpoint(start_text, element, decode_timestamp)?;
    let end = endpoint(end_text, element, decode_timestamp)?;
    let value = RangeValue {
        element,
        start,
        end,
    };
    if !value.is_ordered() {
        return Err(ParseFailure::Refused(UNORDERED.to_string()));
    }
    Ok(value)
}

fn refused(detail: String) -> ParseFailure {
    ParseFailure::Refused(format!("Failed to parse range: {detail}"))
}

const EXACTLY: &str = "range must be formatted exactly as [START, END)";

fn split(body: &str) -> Result<(&str, &str), ParseFailure> {
    let inner = body
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(')'))
        .ok_or_else(|| refused(format!("{EXACTLY} (found {body})")))?;
    let divided = || {
        refused(format!(
            "{EXACTLY} with two parts, START and END, divided with \", \""
        ))
    };
    let mut parts = inner.split(',');
    let start = parts.next().expect("splitting always yields one part");
    let after_comma = parts.next().ok_or_else(divided)?;
    if parts.next().is_some() {
        return Err(divided());
    }
    let end = after_comma.strip_prefix(' ').ok_or_else(divided)?;
    if start != super::trim_ascii_space(start) {
        return Err(refused(format!(
            "{EXACTLY} with START having no leading or trailing spaces, but found: \"{start}\""
        )));
    }
    if end != super::trim_ascii_space(end) {
        return Err(refused(format!(
            "{EXACTLY} with END having no leading or trailing spaces, but found: \
             \"{after_comma}\""
        )));
    }
    Ok((start, end))
}

fn endpoint(
    text: &str,
    element: RangeElement,
    decode_timestamp: &mut dyn FnMut(&str) -> Decoded,
) -> Result<Option<i128>, ParseFailure> {
    if text.eq_ignore_ascii_case(UNBOUNDED) || text.eq_ignore_ascii_case("NULL") {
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
        Decoded::Invalid => Err(ParseFailure::Refused(element.invalid_endpoint(text))),
        Decoded::OutOfRange => Err(ParseFailure::Refused(format!(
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

    const HEAD: &str = "Failed to parse range: range must be formatted exactly as [START, END)";

    fn no_timestamps(_: &str) -> Decoded {
        panic!("a DATE or DATETIME range decodes its own endpoints")
    }

    fn refusal(body: &str, element: RangeElement) -> String {
        match parse(body, element, &mut no_timestamps) {
            Ok(value) => panic!("{body} resolved to {value:?}"),
            Err(ParseFailure::Refused(message)) => message,
            Err(ParseFailure::Undecidable(zone)) => panic!("{body} asked for the zone {zone}"),
        }
    }

    fn accepted(body: &str, element: RangeElement) -> RangeValue {
        match parse(body, element, &mut no_timestamps) {
            Ok(value) => value,
            Err(ParseFailure::Refused(message)) => panic!("{body}: {message}"),
            Err(ParseFailure::Undecidable(zone)) => panic!("{body} asked for the zone {zone}"),
        }
    }

    #[test]
    fn the_body_is_bracketed_and_divided_by_a_comma_and_one_space() {
        for body in [
            "[2020-01-01, 2020-02-01]",
            "(2020-01-01, 2020-02-01)",
            "",
            "[2020-01-01, 2020-02-01) ",
        ] {
            assert_eq!(
                refusal(body, RangeElement::Date),
                format!("{HEAD} (found {body})"),
                "{body}"
            );
        }
        for body in [
            "[2020-01-01,2020-02-01)",
            "[2020-01-01 ,2020-02-01)",
            "[2020-01-01,\t2020-02-01)",
            "[2020-01-01, 2020-02-01, 2020-03-01)",
            "[2020-01-01,2020-02-01, 2020-03-01)",
        ] {
            assert_eq!(
                refusal(body, RangeElement::Date),
                format!("{HEAD} with two parts, START and END, divided with \", \""),
                "{body}"
            );
        }
        #[rustfmt::skip]
        let cases = [
            ("[ 2020-01-01, 2020-02-01)", "START", " 2020-01-01"),
            ("[2020-01-01 , 2020-02-01)", "START", "2020-01-01 "),
            ("[\t2020-01-01, 2020-02-01)", "START", "\t2020-01-01"),
            ("[ 2020-01-01, 2020-02-01 )", "START", " 2020-01-01"),
            ("[UNBOUNDED , 2020-02-01)", "START", "UNBOUNDED "),
            ("[2020-01-01,  2020-02-01)", "END", "  2020-02-01"),
            ("[2020-01-01, 2020-02-01 )", "END", " 2020-02-01 "),
            ("[2020-01-01, 2020-02-01\t)", "END", " 2020-02-01\t"),
        ];
        for (body, which, found) in cases {
            let tail = format!(
                "with {which} having no leading or trailing spaces, but found: \"{found}\""
            );
            assert_eq!(
                refusal(body, RangeElement::Date),
                format!("{HEAD} {tail}"),
                "{body}"
            );
        }
    }

    #[test]
    fn an_endpoint_that_is_not_the_element_type_names_the_element_type() {
        #[rustfmt::skip]
        let cases = [
            ("[bogus, 2020-01-01)", RangeElement::Date, "Invalid date: 'bogus'"),
            ("[, 2020-01-01)", RangeElement::Date, "Invalid date: ''"),
            ("[2020-01-01, )", RangeElement::Date, "Invalid date: ''"),
            ("[10000-01-01, UNBOUNDED)", RangeElement::Date, "Invalid date: '10000-01-01'"),
            ("[2020-01-01 00:00:00, 2020-02-01)", RangeElement::Date, "Invalid date: '2020-01-01 00:00:00'"),
            ("[bogus, 2020-02-01)", RangeElement::Datetime, "Invalid datetime string \"bogus\""),
        ];
        for (body, element, message) in cases {
            assert_eq!(refusal(body, element), message, "{body}");
        }
    }

    #[test]
    fn the_start_must_be_smaller_than_the_end() {
        for body in ["[2020-02-01, 2020-01-01)", "[2020-01-01, 2020-01-01)"] {
            assert_eq!(
                refusal(body, RangeElement::Date),
                "Range start element must be smaller than range end element",
                "{body}"
            );
        }
        for body in [
            "[UNBOUNDED, UNBOUNDED)",
            "[unbounded, 2020-01-01)",
            "[NULL, 2020-01-01)",
            "[2020-01-01, null)",
        ] {
            accepted(body, RangeElement::Date);
        }
    }

    #[test]
    fn an_open_endpoint_is_spelled_unbounded_and_reads_back_as_none() {
        let value = accepted("[UNBOUNDED, 2020-02-01)", RangeElement::Date);
        assert_eq!(value.element, RangeElement::Date);
        assert_eq!(value.start, None);
        assert_eq!(value.end, Some(18_293));
        assert_eq!(value.sql_text(0, 0), "[UNBOUNDED, 2020-02-01)");
        assert_eq!(
            value.json_object(),
            "{\"start\":null,\"end\":\"2020-02-01\"}"
        );
    }

    #[test]
    fn json_endpoints_preserve_date_bounds_and_fractional_precision() {
        for (element, start, end, start_text, end_text) in [
            (
                RangeElement::Date,
                -719_162,
                2_932_896,
                "0001-01-01",
                "9999-12-31",
            ),
            (
                RangeElement::Datetime,
                -1000,
                1000,
                "1969-12-31T23:59:59.999999",
                "1970-01-01T00:00:00.000001",
            ),
            (
                RangeElement::Timestamp,
                -1,
                1,
                "1969-12-31T23:59:59.999999999999Z",
                "1970-01-01T00:00:00.000000000001Z",
            ),
        ] {
            let value = RangeValue {
                element,
                start: Some(start),
                end: Some(end),
            };
            assert_eq!(
                value.json_object(),
                format!("{{\"start\":\"{start_text}\",\"end\":\"{end_text}\"}}"),
            );
            assert_eq!(
                value.json_object_sorted(),
                format!("{{\"end\":\"{end_text}\",\"start\":\"{start_text}\"}}"),
            );
        }
    }

    #[test]
    fn the_four_text_forms_round_trip_the_measured_spellings() {
        let sorted = "the JSON document names its two members in sorted order, not in the order \
                      the range declares them";
        let date = accepted("[2020-01-01, 2020-02-01)", RangeElement::Date);
        assert_eq!(date.sql_text(0, 0), "[2020-01-01, 2020-02-01)");
        assert_eq!(
            date.format_t(0, 0),
            "RANGE<DATE> \"[2020-01-01, 2020-02-01)\""
        );
        assert_eq!(
            date.json_object(),
            "{\"start\":\"2020-01-01\",\"end\":\"2020-02-01\"}"
        );
        assert_eq!(
            date.json_object_sorted(),
            "{\"end\":\"2020-02-01\",\"start\":\"2020-01-01\"}",
            "{sorted}"
        );

        let datetime = accepted(
            "[2020-01-01 12:34:56.789, UNBOUNDED)",
            RangeElement::Datetime,
        );
        assert_eq!(
            datetime.sql_text(0, 0),
            "[2020-01-01 12:34:56.789, UNBOUNDED)"
        );
        assert_eq!(
            datetime.json_object(),
            "{\"start\":\"2020-01-01T12:34:56.789\",\"end\":null}"
        );
        assert_eq!(
            datetime.json_object_sorted(),
            "{\"end\":null,\"start\":\"2020-01-01T12:34:56.789\"}",
            "{sorted}"
        );
        assert_ne!(datetime.json_object_sorted(), datetime.json_object());

        let unbounded = RangeValue {
            element: RangeElement::Date,
            start: None,
            end: None,
        };
        assert_eq!(unbounded.sql_text(0, 0), "[UNBOUNDED, UNBOUNDED)");
        assert_eq!(unbounded.json_object(), "{\"start\":null,\"end\":null}");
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
        .unwrap_or_else(|_| panic!("the decoder answered"));
        assert_eq!(value.sql_text(0, 0), "[2020-01-01 00:00:00+00, UNBOUNDED)");
        assert_eq!(
            value.format_t(0, 0),
            "RANGE<TIMESTAMP> \"[2020-01-01 00:00:00+00, UNBOUNDED)\""
        );
        assert_eq!(
            value.json_object(),
            "{\"start\":\"2020-01-01T00:00:00Z\",\"end\":null}"
        );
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
            Err(ParseFailure::Refused(message)) if message == "Invalid timestamp: 'bogus'"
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
    fn a_range_whose_start_is_not_smaller_than_its_end_is_still_a_value() {
        let date = |start, end| RangeValue {
            element: RangeElement::Date,
            start,
            end,
        };
        let inverted = date(Some(18_293), Some(18_262));
        assert!(!inverted.is_ordered());
        assert_eq!(inverted.sql_text(0, 0), "[2020-02-01, 2020-01-01)");
        assert_eq!(
            inverted.json_object(),
            "{\"start\":\"2020-02-01\",\"end\":\"2020-01-01\"}"
        );
        assert!(
            inverted > date(Some(18_262), Some(18_322)),
            "an inverted range orders lexicographically like any other"
        );

        assert!(!date(Some(1), Some(1)).is_ordered());
        assert!(date(Some(1), Some(2)).is_ordered());
        assert!(date(Some(1), None).is_ordered());
        assert!(date(None, Some(1)).is_ordered());
        assert!(date(None, None).is_ordered());
    }

    #[test]
    fn the_stored_unit_narrows_each_element_type_exactly() {
        let seconds = 1_577_836_800_i128;
        for (element, front, stored) in [
            (RangeElement::Date, 18_262_i128, 18_262_i64),
            (
                RangeElement::Datetime,
                seconds * 1_000_000_000 + 789_000,
                1_577_836_800_000_789,
            ),
            (
                RangeElement::Timestamp,
                seconds * 1_000_000_000_000 + 789_000_000,
                1_577_836_800_000_789,
            ),
        ] {
            let value = RangeValue {
                element,
                start: Some(front),
                end: None,
            };
            assert_eq!(stored_endpoints(&value), Some((Some(stored), None)));
            assert_eq!(from_stored_endpoints(element, Some(stored), None), value);
        }
    }

    #[test]
    fn an_endpoint_finer_than_the_stored_unit_has_no_stored_endpoint() {
        for (element, front) in [
            (RangeElement::Datetime, 1_i128),
            (RangeElement::Datetime, 999),
            (RangeElement::Timestamp, 1),
            (RangeElement::Timestamp, 999_999),
        ] {
            let value = RangeValue {
                element,
                start: Some(front),
                end: None,
            };
            assert_eq!(stored_endpoints(&value), None, "{element:?} {front}");
        }
        let whole = RangeValue {
            element: RangeElement::Timestamp,
            start: Some(1_000_000),
            end: None,
        };
        assert_eq!(stored_endpoints(&whole), Some((Some(1), None)));
    }
}

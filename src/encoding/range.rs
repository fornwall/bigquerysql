//! `RANGE` values: their endpoints, text and parser.

use super::literal::start_escaped;
use super::{temporal, trim_ascii_space};
use crate::ascii::AsciiCase as _;
use crate::labelled_enum::labelled_enum;
use std::cmp::Ordering;
use std::fmt;

labelled_enum! {
    /// The element type of a `RANGE`.
    #[derive(PartialOrd, Ord)]
    pub enum RangeElement {
        /// `RANGE<DATE>`.
        Date => "DATE",
        /// `RANGE<DATETIME>`.
        Datetime => "DATETIME",
        /// `RANGE<TIMESTAMP>`.
        Timestamp => "TIMESTAMP",
    }
    pub fn name(self) -> &'static str;
}

/// A `RANGE` value, the half-open interval `[start, end)`.
///
/// Endpoints count days since 1970-01-01 for `DATE`, microseconds since
/// 1970-01-01T00:00:00 for `DATETIME`, and microseconds since the Unix epoch
/// for `TIMESTAMP`. `None` is an unbounded endpoint.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct RangeValue {
    /// The element type, which sets the endpoints' unit.
    pub element: RangeElement,
    /// The inclusive start, or `None` when unbounded.
    pub start: Option<i64>,
    /// The exclusive end, or `None` when unbounded.
    pub end: Option<i64>,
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
        let text = |endpoint: Option<i64>, offset_seconds| match (self.element, endpoint) {
            (_, None) => UNBOUNDED.to_string(),
            (RangeElement::Date, Some(days)) => temporal::render_date(
                i32::try_from(days).expect("a DATE endpoint is inside the DATE domain"),
            ),
            (RangeElement::Datetime, Some(micros)) => temporal::render_datetime(micros, ' '),
            (RangeElement::Timestamp, Some(micros)) => {
                temporal::render_timestamp(micros, offset_seconds)
            }
        };
        format!(
            "[{}, {})",
            text(self.start, start_offset_seconds),
            text(self.end, end_offset_seconds)
        )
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
        write!(
            f,
            "RANGE<{}> \"{}\"",
            self.element.name(),
            self.sql_text(0, 0)
        )
    }
}

/// Parses `body` as `CAST(body AS RANGE<element>)` does.
///
/// `body` is `[START, END)` with exactly one space after the comma; each
/// endpoint is `UNBOUNDED`, `NULL` or a value of the element type.
/// `decode_timestamp` decodes `TIMESTAMP` endpoints to microseconds since the
/// Unix epoch, so the caller decides how to resolve time zone names.
///
/// # Errors
///
/// BigQuery's message for a malformed or unordered range, or the error of
/// `decode_timestamp`.
pub fn parse<E: From<String>>(
    body: &str,
    element: RangeElement,
    mut decode_timestamp: impl FnMut(&str) -> Result<i64, E>,
) -> Result<RangeValue, E> {
    let quoted = |text: &str| start_escaped(text, 50);
    let mut endpoint = |text: &str| -> Result<Option<i64>, E> {
        if text.eq_ignore_case(UNBOUNDED) || text.eq_ignore_case("NULL") {
            return Ok(None);
        }
        let value = match element {
            RangeElement::Date => {
                let date = temporal::parse_date(text)
                    .ok_or_else(|| format!("Invalid date: '{}'", quoted(text)))?;
                temporal::epoch_day(date)
                    .ok_or_else(|| format!("Date value out of range: '{text}'"))?
                    .into()
            }
            RangeElement::Datetime => temporal::datetime_micros(text)
                .ok_or_else(|| format!("Invalid datetime string \"{}\"", quoted(text)))?,
            RangeElement::Timestamp => decode_timestamp(text)?,
        };
        Ok(Some(value))
    };
    let (start, end) = split(body)?;
    let value = RangeValue {
        element,
        start: endpoint(start)?,
        end: endpoint(end)?,
    };
    if value.is_ordered() {
        Ok(value)
    } else {
        Err(UNORDERED.to_string().into())
    }
}

fn split(body: &str) -> Result<(&str, &str), String> {
    let error = |detail: String| {
        format!("Failed to parse range: range must be formatted exactly as [START, END) {detail}")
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

#[cfg(test)]
mod tests {
    use super::{RangeElement, RangeValue, parse};

    #[test]
    fn a_range_renders_whatever_the_order_of_its_endpoints() {
        use RangeElement::{Date, Datetime, Timestamp};
        for (element, start, end, offset, sql) in [
            (
                Date,
                Some(-719_162),
                Some(2_932_896),
                0,
                "[0001-01-01, 9999-12-31)",
            ),
            (
                Date,
                Some(18_293),
                Some(18_262),
                0,
                "[2020-02-01, 2020-01-01)",
            ),
            (
                Datetime,
                Some(-1),
                None,
                0,
                "[1969-12-31 23:59:59.999999, UNBOUNDED)",
            ),
            (
                Timestamp,
                None,
                Some(1),
                0,
                "[UNBOUNDED, 1970-01-01 00:00:00.000001+00)",
            ),
            (
                Timestamp,
                None,
                Some(1),
                -18_000,
                "[UNBOUNDED, 1969-12-31 19:00:00.000001-05)",
            ),
        ] {
            let range = RangeValue {
                element,
                start,
                end,
            };
            assert_eq!(range.sql_text(0, offset), sql);
        }
    }

    #[test]
    fn a_timestamp_endpoint_is_decoded_by_the_caller() {
        let parse = |text| {
            parse(text, RangeElement::Timestamp, |endpoint| match endpoint {
                "2020" => Ok(7),
                _ => Err(format!("no {endpoint}")),
            })
        };
        assert_eq!(parse("[2020, UNBOUNDED)").unwrap().start, Some(7));
        assert_eq!(parse("[null, 2020)").unwrap().end, Some(7));
        assert_eq!(parse("[2020, 2020)").unwrap_err(), super::UNORDERED);
        assert_eq!(parse("[2020, 2021)").unwrap_err(), "no 2021");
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
        assert!(of(None, None) < of(Some(i64::MIN + 1), None));
        assert!(of(Some(1), None) > of(Some(1), Some(i64::MAX)));
    }
}

use crate::corpus::format::split_position;
use crate::harness::status::{Row, one_line, truncated};

/// What would have to change for a failing case to pass. It groups the
/// report's failures and decides between a `failing` and an `ignored` row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Reach {
    /// bigquerysql: its output differs from the expectation.
    Library,
    /// This harness: it lacks a catalog object, a driver setting or recorded
    /// evidence the comparison needs.
    Harness,
    /// Nothing: the recording does not apply to BigQuery, so the row is
    /// `ignored`.
    Never,
}

#[derive(Debug)]
pub struct Evaluation<R> {
    pub reason: Option<R>,
    pub expected: String,
    pub actual: String,
}

impl<R> Evaluation<R> {
    pub fn passed(&self) -> bool {
        self.reason.is_none()
    }
}

/// How our error line differs from the one the corpus recorded, once the two are
/// known to differ. Both tiers split a recorded error into a message and an
/// optional position and attribute the disagreement to one or both; each maps
/// this into its own `Reason` with an exhaustive match, which is where the
/// decision belongs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorMismatch {
    Position,
    Message,
    Whole,
}

pub fn classify_error(got: &str, message: &str, position: Option<&str>) -> ErrorMismatch {
    let (got_message, got_position) = split_position(got);
    match (got_message == message, got_position == position) {
        (true, true) => unreachable!("equal parts imply equal lines"),
        (true, false) => ErrorMismatch::Position,
        (false, true) => ErrorMismatch::Message,
        (false, false) => ErrorMismatch::Whole,
    }
}

/// The cap a parser or analyzer failure reason is written at. smallquery's engine
/// tier keeps its own, wider, cap: its reasons carry a signature list rather than
/// one error line.
pub const MAX_FAILURE_REASON: usize = 200;

/// The row a case that ran and disagreed is pinned as, in both tiers.
pub fn failing_row(label: &str, expected: &str, actual: &str) -> Row {
    Row::failing(truncated(
        &one_line(format!("{label}: got {actual} (want {expected})")),
        MAX_FAILURE_REASON,
    ))
}

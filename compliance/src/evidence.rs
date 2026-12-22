//! What the BigQuery evidence files under `data/` share: how a dry-run reply,
//! as `scripts/bq_oracle.py` records it, supports a verdict, and how a run
//! reports rows that are wrong or no longer needed.

use bigquerysql::encoding::temporal::parse_date;

use crate::corpus::format::{split_bigquery_position, unescape_one_line};
use crate::harness::ledger;
use crate::harness::report::some_of;

/// The problems with one row of an evidence file.
#[derive(Debug, Default)]
pub struct RowProblems {
    pub key: String,
    /// Why the row's answer is wrong, so that its source has to be asked again.
    pub wrong: Vec<String>,
    /// Why the row is no longer needed, so that it can be removed.
    pub unused: Vec<String>,
}

impl RowProblems {
    pub fn new(key: &str) -> RowProblems {
        RowProblems {
            key: key.to_string(),
            ..RowProblems::default()
        }
    }

    pub fn any(&self) -> bool {
        !self.wrong.is_empty() || !self.unused.is_empty()
    }
}

/// Lists rows with their problems, each row once.
pub fn listing(rows: &[RowProblems]) -> String {
    let mut out = String::new();
    some_of(&mut out, rows, |out, row| {
        out.push_str(&format!("  {}\n", row.key));
        for what in row.wrong.iter().chain(&row.unused) {
            out.push_str(&format!("    {what}\n"));
        }
    });
    out
}

/// Why the verdict of a dry-run evidence row is wrong: its evidence does not
/// support it, or it is an account or service reply rather than an answer
/// about the SQL. `sql` is the case's input, when the corpus still has it.
pub fn dry_run_problems(row: &ledger::Row, sql: Option<&str>) -> Vec<String> {
    let mut wrong = Vec::new();
    match verdict_supported_by(&row.evidence, sql) {
        Err(why) => wrong.push(format!("unreadable evidence: {why}")),
        Ok(supported) if supported != row.verdict => wrong.push(format!(
            "the verdict {:?} does not follow from its evidence, which supports {supported:?}",
            row.verdict,
        )),
        Ok(_) => {}
    }
    if row.verdict.starts_with("ERROR: ")
        && let Some(marker) = NON_LANGUAGE_REPLIES
            .iter()
            .find(|marker| row.verdict.contains(**marker))
    {
        wrong.push(format!(
            "the verdict is an account or service reply ({marker:?}), not an answer about \
             the SQL"
        ));
    }
    wrong
}

const NOT_PROBED: &str =
    "; not probed: a syntax error at end of input, which `@@@@` cannot leave alone";

/// What BigQuery appends after the position of `Unexpected "["`. The parser does not write it,
/// and bigquerysql renders it outside [`upstream_error`](crate::reference::dump::upstream_error).
const BRACKET_HINT: &str = ". If this is a table identifier, escape the name with `, e.g. \
     `table.name` rather than [table.name].";

/// The message of an error reply and its position.
fn message_and_position(reply: &str) -> (&str, Option<&str>) {
    split_bigquery_position(reply.strip_suffix(BRACKET_HINT).unwrap_or(reply))
}

fn upstream_error(reply: &str) -> String {
    match message_and_position(reply) {
        (message, Some(position)) => format!("ERROR: {message} [at {position}]"),
        (message, None) => format!("ERROR: {message}"),
    }
}

/// The position after the last character of `sql` that is no whitespace.
fn end_position(sql: &str) -> String {
    let sql = sql.trim_end();
    let end = bigquerysql::Position::in_source(sql, sql.len());
    format!("{}:{}", end.line, end.column)
}

/// The reply in `evidence`, without the project and the date of the request.
fn without_request_context(evidence: &str) -> Option<&str> {
    let Some(context) = evidence.strip_prefix("[project=") else {
        return Some(evidence);
    };
    let (context, reply) = context.split_once("] ")?;
    let (project, date) = context.split_once("; dry_run=true; observed=")?;
    let is_project = |b: u8| b.is_ascii_alphanumeric() || b == b'-';
    let is_date = date == "undated" || date.len() == 10 && parse_date(date).is_some();
    (!project.is_empty() && project.bytes().all(is_project) && is_date).then_some(reply)
}

/// The verdict that a dry-run reply supports: `ACCEPTS`, `UNCONFIRMED` or the syntax error. `sql`
/// is the input that was asked about, if known.
///
/// The evidence has the reply for `sql` and the one for `sql` with `@@@@` after it, which is no
/// valid token: an error about that shows that the parser accepts `sql`.
fn verdict_supported_by(evidence: &str, sql: Option<&str>) -> Result<String, String> {
    let evidence = unescape_one_line(evidence);
    let evidence = without_request_context(&evidence).ok_or("invalid request context")?;
    let (reply, probed) = match evidence.strip_suffix(NOT_PROBED) {
        Some(reply) => (reply, None),
        None => evidence
            .split_once("; with `@@@@` appended: ")
            .map(|(reply, probed)| (reply, Some(probed)))
            .ok_or("not in the format of `verify_with_bigquery.py`")?,
    };
    let is_syntax_error = |reply: &str| reply.starts_with("Syntax error:");
    let is_at_end = ["end of script", "end of statement", "end of input"]
        .iter()
        .flat_map(|end| [format!("Unexpected {end}"), format!("but got {end}")])
        .any(|error| is_syntax_error(reply) && reply.contains(&error));
    let position = message_and_position(reply).1;
    let is_reliable = if is_at_end {
        sql.map(end_position).as_deref() == position && position.is_some()
    } else {
        let probed = probed.ok_or("not probed, but the error is not at the end of the input")?;
        if is_syntax_error(probed) && probed.contains("@@") {
            return Ok("ACCEPTS".to_owned());
        }
        probed == reply && position.is_some()
    };
    Ok(if is_reliable {
        upstream_error(reply)
    } else {
        "UNCONFIRMED".to_owned()
    })
}

/// Replies about the account, billing, quota or availability, which say nothing about the SQL.
const NON_LANGUAGE_REPLIES: &[&str] = &[
    "Billing has not been enabled for this project",
    "DML queries are not allowed in the free tier",
    "An internal error occurred and the request could not be completed",
    "Quota exceeded",
    "exceeded quota",
    "Access Denied",
    "The user does not have permission",
    "has not been used in project",
    "Service temporarily unavailable",
];

#[test]
fn evidence_supports_one_verdict() {
    let billing = "Billing has not been enabled for this project. Enable billing at \
        https://console.cloud.google.com/billing. DML queries are not allowed in the free tier. \
        Set up a billing account to remove this restriction.; with `@@@@` appended: \
        Syntax error: Expected end of input but got \"@@\" at [1:28]";
    let transient = "An internal error occurred and the request could not be completed. \
        This is usually caused by a transient issue. Error: 80038528; with `@@@@` appended: \
        Syntax error: Unexpected \"@@\" at [3:26]";
    let using = "Syntax error: Expected end of input but got keyword USING at [1:20]; with `@@@@` \
        appended: Syntax error: Expected end of input but got keyword USING at [1:20]";
    let using_error = "ERROR: Syntax error: Expected end of input but got keyword USING [at 1:20]";
    let from = |context: &str| format!("[project={context}] {using}");
    let delete = "DELETE SimpleTypes USING KeyValue WHERE true";

    let qualify = "select f1, f2 from T QUALIFY";
    let longer = "select f1, f2 from T QUALIFY and more";
    let end_error = "ERROR: Syntax error: Unexpected end of script [at 1:29]";
    let not_probed = "Syntax error: Unexpected end of script at [1:29]; not probed: a syntax \
        error at end of input, which `@@@@` cannot leave alone";
    let probed = "Syntax error: Unexpected end of script at [1:29]; with `@@@@` appended: \
        Syntax error: Unexpected \"@@\" at [1:32]";

    for (evidence, sql, verdict) in [
        (billing, "delete db-1-2.T where true", "ACCEPTS"),
        (transient, "select 1", "ACCEPTS"),
        (
            "accepted outright; with `@@@@` appended: Syntax error: Unexpected \"@@\" at [1:10]",
            "select 1",
            "ACCEPTS",
        ),
        (
            "Syntax error: Unexpected \")\" at [1:8]; with `@@@@` appended: \
             Syntax error: Unexpected \"@@\" at [1:20]",
            "select ) from t",
            "ACCEPTS",
        ),
        (
            "Syntax error: Unexpected \")\" at [1:8]; with `@@@@` appended: \
             Syntax error: Unexpected \"foo\" at [1:20]",
            "select ) from t",
            "UNCONFIRMED",
        ),
        (
            "Syntax error: Expected end of input but got \"(\" at [1:30]; with `@@@@` appended: \
             Syntax error: Expected end of input but got \"(\" at [1:30]",
            "select 1 from t align (x) with y",
            "ERROR: Syntax error: Expected end of input but got \"(\" [at 1:30]",
        ),
        (
            "FOR UPDATE is not supported; with `@@@@` appended: FOR UPDATE is not supported",
            "select 1 for update",
            "UNCONFIRMED",
        ),
        (not_probed, qualify, end_error),
        (probed, qualify, end_error),
        (not_probed, longer, "UNCONFIRMED"),
        (probed, longer, "UNCONFIRMED"),
        (
            &from("smallquery-billing; dry_run=true; observed=2026-09-15"),
            delete,
            using_error,
        ),
        // A reply that the cache has without a date.
        (
            &from("smallquery-billing; dry_run=true; observed=undated"),
            delete,
            using_error,
        ),
    ] {
        let supported = verdict_supported_by(evidence, Some(sql));
        assert_eq!(supported.as_deref(), Ok(verdict), "{evidence}");
    }
    for evidence in [not_probed, probed] {
        let supported = verdict_supported_by(evidence, None);
        assert_eq!(supported.as_deref(), Ok("UNCONFIRMED"), "{evidence}");
    }
    for evidence in [
        "looks fine to me",
        &from("smallquery-billing; dry_run=false; observed=2026-09-15"),
        &from("smallquery-billing; dry_run=true; observed=yesterday"),
    ] {
        assert!(verdict_supported_by(evidence, Some(delete)).is_err());
    }
}

#[test]
fn the_end_position_is_after_the_last_character_that_is_no_whitespace() {
    for (sql, end) in [
        ("select 1 from t\n", "1:16"),
        ("select 1\nfrom t  \n\n", "2:7"),
        ("select f1, f2 from T QUALIFY", "1:29"),
        ("\tx", "1:10"),
    ] {
        assert_eq!(end_position(sql), end);
    }
    for (reply, error) in [
        (
            "Syntax error: x at [3:7]",
            "ERROR: Syntax error: x [at 3:7]",
        ),
        (
            "FOR UPDATE is not supported",
            "ERROR: FOR UPDATE is not supported",
        ),
        (
            &format!("Syntax error: Unexpected \"[\" at [3:19]{BRACKET_HINT}"),
            "ERROR: Syntax error: Unexpected \"[\" [at 3:19]",
        ),
    ] {
        assert_eq!(upstream_error(reply), error);
    }
}

//! What the BigQuery evidence files under `data/` share: how a dry-run reply,
//! as `scripts/bq_oracle.py` records it, supports a verdict, and how a run
//! reports rows that are wrong or no longer needed.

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

const PROBE: &str = "@@@@";
const PROBE_JOIN: &str = "; with `@@@@` appended: ";
const NOT_PROBED: &str =
    "; not probed: a syntax error at end of input, which `@@@@` cannot leave alone";
const ACCEPTED_OUTRIGHT: &str = "accepted outright";
const NO_REPLY: &str = "None";

/// What BigQuery appends after `Unexpected "["`'s position. The parser does not write it,
/// and bigquerysql renders it outside `Error::upstream_string()`.
const BRACKET_HINT: &str = ". If this is a table identifier, escape the name with `, e.g. \
     `table.name` rather than [table.name].";

fn without_bracket_hint(reply: &str) -> &str {
    reply.strip_suffix(BRACKET_HINT).unwrap_or(reply)
}

fn upstream_shape(reply: &str) -> String {
    let reply = without_bracket_hint(reply);
    match split_bigquery_position(reply) {
        (head, Some(position)) => format!("ERROR: {head} [at {position}]"),
        (_, None) => format!("ERROR: {reply}"),
    }
}

const END_OF_INPUT: [&str; 3] = ["end of script", "end of statement", "end of input"];

fn rejected_at_end_of_input(sql: Option<&str>, reply: &str) -> Truncated {
    if !reply.starts_with("Syntax error:") {
        return Truncated::No;
    }
    if !END_OF_INPUT.iter().any(|eoi| {
        reply.contains(&format!("Unexpected {eoi}")) || reply.contains(&format!("but got {eoi}"))
    }) {
        return Truncated::No;
    }
    match (sql, reported_position(reply)) {
        (Some(sql), Some(reported)) if reported == end_position(sql) => Truncated::Yes,
        _ => Truncated::Unconfirmed,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Truncated {
    Yes,
    No,
    Unconfirmed,
}

fn end_position(sql: &str) -> (u32, u32) {
    let text = sql.trim_end();
    let position = bigquerysql::Position::in_source(text, text.len());
    (position.line, position.column)
}

fn reported_position(reply: &str) -> Option<(u32, u32)> {
    let (line, column) = split_bigquery_position(without_bracket_hint(reply))
        .1?
        .split_once(':')?;
    Some((line.parse().ok()?, column.parse().ok()?))
}

fn without_request_context(evidence: &str) -> Result<&str, String> {
    let Some(context) = evidence.strip_prefix("[project=") else {
        return Ok(evidence);
    };
    let invalid = || "invalid syntax-evidence request context".to_string();
    let (context, reply) = context.split_once("] ").ok_or_else(invalid)?;
    let (project, date) = context
        .split_once("; dry_run=true; observed=")
        .ok_or_else(invalid)?;
    if project.is_empty()
        || !project
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        || (date != "undated"
            && (date.len() != 10
                || !date.bytes().enumerate().all(|(at, b)| {
                    if matches!(at, 4 | 7) {
                        b == b'-'
                    } else {
                        b.is_ascii_digit()
                    }
                })))
    {
        return Err(invalid());
    }
    Ok(reply)
}

/// The verdict a dry-run reply supports, in the evidence file's spelling: `ACCEPTS`,
/// `UNCONFIRMED` or the syntax error. `sql` is the input that was asked about, if known.
fn verdict_supported_by(evidence: &str, sql: Option<&str>) -> Result<String, String> {
    let evidence = unescape_one_line(evidence);
    let evidence = without_request_context(&evidence)?;
    if let Some(raw) = evidence.strip_suffix(NOT_PROBED) {
        return match rejected_at_end_of_input(sql, raw) {
            Truncated::Yes => Ok(upstream_shape(raw)),
            Truncated::Unconfirmed => Ok("UNCONFIRMED".to_string()),
            Truncated::No => Err(
                "the evidence says the probe was declined for a syntax error at end of input, \
                 but the reply it records is not one"
                    .to_string(),
            ),
        };
    }
    let Some(split) = evidence.find(PROBE_JOIN) else {
        return Err(
            "the evidence is in neither shape `verify_with_bigquery.py` writes — it records \
             neither a `@@@@` probe nor a declined one, so no verdict follows from it"
                .to_string(),
        );
    };
    let raw = &evidence[..split];
    let probed = &evidence[split + PROBE_JOIN.len()..];
    match rejected_at_end_of_input(sql, raw) {
        Truncated::Yes => return Ok(upstream_shape(raw)),
        Truncated::Unconfirmed => return Ok("UNCONFIRMED".to_string()),
        Truncated::No => {}
    }
    if probed != NO_REPLY && probed.starts_with("Syntax error:") && probed.contains(&PROBE[..2]) {
        return Ok("ACCEPTS".to_string());
    }
    if raw != ACCEPTED_OUTRIGHT && probed == raw && reported_position(raw).is_some() {
        return Ok(upstream_shape(raw));
    }
    Ok("UNCONFIRMED".to_string())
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
fn a_verdict_is_re_derivable_from_its_evidence() {
    let billing = "Billing has not been enabled for this project. Enable billing at \
        https://console.cloud.google.com/billing. DML queries are not allowed in the free tier. \
        Set up a billing account to remove this restriction.; with `@@@@` appended: \
        Syntax error: Expected end of input but got \"@@\" at [1:28]";
    assert_eq!(
        verdict_supported_by(billing, Some("delete db-1-2.T where true")).unwrap(),
        "ACCEPTS",
    );

    let transient = "An internal error occurred and the request could not be completed. \
        This is usually caused by a transient issue. Error: 80038528; with `@@@@` appended: \
        Syntax error: Unexpected \"@@\" at [3:26]";
    assert_eq!(
        verdict_supported_by(transient, Some("select 1")).unwrap(),
        "ACCEPTS",
    );

    let unmoved = "Syntax error: Expected end of input but got \"(\" at [1:30]; \
        with `@@@@` appended: Syntax error: Expected end of input but got \"(\" at [1:30]";
    assert_eq!(
        verdict_supported_by(unmoved, Some("select 1 from t align (x) with y")).unwrap(),
        "ERROR: Syntax error: Expected end of input but got \"(\" [at 1:30]",
    );

    let positionless = "FOR UPDATE is not supported; with `@@@@` appended: \
        FOR UPDATE is not supported";
    assert_eq!(
        verdict_supported_by(positionless, Some("select 1 for update")).unwrap(),
        "UNCONFIRMED",
    );

    let clean =
        "accepted outright; with `@@@@` appended: Syntax error: Unexpected \"@@\" at [1:10]";
    assert_eq!(
        verdict_supported_by(clean, Some("select 1")).unwrap(),
        "ACCEPTS",
    );

    assert!(verdict_supported_by("looks fine to me", None).is_err());
}

#[test]
fn a_truncated_rejection_can_never_re_derive_to_accepts() {
    let sql = "select f1, f2 from T QUALIFY";
    let raw = "Syntax error: Unexpected end of script at [1:29]";

    let declined = format!(
        "{raw}; not probed: a syntax error at end of input, which `@@@@` cannot leave alone"
    );
    assert_eq!(
        verdict_supported_by(&declined, Some(sql)).unwrap(),
        "ERROR: Syntax error: Unexpected end of script [at 1:29]",
    );

    let probed = format!("{raw}; with `@@@@` appended: Syntax error: Unexpected \"@@\" at [1:32]");
    assert_eq!(
        verdict_supported_by(&probed, Some(sql)).unwrap(),
        "ERROR: Syntax error: Unexpected end of script [at 1:29]",
    );

    for sql in [Some("select f1, f2 from T QUALIFY and more"), None] {
        for evidence in [&declined, &probed] {
            let supported = verdict_supported_by(evidence, sql).unwrap();
            assert_eq!(supported, "UNCONFIRMED", "{evidence}");
        }
    }

    let inside = "Syntax error: Unexpected \")\" at [1:8]; with `@@@@` appended: \
        Syntax error: Unexpected \"@@\" at [1:20]";
    assert_eq!(
        verdict_supported_by(inside, Some("select ) from t")).unwrap(),
        "ACCEPTS",
    );
    let moved = "Syntax error: Unexpected \")\" at [1:8]; with `@@@@` appended: \
        Syntax error: Unexpected \"foo\" at [1:20]";
    assert_eq!(
        verdict_supported_by(moved, Some("select ) from t")).unwrap(),
        "UNCONFIRMED",
    );
}

#[test]
fn the_end_position_is_one_past_the_last_non_whitespace_character() {
    assert_eq!(end_position("select 1 from t\n"), (1, 16));
    assert_eq!(end_position("select 1\nfrom t  \n\n"), (2, 7));
    assert_eq!(end_position("select f1, f2 from T QUALIFY"), (1, 29));
    assert_eq!(end_position("\tx"), (1, 10));
    assert_eq!(reported_position("Syntax error: x at [3:7]"), Some((3, 7)));
    assert_eq!(reported_position("FOR UPDATE is not supported"), None);
    let bracketed = format!("Syntax error: Unexpected \"[\" at [3:19]{BRACKET_HINT}");
    assert_eq!(reported_position(&bracketed), Some((3, 19)));
    assert_eq!(
        upstream_shape(&bracketed),
        "ERROR: Syntax error: Unexpected \"[\" [at 3:19]"
    );
}

#[test]
fn request_provenance_preserves_the_probe_verdict_and_rejects_a_non_dry_request() {
    let measured = "Syntax error: Expected end of input but got keyword USING at [1:20]";
    let evidence = format!(
        "[project=smallquery-billing; dry_run=true; observed=2026-09-15] \
         {measured}; with `@@@@` appended: {measured}"
    );
    let sql = Some("DELETE SimpleTypes USING KeyValue WHERE true");
    assert_eq!(
        verdict_supported_by(&evidence, sql).unwrap(),
        "ERROR: Syntax error: Expected end of input but got keyword USING [at 1:20]",
    );
    // Cached replies predating fetch timestamps retain evidence without inventing a date.
    assert_eq!(
        verdict_supported_by(&evidence.replace("2026-09-15", "undated"), sql).unwrap(),
        "ERROR: Syntax error: Expected end of input but got keyword USING [at 1:20]",
    );
    assert!(verdict_supported_by(&evidence.replace("dry_run=true", "dry_run=false"), sql).is_err());
    assert!(verdict_supported_by(&evidence.replace("2026-09-15", "yesterday"), sql).is_err());
}

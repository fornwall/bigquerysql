use bigquerysql::dialect::ErrorExt as _;
use std::collections::{BTreeMap, BTreeSet};

use crate::corpus::format::{split_bigquery_position, unescape_one_line};
use crate::harness::ledger::{self, Verified};
use crate::parser::corpus::{self, Case};
use crate::reference::googlesql_frontend::ParseRoot;

use crate::parser::outcome::{Reason, parse_case, parse_case_as_the_reference_joins_it};

pub const OVERRIDES_PATH: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/data/parser/bigquery_overrides.txt"
);

pub const VERIFIED_PATH: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/data/parser/bigquery_verified.txt"
);

pub const TREE_LEDGER_PATH: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/data/parser/upstream_trees.txt"
);

const TODO_UNVERIFIED: &str = "TODO(unverified):";

const DIVERGES: &str = "DIVERGES(bigquery:";

pub const TREE_UNASKED: &str = "TODO(tree unasked):";

pub const UNASKABLE: &str = "ACCEPTS(googlesql-frontend cannot be asked):";

const TREE_DIVERGES: &str = "DIVERGES(googlesql-frontend:";

const SIBLING_DIVERGES: &str = "DIVERGES(upstream:";

#[derive(Debug)]
pub struct Override {
    pub output: String,
    pub why: String,
}

impl Override {
    fn is_todo(&self) -> bool {
        self.output.starts_with("TODO(")
    }

    pub fn is_committed_row(&self) -> bool {
        self.is_self_judged() && !self.tree_unasked()
    }

    fn is_self_judged(&self) -> bool {
        ["TODO(", "DIVERGES(", "ACCEPTS("]
            .iter()
            .any(|marker| self.output.starts_with(marker))
    }

    pub fn diverges(&self) -> bool {
        self.output.starts_with(DIVERGES)
    }

    pub fn tree_unasked(&self) -> bool {
        self.output.starts_with(TREE_UNASKED)
    }

    pub fn unaskable(&self) -> bool {
        self.output.starts_with(UNASKABLE)
    }

    pub fn reason(&self) -> Option<Reason> {
        if self.diverges() {
            return Some(Reason::BigQueryDiverges);
        }
        if self.output.starts_with(SIBLING_DIVERGES) || self.output.starts_with(TREE_DIVERGES) {
            return Some(Reason::WrongTree);
        }
        if self.output.starts_with(TODO_UNVERIFIED) {
            return Some(Reason::UnverifiedExpectation);
        }
        if self.tree_unasked() {
            return Some(Reason::GooglesqlFrontendUnasked);
        }
        None
    }
}

#[derive(Debug)]
pub struct SiblingRecordings<'a> {
    by_family: BTreeMap<String, Vec<Recording<'a>>>,
}

#[derive(Debug)]
struct Recording<'a> {
    identity: (&'a str, usize),
    tree: &'a str,
    rendering: (corpus::Mode, bool, bool),
}

fn family_key(case: &Case) -> String {
    crate::corpus::format::case_key(&case.file, &case.sql, None, 1)
}

fn rendering(case: &Case) -> (corpus::Mode, bool, bool) {
    (
        case.mode,
        case.show_location_text,
        case.config.parse_multiple,
    )
}

fn identity(case: &Case) -> (&str, usize) {
    (
        case.substitution.as_deref().unwrap_or_default(),
        case.occurrence,
    )
}

impl<'a> SiblingRecordings<'a> {
    pub fn index(cases: &'a [Case]) -> Self {
        let mut by_family: BTreeMap<String, Vec<Recording<'a>>> = BTreeMap::new();
        for case in cases {
            let Some(corpus::Expected::Tree(tree)) = &case.expected else {
                continue;
            };
            if crate::parser::applicability::needs_override(case).is_some() {
                continue;
            }
            by_family
                .entry(family_key(case))
                .or_default()
                .push(Recording {
                    identity: identity(case),
                    tree,
                    rendering: rendering(case),
                });
        }
        SiblingRecordings { by_family }
    }

    pub fn tree_for(&self, case: &Case) -> Option<&str> {
        let family = self.by_family.get(&family_key(case))?;
        let mine = identity(case);
        let want = rendering(case);
        let mut matching = family
            .iter()
            .filter(|recording| recording.identity != mine && recording.rendering == want);
        let tree = matching.next()?.tree;
        matching
            .all(|recording| recording.tree == tree)
            .then_some(tree)
    }
}

#[test]
fn matching_sibling_trees_agree_until_one_differs() {
    let case = Case {
        file: "synthetic.test".to_string(),
        sql: "SELECT 1\n".to_string(),
        substitution: None,
        occurrence: 1,
        mode: corpus::Mode::Statement,
        show_location_text: true,
        config: Default::default(),
        expected: None,
    };
    let recording = |occurrence, tree| Recording {
        identity: ("", occurrence),
        tree,
        rendering: rendering(&case),
    };
    let key = family_key(&case);
    let mut siblings = SiblingRecordings {
        by_family: BTreeMap::from([(
            key.clone(),
            vec![recording(2, "same tree"), recording(3, "same tree")],
        )]),
    };

    assert_eq!(siblings.tree_for(&case), Some("same tree"));
    siblings
        .by_family
        .get_mut(&key)
        .unwrap()
        .push(recording(4, "different tree"));
    assert_eq!(siblings.tree_for(&case), None);
}

const DRY_RUN_ROOT_EOF: &str = "end of script";
const STATEMENT_ROOT_EOF: &str = "end of statement";

fn under_root(case: &Case, verified: &Verified) -> Verified {
    match (case.mode, verified) {
        (corpus::Mode::Statement, Verified::Rejects(line)) if line.contains(DRY_RUN_ROOT_EOF) => {
            Verified::Rejects(line.replace(DRY_RUN_ROOT_EOF, STATEMENT_ROOT_EOF))
        }
        _ => verified.clone(),
    }
}

pub fn bigquery_output(
    case: &Case,
    verified: Option<&Verified>,
    sibling: Option<&str>,
    recorded: RecordedTree<'_>,
) -> Judgement {
    let verified = verified.map(|v| under_root(case, v));
    let verified = verified.as_ref();
    let parsed = parse_case(case, true);
    let diverges = |bigquery: &str, ours: String| format!("{DIVERGES} {bigquery}): {ours}");
    Judgement::plain(match (parsed, verified) {
        (Ok(dump), None) => format!(
            "{TODO_UNVERIFIED} PARSES: {}",
            corpus::escape_one_line(dump.trim_end()),
        ),
        (Err(e), None) => format!(
            "{TODO_UNVERIFIED} {}",
            corpus::escape_one_line(&e.upstream_string()),
        ),

        (Ok(dump), Some(Verified::Accepts)) => {
            let Some(tree) = sibling else {
                return against_googlesql_frontend(case, &dump, recorded);
            };
            let ours = parse_case(case, case.show_location_text)
                .expect("the same parse as above, rendered differently");
            let ours = ours.trim_end();
            if ours == tree {
                format!("PARSES: {}", corpus::escape_one_line(tree))
            } else {
                format!(
                    "{SIBLING_DIVERGES} PARSES: {}): PARSES: {}",
                    corpus::escape_one_line(tree),
                    corpus::escape_one_line(ours),
                )
            }
        }
        (Err(e), Some(Verified::Rejects(line))) if &e.upstream_string() == line => {
            corpus::escape_one_line(line)
        }

        (Ok(dump), Some(Verified::Rejects(line))) => diverges(
            line,
            format!("PARSES: {}", corpus::escape_one_line(dump.trim_end())),
        ),
        (Err(e), Some(Verified::Accepts)) => diverges(
            "accepts this input",
            corpus::escape_one_line(&e.upstream_string()),
        ),
        (Err(e), Some(Verified::Rejects(line))) => {
            diverges(line, corpus::escape_one_line(&e.upstream_string()))
        }
    })
}

#[derive(Debug)]
pub struct Judgement {
    pub output: String,
    pub tree_ledger_read: bool,
}

impl Judgement {
    fn plain(output: String) -> Judgement {
        Judgement {
            output,
            tree_ledger_read: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordedTree<'a> {
    Recorded(&'a str),
    Unasked,
    Unavailable,
}

fn against_googlesql_frontend(case: &Case, dump: &str, recorded: RecordedTree<'_>) -> Judgement {
    let tree = match recorded {
        RecordedTree::Recorded(tree) => tree,
        RecordedTree::Unasked => {
            return Judgement::plain(format!(
                "{TREE_UNASKED} PARSES: {}",
                corpus::escape_one_line(dump.trim_end()),
            ));
        }
        RecordedTree::Unavailable => {
            return Judgement::plain(format!(
                "{UNASKABLE} PARSES: {}",
                corpus::escape_one_line(dump.trim_end()),
            ));
        }
    };
    let ours = parse_case_as_the_reference_joins_it(case)
        .expect("the same parse as above, rendered differently");
    let ours = ours.trim_end();
    let output = if ours == tree {
        format!("PARSES: {}", corpus::escape_one_line(tree))
    } else {
        format!(
            "{TREE_DIVERGES} PARSES: {}): PARSES: {}",
            corpus::escape_one_line(tree),
            corpus::escape_one_line(ours),
        )
    };
    Judgement {
        output,
        tree_ledger_read: true,
    }
}

#[derive(Debug)]
pub struct TreeRow {
    pub key: String,
    pub tree: String,
    pub root: String,
}

pub fn googlesql_frontend_request() -> String {
    crate::reference::googlesql_frontend::parse_request_description(
        &crate::feature::upstream_feature_spec(),
    )
}

pub const REQUEST_HEADER: &str = "# googlesql-frontend request: ";

pub fn parse_root(case: &Case) -> ParseRoot {
    if case.config.parse_multiple {
        return ParseRoot::Multiple;
    }
    match case.mode {
        corpus::Mode::Statement => ParseRoot::Statement,
        corpus::Mode::Script => ParseRoot::Script,
        corpus::Mode::Expression => ParseRoot::Expression,
        corpus::Mode::Type => ParseRoot::Type,
    }
}

pub fn read_upstream_trees() -> Vec<TreeRow> {
    let contents = match std::fs::read_to_string(TREE_LEDGER_PATH) {
        Ok(contents) => contents,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(e) => panic!("cannot read {TREE_LEDGER_PATH}: {e}"),
    };
    let mut out: Vec<TreeRow> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for line in contents.lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut fields = line.split('\t');
        let (Some(key), Some(tree), Some(root), None) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            panic!(
                "malformed line in {TREE_LEDGER_PATH} (want exactly \
                 <key>\\t<tree>\\t<root>):\n  {line}",
            );
        };
        assert!(
            seen.insert(key.to_string()),
            "duplicate key in {TREE_LEDGER_PATH}: {key}\n\
             Re-record with compliance/scripts/ask_googlesql_frontend.py.",
        );
        out.push(TreeRow {
            key: key.to_string(),
            tree: tree.to_string(),
            root: root.to_string(),
        });
    }
    out
}

pub fn read_request_header() -> Option<String> {
    let contents = match std::fs::read_to_string(TREE_LEDGER_PATH) {
        Ok(contents) => contents,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => panic!("cannot read {TREE_LEDGER_PATH}: {e}"),
    };
    contents
        .lines()
        .find_map(|line| line.strip_prefix(REQUEST_HEADER))
        .map(str::to_string)
}

pub fn upstream_trees() -> BTreeMap<String, String> {
    read_upstream_trees()
        .into_iter()
        .map(|row| (row.key, unescape_one_line(&row.tree)))
        .collect()
}

pub fn read_verified_rows() -> Vec<ledger::Row> {
    ledger::read_rows(std::path::Path::new(VERIFIED_PATH))
}

pub fn read_verified() -> BTreeMap<String, Verified> {
    ledger::verdicts(std::path::Path::new(VERIFIED_PATH))
}

const PROBE: &str = "@@@@";
const PROBE_JOIN: &str = "; with `@@@@` appended: ";
const NOT_PROBED: &str =
    "; not probed: a syntax error at end of input, which `@@@@` cannot leave alone";
const ACCEPTED_OUTRIGHT: &str = "accepted outright";
const NO_REPLY: &str = "None";

/// What the service appends after `Unexpected "["`'s position. The parser does not write it,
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

pub fn verdict_supported_by(evidence: &str, sql: Option<&str>) -> Result<String, String> {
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

pub const NON_LANGUAGE_REPLIES: &[&str] = &[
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

pub fn prune_verified(keep: &BTreeSet<String>, why: &BTreeMap<String, String>) {
    let contents = read_committed(VERIFIED_PATH);
    let mut out = String::new();
    let mut removed: Vec<String> = Vec::new();
    for line in contents.lines() {
        if line.is_empty() || line.starts_with('#') {
            out.push_str(line);
            out.push('\n');
            continue;
        }
        let key = line.split('\t').next().unwrap_or_default();
        if keep.contains(key) {
            out.push_str(line);
            out.push('\n');
        } else {
            let reason = why.get(key).map_or("unexplained", String::as_str);
            removed.push(format!("  - {key}\n      {reason}"));
        }
    }
    crate::harness::atomic_write::write(VERIFIED_PATH, out).expect("write verified ledger");
    eprintln!(
        "PARSER_GOLDEN_PRUNE_VERIFIED: removed {} row(s) from {VERIFIED_PATH}:\n{}",
        removed.len(),
        removed.join("\n"),
    );
}

fn read_committed(path: &str) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| {
        panic!(
            "cannot read {path}: {e}\n\
             Generate it with: {}",
            crate::UPDATE_COMMAND,
        )
    })
}

pub fn read_overrides_header() -> String {
    let contents = read_committed(OVERRIDES_PATH);
    let head: Vec<&str> = contents
        .lines()
        .take_while(|line| line.starts_with('#'))
        .collect();
    let mut header = head.join("\n");
    header.push('\n');
    header
}

pub fn read_overrides() -> BTreeMap<String, Override> {
    let contents = read_committed(OVERRIDES_PATH);
    let mut out = BTreeMap::new();
    for line in contents.lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut fields = line.split('\t');
        let (Some(key), Some(output), Some(why), None) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            panic!(
                "malformed line in {OVERRIDES_PATH} (want exactly \
                 <key>\\t<expected>\\t<why>):\n  {line}",
            );
        };
        assert!(
            out.insert(
                key.to_string(),
                Override {
                    output: output.to_string(),
                    why: why.to_string(),
                },
            )
            .is_none(),
            "duplicate key in {OVERRIDES_PATH}: {key}\n\
             Regenerate with: {}",
            crate::UPDATE_COMMAND,
        );
    }
    out
}

pub fn write_verify_sql(run: &crate::parser::Run, path: &str) {
    let sql: BTreeMap<String, &str> = run
        .cases
        .iter()
        .filter(|case| askable_by_dry_run(case))
        .map(|case| (case.key(), case.sql.as_str()))
        .collect();
    let mut contents = String::new();
    let mut count = 0;
    let mut withheld = 0;
    for (key, entry) in run.overrides.iter().filter(|(_, e)| e.is_todo()) {
        let Some(text) = sql.get(key) else {
            withheld += 1;
            continue;
        };
        let bare = entry
            .output
            .strip_prefix(TODO_UNVERIFIED)
            .unwrap_or(&entry.output);
        contents.push_str(&format!(
            "{key}\t{TODO_UNVERIFIED}\t{}\t{}\n",
            bare.trim_start(),
            corpus::escape_one_line(text),
        ));
        count += 1;
    }
    std::fs::write(path, contents).expect("write verifier input");
    eprintln!(
        "PARSER_GOLDEN_VERIFY_SQL: wrote {count} unanswered case(s) to {path} \
         ({withheld} withheld: a dry run cannot be asked this case's question — \
         see askable_by_dry_run)",
    );
}

pub fn write_tree_sql(run: &crate::parser::Run, path: &str) {
    let by_key: BTreeMap<String, &Case> = run.cases.iter().map(|case| (case.key(), case)).collect();
    let mut contents = String::new();
    let mut count = 0;
    for key in run.tree_unasked.keys() {
        let case = by_key[key];
        contents.push_str(&format!(
            "{key}\t{}\t{}\n",
            parse_root(case).name(),
            corpus::escape_one_line(&case.sql),
        ));
        count += 1;
    }
    std::fs::write(path, contents).expect("write the googlesql-frontend input");
    eprintln!(
        "PARSER_GOLDEN_TREE_SQL: wrote {count} unasked case(s) to {path} \
         ({} withheld as {UNASKABLE} — googlesql-frontend cannot be asked their question)",
        run.unaskable.len(),
    );
}

pub fn askable_by_dry_run(case: &Case) -> bool {
    !case.config.parse_multiple
        && matches!(case.mode, corpus::Mode::Statement | corpus::Mode::Script)
}

fn render_overrides(overrides: &BTreeMap<String, Override>) -> String {
    let mut contents = String::from(OVERRIDES_HEADER);
    for (key, expectation) in overrides.iter().filter(|(_, e)| e.is_committed_row()) {
        contents.push_str(&format!(
            "{key}\t{}\t{}\n",
            expectation.output, expectation.why,
        ));
    }
    contents
}

/// Fails when the committed overrides file is not byte for byte the one
/// `--update` writes, which `parser::report::drift` leaves to this: a changed `why`,
/// the header, row order, and line endings.
pub fn overrides_unwritten(overrides: &BTreeMap<String, Override>) -> Option<String> {
    crate::harness::report::not_regenerated(
        OVERRIDES_PATH,
        &read_committed(OVERRIDES_PATH),
        &render_overrides(overrides),
        crate::UPDATE_COMMAND,
    )
}

pub fn write_overrides(overrides: &BTreeMap<String, Override>) -> String {
    let unanswered = overrides.values().filter(|e| e.is_todo()).count();
    let written = overrides.values().filter(|e| e.is_committed_row()).count();
    crate::harness::atomic_write::write(OVERRIDES_PATH, render_overrides(overrides))
        .expect("write BigQuery overrides");
    format!(
        "{OVERRIDES_PATH} rewritten\nparser: {written} self-judged BigQuery override(s) \
         ({unanswered} still awaiting a verified answer); the other {} override(s) meet an \
         expectation another committed file already carries and are pinned by OVERRIDE_CENSUS \
         instead",
        overrides.len() - written,
    )
}

pub const OVERRIDES_HEADER: &str = "\
# Parser overrides without an external expected output.
# Upstream language options can differ from BigQuery's. Prefer verified output
# in bigquery_verified.txt, upstream_trees.txt, or a sibling corpus variant;
# those cases are pinned by cases.txt and OVERRIDE_CENSUS, not duplicated here.
#
# Generated by `cargo run -p bigquerysql-compliance -- --update`; do not hand-edit.
# Sorted, tab-separated fields:
#   <case key>\t<expected output>\t<why upstream's recording does not apply>
# Trees escape newlines; errors use `ERROR: [Syntax error: ]<msg> [at L:C]`.
#
# Markers:
#   TODO(unverified): local output awaiting BigQuery evidence; fails.
#   DIVERGES(bigquery: ...): differs from bigquery_verified.txt; fails.
#   DIVERGES(upstream: ...): differs from a sibling corpus tree; fails.
#   DIVERGES(googlesql-frontend: ...): differs from upstream_trees.txt; fails.
#   ACCEPTS(googlesql-frontend cannot be asked): PARSES: ...
#     BigQuery accepts the input, but the reference protocol cannot represent
#     its macro expansion mode. Pins the local tree and passes separately from
#     externally verified tree matches. Other configuration axes are askable.
#
# Every marker pins exact output. Only corpus or external evidence changes its
# meaning; an override never exempts a case from execution or scoring.
# Unasked reference trees fail and are exported by PARSER_GOLDEN_TREE_SQL,
# without a committed row. Run ask_googlesql_frontend.py to obtain their evidence.
";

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
fn a_ledger_answer_is_read_for_the_root_that_asked() {
    let case = |mode: corpus::Mode, parse_multiple: bool| Case {
        file: "generic_ddl.test".to_string(),
        sql: "CREATE RESERVATION\n".to_string(),
        substitution: None,
        occurrence: 1,
        mode,
        show_location_text: true,
        config: corpus::Config {
            parse_multiple,
            ..Default::default()
        },
        expected: None,
    };
    let script_eof =
        Verified::Rejects("ERROR: Syntax error: Unexpected end of script [at 1:19]".to_string());

    assert_eq!(
        under_root(&case(corpus::Mode::Statement, false), &script_eof),
        Verified::Rejects("ERROR: Syntax error: Unexpected end of statement [at 1:19]".to_string()),
    );
    assert_eq!(
        under_root(&case(corpus::Mode::Script, false), &script_eof),
        script_eof,
    );
    assert_eq!(
        under_root(
            &case(corpus::Mode::Statement, false),
            &Verified::Rejects(
                "ERROR: Syntax error: Expected \"(\" but got end of script [at 1:7]".to_string()
            ),
        ),
        Verified::Rejects(
            "ERROR: Syntax error: Expected \"(\" but got end of statement [at 1:7]".to_string()
        ),
    );
    let elsewhere =
        Verified::Rejects("ERROR: Syntax error: Unexpected keyword WHERE [at 1:30]".to_string());
    assert_eq!(
        under_root(&case(corpus::Mode::Statement, false), &elsewhere),
        elsewhere,
    );
    assert_eq!(
        under_root(&case(corpus::Mode::Statement, false), &Verified::Accepts),
        Verified::Accepts,
    );

    assert!(askable_by_dry_run(&case(corpus::Mode::Statement, false)));
    assert!(!askable_by_dry_run(&case(corpus::Mode::Statement, true)));
    assert!(!askable_by_dry_run(&case(corpus::Mode::Expression, false)));
}

#[test]
fn every_start_symbol_the_corpus_runs_a_case_under_is_a_root_the_protocol_names() {
    let case = |mode: corpus::Mode, parse_multiple: bool| Case {
        file: "synthetic.test".to_string(),
        sql: "SELECT 1\n".to_string(),
        substitution: None,
        occurrence: 1,
        mode,
        show_location_text: true,
        config: corpus::Config {
            parse_multiple,
            ..Default::default()
        },
        expected: None,
    };
    for (mode, name) in [
        (corpus::Mode::Statement, "statement"),
        (corpus::Mode::Script, "script"),
        (corpus::Mode::Expression, "expression"),
        (corpus::Mode::Type, "type"),
    ] {
        assert_eq!(
            parse_root(&case(mode, false)).name(),
            name,
            "the corpus's `[mode={name}]` is a start symbol `parse.extendedRequest.root` or \
             `parse.request` names, so there is a question to put and no case may be excused \
             from the tree ledger for want of a root",
        );
        assert_eq!(
            parse_root(&case(mode, true)).name(),
            "parse_multiple",
            "`[parse_multiple]` outranks the mode, exactly as `parse_case` does: the case is run \
             one statement at a time from the resumable root, which the protocol names \
             PARSE_MULTIPLE",
        );
    }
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

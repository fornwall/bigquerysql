//! What parser cases expect whose recording does not apply to BigQuery, and the files that hold it.

use std::collections::BTreeMap;
use std::path::Path;

use bigquerysql::dialect::ErrorExt as _;

use crate::corpus::format::{escape_one_line, unescape_one_line};
use crate::harness::ledger::{self, Verified};
use crate::harness::outcome::Reason;
use crate::harness::report::{not_regenerated, some_of};
use crate::parser::Run;
use crate::parser::applicability::{Cause, needs_override};
use crate::parser::corpus::{Case, Expected, Mode};
use crate::parser::outcome::{parse_case, parse_case_as_the_reference_joins_it};
use crate::reference::googlesql_frontend::ParseRoot;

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
const DIVERGES: &str = "DIVERGES(";
const TREE_UNASKED: &str = "TODO(tree unasked):";
const UNASKABLE: &str = "ACCEPTS(googlesql-frontend cannot be asked):";

/// The expectation of a case that is scored against BigQuery instead of its recording.
#[derive(Debug)]
pub struct Override {
    /// Why our answer does not meet it, if it does not.
    pub reason: Option<Reason>,
    pub output: String,
    pub why: String,
    /// Whether our answer is the recorded one, which the override says is wrong for BigQuery.
    pub matches_recording: bool,
    /// Whether the expected tree is the one `upstream_trees.txt` holds for the case.
    pub reads_upstream_tree: bool,
}

impl Override {
    /// Whether no other file holds the expected output, so that `bigquery_overrides.txt` does.
    fn is_committed_row(&self) -> bool {
        let markers = [TODO_UNVERIFIED, DIVERGES, UNASKABLE];
        markers.iter().any(|marker| self.output.starts_with(marker))
    }
}

/// The tree that all other variants with the input and the root of `case` record, if they agree
/// and their recordings apply to BigQuery.
pub fn sibling_tree<'a>(case: &'a Case, cases: &'a [Case]) -> Option<&'a str> {
    let settings = |case: &Case| {
        let config = &case.config;
        (
            config.mode,
            config.show_location_text,
            config.parse_multiple,
        )
    };
    let variant = |case: &'a Case| (case.substitution.as_deref().unwrap_or(""), case.occurrence);
    let mut trees = cases
        .iter()
        .filter(|other| (&other.sql, &other.file) == (&case.sql, &case.file))
        .filter(|other| variant(other) != variant(case) && settings(other) == settings(case))
        .filter(|other| needs_override(other).is_none())
        .filter_map(|other| match &other.expected {
            Some(Expected::Tree(tree)) => Some(tree.as_str()),
            _ => None,
        });
    let tree = trees.next()?;
    trees.all(|other| other == tree).then_some(tree)
}

#[test]
fn matching_sibling_trees_agree_until_one_differs() {
    let sibling = |occurrence, tree: &str| Case {
        occurrence,
        ..Case::synthetic(
            "synthetic.test",
            "SELECT 1\n",
            Some(Expected::Tree(tree.to_owned())),
        )
    };
    let mut cases = vec![
        sibling(1, "its own tree"),
        sibling(2, "same tree"),
        sibling(3, "same tree"),
    ];
    assert_eq!(sibling_tree(&cases[0].clone(), &cases), Some("same tree"));
    cases.push(sibling(4, "different tree"));
    assert_eq!(sibling_tree(&cases[0].clone(), &cases), None);
}

/// The verdict of a dry run, which parses a script, as it reads for the root of `case`.
fn under_root(case: &Case, verified: &Verified) -> Verified {
    match verified {
        Verified::Rejects(line) if case.config.mode == Mode::Statement => {
            Verified::Rejects(line.replace("end of script", "end of statement"))
        }
        _ => verified.clone(),
    }
}

/// What BigQuery answers for `case`, whose recording does not apply because of `cause`, and
/// whether we answer the same. The tree of an input that BigQuery accepts is the `sibling` one,
/// or else the `upstream_tree`.
pub fn bigquery_output(
    case: &Case,
    cause: Cause,
    verified: Option<&Verified>,
    sibling: Option<&str>,
    upstream_tree: Option<&str>,
) -> Override {
    let parses = |tree: &str| format!("PARSES: {}", escape_one_line(tree.trim_end()));
    let parsed = parse_case(case, true);
    let ours = match &parsed {
        Ok(tree) => parses(tree),
        Err(e) => escape_one_line(&e.upstream_string()),
    };
    let verified = verified
        .filter(|_| askable_by_dry_run(case))
        .map(|verified| under_root(case, verified));
    let compare = |source: &str, tree: &str, ours: Result<String, bigquerysql::Error>| {
        let (tree, ours) = (parses(tree), parses(&ours.expect("the input parses")));
        if tree == ours {
            (None, tree)
        } else {
            (
                Some(Reason::WrongTree),
                format!("{DIVERGES}{source}: {tree}): {ours}"),
            )
        }
    };
    let may_ask = cause.googlesql_frontend_can_be_asked();
    let (reason, output) = match (&parsed, &verified) {
        (_, None) => (
            Some(Reason::UnverifiedExpectation),
            format!("{TODO_UNVERIFIED} {ours}"),
        ),
        (Ok(_), Some(Verified::Accepts)) => match (sibling, upstream_tree) {
            (Some(tree), _) => compare(
                "upstream",
                tree,
                parse_case(case, case.config.show_location_text),
            ),
            _ if !may_ask => (None, format!("{UNASKABLE} {ours}")),
            (None, Some(tree)) => compare(
                "googlesql-frontend",
                tree,
                parse_case_as_the_reference_joins_it(case),
            ),
            (None, None) => (
                Some(Reason::GooglesqlFrontendUnasked),
                format!("{TREE_UNASKED} {ours}"),
            ),
        },
        (Err(e), Some(Verified::Rejects(line))) if &e.upstream_string() == line => (None, ours),
        (_, Some(verified)) => {
            let theirs = match verified {
                Verified::Accepts => "accepts this input",
                Verified::Rejects(line) => line,
            };
            (
                Some(Reason::BigQueryDiverges),
                format!("{DIVERGES}bigquery: {theirs}): {ours}"),
            )
        }
    };
    let accepted = parsed.is_ok() && verified == Some(Verified::Accepts);
    Override {
        reason,
        output,
        why: cause.text,
        matches_recording: false,
        reads_upstream_tree: accepted && may_ask && sibling.is_none() && upstream_tree.is_some(),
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
    match case.config.mode {
        Mode::Statement => ParseRoot::Statement,
        Mode::Script => ParseRoot::Script,
        Mode::Expression => ParseRoot::Expression,
        Mode::Type => ParseRoot::Type,
    }
}

pub fn read_upstream_trees() -> Vec<TreeRow> {
    ledger::read_fields(Path::new(TREE_LEDGER_PATH))
        .into_iter()
        .map(|[key, tree, root]| TreeRow { key, tree, root })
        .collect()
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
    ledger::read_rows(Path::new(VERIFIED_PATH))
}

pub fn read_verified() -> BTreeMap<String, Verified> {
    ledger::verdicts(Path::new(VERIFIED_PATH))
}

/// Writes the cases that lack a verdict for `verify_with_bigquery.py`.
pub fn write_verify_sql(run: &Run, path: &str) {
    let unverified = |case: &&Case| {
        let entry = run.overrides.get(&case.key());
        entry.is_some_and(|entry| entry.reason == Some(Reason::UnverifiedExpectation))
            && askable_by_dry_run(case)
    };
    let row = |case: &Case| format!("{}\t{}\n", case.key(), escape_one_line(&case.sql));
    let rows: String = run.cases.iter().filter(unverified).map(row).collect();
    std::fs::write(path, rows).expect("write the verifier's input");
}

/// Writes the cases that lack a tree for `ask_googlesql_frontend.py`.
pub fn write_tree_sql(run: &Run, path: &str) {
    let unasked = |case: &&Case| {
        let entry = run.overrides.get(&case.key());
        entry.is_some_and(|entry| entry.reason == Some(Reason::GooglesqlFrontendUnasked))
    };
    let row = |case: &Case| {
        let root = parse_root(case).name();
        format!("{}\t{root}\t{}\n", case.key(), escape_one_line(&case.sql))
    };
    let rows: String = run.cases.iter().filter(unasked).map(row).collect();
    std::fs::write(path, rows).expect("write the googlesql-frontend input");
}

pub fn askable_by_dry_run(case: &Case) -> bool {
    !case.config.parse_multiple && matches!(case.config.mode, Mode::Statement | Mode::Script)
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

/// Why the parser overrides do not hold as they are committed, if they do not.
pub fn failure(run: &Run) -> Option<String> {
    let wrong: Vec<_> = run
        .overrides
        .iter()
        .filter(|(_, entry)| entry.matches_recording)
        .collect();
    if !wrong.is_empty() {
        let mut out = format!(
            "{} overridden case(s) match their recording exactly. Review BigQuery's features in \
             src/features.txt, whether the parser follows them, and whether \
             applicability::needs_override is too broad:\n",
            wrong.len(),
        );
        some_of(&mut out, &wrong, |out, (key, entry)| {
            out.push_str(&format!("  {key}\n    overridden because: {}\n", entry.why));
        });
        return Some(out);
    }
    let committed = std::fs::read_to_string(OVERRIDES_PATH).unwrap_or_default();
    not_regenerated(
        OVERRIDES_PATH,
        &committed,
        &render_overrides(&run.overrides),
        crate::UPDATE_COMMAND,
    )
}

pub fn write_overrides(run: &Run) -> std::io::Result<()> {
    crate::harness::atomic_write::write(OVERRIDES_PATH, render_overrides(&run.overrides))
}

const OVERRIDES_HEADER: &str = "\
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

#[cfg(test)]
fn case_under(mode: Mode, parse_multiple: bool) -> Case {
    let mut case = Case::synthetic("synthetic.test", "SELECT 1\n", None);
    case.config.mode = mode;
    case.config.parse_multiple = parse_multiple;
    case
}

#[test]
fn a_dry_run_verdict_is_read_for_the_root_of_the_case() {
    let read = |mode, line: &str| {
        let verified = Verified::Rejects(format!("ERROR: Syntax error: {line}"));
        match under_root(&case_under(mode, false), &verified) {
            Verified::Rejects(line) => line,
            Verified::Accepts => panic!("{line} became an acceptance"),
        }
    };
    let end_of_script = "Unexpected end of script [at 1:19]";
    for (mode, line, want) in [
        (
            Mode::Statement,
            end_of_script,
            "Unexpected end of statement [at 1:19]",
        ),
        (Mode::Script, end_of_script, end_of_script),
        (
            Mode::Statement,
            "Expected \"(\" but got end of script [at 1:7]",
            "Expected \"(\" but got end of statement [at 1:7]",
        ),
        (
            Mode::Statement,
            "Unexpected keyword WHERE [at 1:30]",
            "Unexpected keyword WHERE [at 1:30]",
        ),
    ] {
        assert_eq!(read(mode, line), format!("ERROR: Syntax error: {want}"));
    }
    let statement = case_under(Mode::Statement, false);
    assert_eq!(
        under_root(&statement, &Verified::Accepts),
        Verified::Accepts
    );

    assert!(askable_by_dry_run(&statement));
    assert!(!askable_by_dry_run(&case_under(Mode::Statement, true)));
    assert!(!askable_by_dry_run(&case_under(Mode::Expression, false)));
}

#[test]
fn every_mode_has_a_root_the_protocol_names_and_parse_multiple_outranks_it() {
    for (mode, name) in [
        (Mode::Statement, "statement"),
        (Mode::Script, "script"),
        (Mode::Expression, "expression"),
        (Mode::Type, "type"),
    ] {
        assert_eq!(parse_root(&case_under(mode, false)).name(), name);
        assert_eq!(parse_root(&case_under(mode, true)).name(), "parse_multiple");
    }
}

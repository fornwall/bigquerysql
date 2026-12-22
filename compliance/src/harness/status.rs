use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};

use crate::harness::{atomic_write, report};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Passing,
    /// A pass with BigQuery's answer in place of the recorded one.
    PassingOverride,
    Failing,
    Ignored,
}

impl Status {
    const ALL: [Status; 4] = [
        Status::Passing,
        Status::PassingOverride,
        Status::Failing,
        Status::Ignored,
    ];

    fn label(self) -> &'static str {
        match self {
            Status::Passing => "passing",
            Status::PassingOverride => "passing(override)",
            Status::Failing => "failing",
            Status::Ignored => "ignored",
        }
    }

    fn passes(self) -> bool {
        matches!(self, Status::Passing | Status::PassingOverride)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub status: Status,
    pub reason: String,
}

impl Row {
    fn new(status: Status, reason: impl Into<String>) -> Self {
        let reason = one_line(reason);
        Row { status, reason }
    }

    pub fn passing() -> Self {
        Row::new(Status::Passing, "")
    }

    pub fn passing_override() -> Self {
        Row::new(Status::PassingOverride, "")
    }

    pub fn failing(reason: impl Into<String>) -> Self {
        Row::new(Status::Failing, reason)
    }

    pub fn ignored(reason: impl Into<String>) -> Self {
        Row::new(Status::Ignored, reason)
    }
}

/// The `<status>\t<reason>` of the row in a status file.
impl fmt::Display for Row {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}\t{}", self.status.label(), self.reason)
    }
}

pub type Rows = BTreeMap<String, Row>;

pub const NONDETERMINISTIC: &str = "nondeterministic: ";

pub const DIVERGENCE: &str = "divergence: ";

pub const DECLINED: &str = "declined: ";

/// An argued row records the argument and, after this, the failure it was
/// argued about. Regeneration rewrites only the second half, so a row whose
/// measured failure moves off the one its argument answers fails this file
/// instead of keeping a sentence about a disagreement that is no longer there.
pub const MEASURED: &str = " || measured: ";

pub const KEY_SEPARATOR: &str = " :: ";

pub fn one_line(reason: impl Into<String>) -> String {
    reason
        .into()
        .replace(['\n', '\r'], " ⏎ ")
        .replace('\t', " ")
        .trim()
        .to_owned()
}

pub fn truncated(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((cut, _)) => format!("{}…", &text[..cut]),
        None => text.to_owned(),
    }
}

/// A scored tier and where its pinned statuses live. Each crate that scores a
/// tier names its own, so the ledger stays beside the code that measures it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tier {
    /// The name the tier's file and failure messages call it by.
    pub name: &'static str,
    /// The directory holding the tier's `cases.txt`.
    pub data_dir: &'static str,
    /// The command that regenerates the file, which every failure names.
    pub update_command: &'static str,
}

impl Tier {
    pub fn path(self) -> PathBuf {
        Path::new(self.data_dir).join("cases.txt")
    }
}

/// A tier's committed file, as its bytes and as the rows they parse into.
#[derive(Debug)]
pub struct Committed {
    pub text: String,
    pub rows: Rows,
}

pub fn read_committed(tier: Tier) -> Result<Committed, String> {
    let path = tier.path();
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("cannot read {} ({e})", path.display()))?;
    let rows = parse(&text, &path.display().to_string())?;
    Ok(Committed { text, rows })
}

pub fn read(tier: Tier) -> Result<Rows, String> {
    read_committed(tier).map(|committed| committed.rows)
}

pub fn write(tier: Tier, rows: &Rows) -> std::io::Result<()> {
    let path = tier.path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    atomic_write::write(path, render(tier, rows))
}

pub fn parse(text: &str, origin: &str) -> Result<Rows, String> {
    let mut rows = Rows::new();
    for (index, line) in text.lines().enumerate() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let error = |what: &str| Err(format!("{origin}:{}: {what}: {line:?}", index + 1));
        let fields: Vec<_> = line.split('\t').collect();
        let [key, status, reason] = fields[..] else {
            return error("want <case key>\\t<status>\\t<reason>");
        };
        let Some(status) = Status::ALL.into_iter().find(|s| s.label() == status) else {
            return error("want the status passing, passing(override), failing or ignored");
        };
        if status.passes() != reason.is_empty() {
            return error("want a reason unless the status is passing");
        }
        let reason = reason.to_owned();
        if rows
            .insert(key.to_owned(), Row { status, reason })
            .is_some()
        {
            return error("duplicate case key");
        }
    }
    Ok(rows)
}

pub fn render(tier: Tier, rows: &Rows) -> String {
    let Tier {
        name,
        update_command,
        ..
    } = tier;
    let mut out = format!(
        "# The pinned status of every upstream case in the `{name}` tier, sorted by key.\n\
         #\n\
         #   <case key>\\t<status>\\t<reason>\n\
         #\n\
         # `status` is passing, failing or ignored; a pass that substituted BigQuery's\n\
         # answer for upstream's recorded one is `passing(override)`. A failing or\n\
         # ignored row carries the actual message; a passing row carries nothing.\n\
         #\n\
         # ANY status change fails the run, in either direction — a case that starts\n\
         # passing is as much a change to review as one that stops — and so does a\n\
         # new reason under an unchanged status. Regenerate with:\n\
         #\n\
         #   {update_command}\n\
         #\n\
         # Three reason prefixes mark a row a person wrote:\n\
         #\n\
         #   `{NONDETERMINISTIC}` the case has no single answer on either engine, so\n\
         #     its verdict is discarded rather than measured -- otherwise the gate\n\
         #     would flap on a coin toss. Adding one is a hand edit.\n\
         #   `{DECLINED}` the recording is not BigQuery's to reproduce: it turns on a\n\
         #     behaviour the service does not have, so there is nothing to meet and\n\
         #     nothing to fix. Its verdict is discarded too. Adding one is a hand edit.\n\
         #     Only the engine tier discards a verdict, and only on an `ignored` row.\n\
         #     On any other row the case is measured, so its measured reason replaces\n\
         #     either prefix and the run fails until that is regenerated.\n\
         #   `{DIVERGENCE}` the failure is argued: the corpus is the outlier, the live\n\
         #     service was asked, and the row carries the answer with its date. This\n\
         #     one is still MEASURED -- when the disagreement goes, the status changes\n\
         #     and this file fails, which is why an argued failure stays `failing`.\n\
         #     Regeneration keeps the argument while that status holds. It is\n\
         #     followed by `{MEASURED}<the failure it answers>`, which\n\
         #     regeneration rewrites: an argued row that starts failing for an\n\
         #     unrelated reason fails this file rather than keeping a sentence about\n\
         #     a disagreement nothing measures any more.\n"
    );
    for (key, row) in rows {
        assert!(
            !key.contains('\t') && !key.contains('\n'),
            "case key {key:?} contains a field separator"
        );
        out.push_str(&format!("{key}\t{row}\n"));
    }
    out
}

/// The `ignored` rows whose reason a person wrote, which a tier that discards
/// those verdicts hands back as its measurement.
pub fn authoritative(rows: &Rows) -> BTreeMap<String, String> {
    rows.iter()
        .filter(|(_, row)| {
            let by_hand = [NONDETERMINISTIC, DECLINED];
            row.status == Status::Ignored && by_hand.iter().any(|p| row.reason.starts_with(p))
        })
        .map(|(key, row)| (key.clone(), row.reason.clone()))
        .collect()
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Counts {
    pub total: usize,
    pub passing: usize,
    pub overrides: usize,
    pub failing: usize,
    pub divergences: usize,
    pub ignored: usize,
    pub declined: usize,
}

pub fn counts(rows: &Rows) -> Counts {
    let mut counts = Counts {
        total: rows.len(),
        ..Counts::default()
    };
    for row in rows.values() {
        match row.status {
            Status::Passing => counts.passing += 1,
            Status::PassingOverride => {
                counts.passing += 1;
                counts.overrides += 1;
            }
            Status::Failing => counts.failing += 1,
            Status::Ignored => counts.ignored += 1,
        }
        if row.status == Status::Failing && row.reason.starts_with(DIVERGENCE) {
            counts.divergences += 1;
        }
        if row.status == Status::Ignored && row.reason.starts_with(DECLINED) {
            counts.declined += 1;
        }
    }
    counts
}

/// The rows `--update` writes for a run that measured `measured`: every measured case, and the
/// committed rows of all but `files` if the run read only those.
///
/// Only a divergence's argument outlives the measurement. A `nondeterministic:` or `declined:`
/// reason survives because the tier hands it back as its measurement (smallquery's engine tier
/// does, see `authoritative`).
pub fn regenerate(committed: &Rows, measured: &Rows, files: Option<&BTreeSet<String>>) -> Rows {
    let is_read = |key: &str| {
        let file = key.split(KEY_SEPARATOR).next().unwrap_or_default();
        files.is_none_or(|files| files.contains(file))
    };
    let mut out: Rows = committed
        .iter()
        .filter(|(key, _)| !is_read(key))
        .map(|(key, row)| (key.clone(), row.clone()))
        .collect();
    for (key, row) in measured {
        let mut row = row.clone();
        if let Some(pinned) = committed.get(key)
            && pinned.status == row.status
            && pinned.reason.starts_with(DIVERGENCE)
        {
            let argument = pinned.reason.split(MEASURED).next().unwrap_or_default();
            row.reason = format!("{argument}{MEASURED}{}", row.reason);
        }
        out.insert(key.clone(), row);
    }
    out
}

/// Lists the rows that differ between two versions of a status file, with both in full: two
/// reasons can differ only past any cut.
pub fn changes(committed: &Rows, rewritten: &Rows) -> String {
    let keys: BTreeSet<&String> = committed.keys().chain(rewritten.keys()).collect();
    let changed: Vec<_> = keys
        .into_iter()
        .map(|key| (key, committed.get(key), rewritten.get(key)))
        .filter(|(_, was, now)| was != now)
        .collect();
    if changed.is_empty() {
        return String::new();
    }
    let show = |row: Option<&Row>| row.map_or_else(|| "no row".to_owned(), Row::to_string);
    let mut out = format!("{} row(s) changed:\n", changed.len());
    report::some_of(&mut out, &changed, |out, (key, was, now)| {
        out.push_str(&format!(
            "  {key}\n    was: {}\n    now: {}\n",
            show(*was),
            show(*now)
        ));
    });
    out
}

/// Why the committed file of `tier` is not the one `--update` writes for `rewritten`, if it is
/// not. Rows say more than the first differing line, so the bytes are compared only once every
/// row agrees.
pub fn failure(tier: Tier, committed: &Committed, rewritten: &Rows) -> Option<String> {
    let path = tier.path().display().to_string();
    let changes = changes(&committed.rows, rewritten);
    if changes.is_empty() {
        let rendered = render(tier, rewritten);
        return report::not_regenerated(&path, &committed.text, &rendered, tier.update_command);
    }
    Some(format!(
        "{path} does not match this run. {changes}\n\
         A case that starts passing is as much a change to review as one that stops, and an \
         argued row whose measured failure moved needs its argument read again. If every change \
         is intended, regenerate the file and review the diff:\n  {}\n",
        tier.update_command,
    ))
}

pub fn reasons(rows: &Rows) -> BTreeMap<String, usize> {
    let mut reasons = BTreeMap::new();
    for row in rows.values() {
        if !row.reason.is_empty() {
            *reasons.entry(row.reason.clone()).or_default() += 1;
        }
    }
    reasons
}

#[cfg(test)]
mod tests {
    use super::*;

    const TIER: Tier = Tier {
        name: "engine",
        data_dir: "data/engine",
        update_command: "cargo run -p a-scoring-crate -- --update",
    };

    fn rows(pairs: &[(&str, Row)]) -> Rows {
        pairs
            .iter()
            .map(|(key, row)| ((*key).to_owned(), row.clone()))
            .collect()
    }

    #[test]
    fn a_rendered_file_parses_back_to_the_same_rows() {
        let original = rows(&[
            ("a :: one", Row::passing()),
            ("a :: two", Row::passing_override()),
            ("b :: three", Row::failing("result mismatch: 1 vs 2")),
            (
                "b :: four",
                Row::ignored("unsupported: correlated ARRAY subquery"),
            ),
        ]);
        let text = render(TIER, &original);
        assert!(
            text.starts_with("# The pinned status of every upstream case in the `engine` tier"),
            "{text}"
        );
        assert!(
            text.contains("#   cargo run -p a-scoring-crate -- --update\n"),
            "{text}"
        );
        assert!(text.contains("a :: two\tpassing(override)\t\n"), "{text}");
        assert_eq!(parse(&text, "test").expect("parses"), original);
    }

    #[test]
    fn malformed_rows_are_errors() {
        for (text, want) in [
            ("k\tpassing", "want <case key>"),
            ("k\tpassing\t\textra", "want <case key>"),
            ("k\tmaybe\treason", "want the status"),
            ("k\tfailing(override)\tboom", "want the status"),
            ("k\tpassing\tbecause", "want a reason unless"),
            ("k\tfailing\t", "want a reason unless"),
            ("k\tpassing\t\nk\tfailing\tx", "duplicate case key"),
        ] {
            let error = parse(text, "test").expect_err(&format!("must reject {text:?}"));
            assert!(error.contains(want), "{error} (for {text:?})");
        }
    }

    #[test]
    fn a_reason_keeps_its_shape_on_one_line() {
        assert_eq!(
            one_line("No matching signature\n  Argument types: INT64"),
            "No matching signature ⏎   Argument types: INT64",
        );
        assert_eq!(one_line("a\tb"), "a b");
        assert_eq!(truncated("abcdef", 3), "abc…");
        assert_eq!(truncated("abc", 3), "abc");
        assert_eq!(truncated("⏎⏎⏎⏎", 2), "⏎⏎…");
    }

    #[test]
    fn regeneration_writes_what_was_measured_and_keeps_an_argument() {
        let argued = "divergence: the service answers 3, measured 2026-08-09";
        let failing = |reason: &str| Row::failing(reason);
        let argued_about = |failure: &str| failing(&format!("{argued}{MEASURED}{failure}"));
        for (pinned, measured, written) in [
            (Row::passing(), Row::passing(), Row::passing()),
            (Row::passing_override(), Row::passing(), Row::passing()),
            (
                Row::passing(),
                Row::passing_override(),
                Row::passing_override(),
            ),
            (failing("boom"), Row::passing(), Row::passing()),
            (Row::passing(), failing("now broken"), failing("now broken")),
            (failing("1 vs 2"), failing("1 vs 3"), failing("1 vs 3")),
            (
                Row::ignored("ARRAY subquery"),
                Row::ignored("IN subquery"),
                Row::ignored("IN subquery"),
            ),
            // An argument stays while the case fails, followed by the failure measured now.
            (
                argued_about("1 vs 2"),
                failing("1 vs 2"),
                argued_about("1 vs 2"),
            ),
            (
                argued_about("1 vs 2"),
                failing("1 vs 9"),
                argued_about("1 vs 9"),
            ),
            (failing(argued), failing("1 vs 2"), argued_about("1 vs 2")),
            (argued_about("1 vs 2"), Row::passing(), Row::passing()),
            // The other prefixes stay only where the tier hands them back.
            (
                Row::ignored("nondeterministic: a draw"),
                Row::ignored("nondeterministic: a draw"),
                Row::ignored("nondeterministic: a draw"),
            ),
            (
                failing("nondeterministic: a draw"),
                failing("1 vs 2"),
                failing("1 vs 2"),
            ),
            (
                failing("declined: wrong tree"),
                failing("wrong tree"),
                failing("wrong tree"),
            ),
            (
                Row::ignored("declined: a primary key"),
                Row::ignored("requires a language feature"),
                Row::ignored("requires a language feature"),
            ),
            (
                Row::ignored("declined: a primary key"),
                Row::passing(),
                Row::passing(),
            ),
        ] {
            let committed = rows(&[("f :: case", pinned)]);
            let measured = rows(&[("f :: case", measured)]);
            let rewritten = regenerate(&committed, &measured, None);
            assert_eq!(
                rewritten["f :: case"], written,
                "{committed:?} {measured:?}"
            );
        }
    }

    #[test]
    fn a_run_over_some_files_keeps_the_rows_of_the_others() {
        let committed = rows(&[
            ("selected :: kept", Row::passing()),
            ("selected :: removed", Row::passing()),
            ("empty :: removed", Row::failing("old failure")),
            ("selected_more :: unvisited", Row::passing()),
        ]);
        let measured = rows(&[
            ("selected :: kept", Row::passing()),
            ("selected :: added", Row::passing()),
        ]);
        // A selected file may lose every case, so the scope comes from the input paths.
        let files = BTreeSet::from(["selected".to_owned(), "empty".to_owned()]);
        let some = regenerate(&committed, &measured, Some(&files));
        assert!(some.keys().eq([
            "selected :: added",
            "selected :: kept",
            "selected_more :: unvisited"
        ]));
        assert_eq!(regenerate(&committed, &measured, None), measured);
    }

    #[test]
    fn a_run_fails_with_every_changed_row_in_full() {
        let long = "result mismatch: ".to_owned() + &"1, ".repeat(80);
        let before = rows(&[
            ("f :: gone", Row::ignored("skipped")),
            ("f :: reworded", Row::failing(format!("{long}2"))),
            ("f :: same", Row::failing("boom")),
            ("f :: substituted", Row::passing()),
        ]);
        let after = rows(&[
            ("f :: new", Row::passing()),
            ("f :: reworded", Row::failing(format!("{long}9"))),
            ("f :: same", Row::failing("boom")),
            ("f :: substituted", Row::passing_override()),
        ]);
        let changes = changes(&before, &after);
        assert_eq!(
            changes,
            format!(
                "4 row(s) changed:\n  \
                 f :: gone\n    was: ignored\tskipped\n    now: no row\n  \
                 f :: new\n    was: no row\n    now: passing\t\n  \
                 f :: reworded\n    was: failing\t{long}2\n    now: failing\t{long}9\n  \
                 f :: substituted\n    was: passing\t\n    now: passing(override)\t\n"
            )
        );
        let text = render(TIER, &before);
        let committed = Committed { text, rows: before };
        let failure = failure(TIER, &committed, &after).expect("rows changed");
        assert!(failure.contains(&changes), "{failure}");
        assert!(failure.contains(TIER.update_command), "{failure}");
    }

    #[test]
    fn only_an_unmeasurable_reason_is_handed_back_to_the_tier() {
        let committed = rows(&[
            (
                "with_queries :: with_run_once2",
                Row::ignored(format!("{NONDETERMINISTIC}the CTE draws a random 4-of-10")),
            ),
            (
                "dml_insert :: insert_duplicate_row_error",
                Row::ignored(format!("{DECLINED}the framework enforces a primary key")),
            ),
            ("f :: ordinary", Row::ignored("requires a language feature")),
            (
                "f :: argued",
                Row::failing(format!("{DIVERGENCE}measured on the service 2026-08-09")),
            ),
            (
                "f :: misfiled",
                Row::failing(format!("{DECLINED}on a failing row")),
            ),
        ]);
        assert!(authoritative(&committed).keys().eq([
            "dml_insert :: insert_duplicate_row_error",
            "with_queries :: with_run_once2",
        ]));
    }

    /// The rows of a file with a stray comment are the committed ones.
    #[test]
    fn a_file_whose_rows_all_match_still_fails_unless_update_writes_it() {
        let rows = rows(&[("a :: one", Row::passing())]);
        let written = render(TIER, &rows);
        for (text, is_failure) in [
            (written.clone(), false),
            (format!("{written}# a stray comment\n"), true),
        ] {
            assert_eq!(parse(&text, "test").expect("parses"), rows);
            let committed = Committed {
                text,
                rows: rows.clone(),
            };
            let failure = failure(TIER, &committed, &rows);
            assert_eq!(failure.is_some(), is_failure, "{failure:?}");
        }
    }

    #[test]
    fn counts_add_up_with_subcounts_inside_their_statuses() {
        let counted = counts(&rows(&[
            ("a", Row::passing()),
            ("b", Row::passing_override()),
            ("c", Row::failing("boom")),
            ("d", Row::ignored("skipped")),
            ("e", Row::ignored("skipped")),
            (
                "f",
                Row::ignored(format!("{DECLINED}not BigQuery's question")),
            ),
            (
                "g",
                Row::failing(format!("{DIVERGENCE}the corpus is the outlier")),
            ),
        ]));
        assert_eq!(
            counted,
            Counts {
                total: 7,
                passing: 2,
                overrides: 1,
                failing: 2,
                divergences: 1,
                ignored: 3,
                declined: 1,
            }
        );
        assert_eq!(
            counted.passing + counted.failing + counted.ignored,
            counted.total
        );
    }
}

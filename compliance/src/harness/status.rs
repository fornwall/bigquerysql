use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};

use crate::harness::{atomic_write, report};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Status {
    Passing,
    Failing,
    Ignored,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Passing => "passing",
            Status::Failing => "failing",
            Status::Ignored => "ignored",
        }
    }
}

impl fmt::Display for Status {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub status: Status,
    pub overridden: bool,
    pub reason: String,
}

impl Row {
    pub fn passing() -> Self {
        Row {
            status: Status::Passing,
            overridden: false,
            reason: String::new(),
        }
    }

    pub fn passing_override() -> Self {
        Row {
            overridden: true,
            ..Row::passing()
        }
    }

    pub fn failing(reason: impl Into<String>) -> Self {
        Row {
            status: Status::Failing,
            overridden: false,
            reason: one_line(reason),
        }
    }

    pub fn ignored(reason: impl Into<String>) -> Self {
        Row {
            status: Status::Ignored,
            overridden: false,
            reason: one_line(reason),
        }
    }

    pub fn status_field(&self) -> String {
        if self.overridden {
            format!("{}(override)", self.status)
        } else {
            self.status.to_string()
        }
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

pub fn argued_about(reason: &str) -> Option<&str> {
    reason
        .starts_with(DIVERGENCE)
        .then(|| reason.split_once(MEASURED).map_or("", |(_, tail)| tail))
}

fn argument_of(reason: &str) -> &str {
    reason.split_once(MEASURED).map_or(reason, |(head, _)| head)
}

pub fn is_authoritative(reason: &str) -> bool {
    reason.starts_with(NONDETERMINISTIC) || reason.starts_with(DECLINED)
}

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

/// Fails when `committed`, a tier file's bytes, is not the file `--update`
/// writes for `rows`. `parse` reads past a carriage return, blank and comment
/// lines, and row order, all of which `render` rewrites.
pub fn unwritten(tier: Tier, committed: &str, rows: &Rows) -> Option<String> {
    report::not_regenerated(
        &tier.path().display().to_string(),
        committed,
        &render(tier, rows),
        tier.update_command,
    )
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
    for (number, line) in text.lines().enumerate() {
        let number = number + 1;
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut fields = line.split('\t');
        let (Some(key), Some(status), Some(reason)) = (fields.next(), fields.next(), fields.next())
        else {
            return Err(format!(
                "{origin}:{number}: want <case key>\\t<status>\\t<reason>, got {line:?}"
            ));
        };
        if fields.next().is_some() {
            return Err(format!(
                "{origin}:{number}: a fourth column — the override marker rides in \
                 the status column, as `passing(override)`: {line:?}"
            ));
        }
        let (status, overridden) = match status.strip_suffix("(override)") {
            Some(status) => (status, true),
            None => (status, false),
        };
        let status = match status {
            "passing" => Status::Passing,
            "failing" => Status::Failing,
            "ignored" => Status::Ignored,
            other => {
                return Err(format!(
                    "{origin}:{number}: unknown status {other:?}; want passing, failing or ignored"
                ));
            }
        };
        if overridden && status != Status::Passing {
            return Err(format!(
                "{origin}:{number}: `{status}(override)` — the marker is only \
                 meaningful on a pass (see the module docs); a substituted \
                 expectation that still does not match is a plain failing row"
            ));
        }
        if status == Status::Passing && !reason.is_empty() {
            return Err(format!(
                "{origin}:{number}: a passing row carries no reason, got {reason:?}"
            ));
        }
        if status != Status::Passing && reason.is_empty() {
            return Err(format!("{origin}:{number}: a {status} row must say why"));
        }
        if rows
            .insert(
                key.to_owned(),
                Row {
                    status,
                    overridden,
                    reason: reason.to_owned(),
                },
            )
            .is_some()
        {
            return Err(format!("{origin}:{number}: duplicate case key {key:?}"));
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
        out.push_str(key);
        out.push('\t');
        out.push_str(&row.status_field());
        out.push('\t');
        out.push_str(&row.reason);
        out.push('\n');
    }
    out
}

/// The `ignored` rows whose reason a person wrote, which a tier that discards
/// those verdicts hands back as its measurement.
pub fn authoritative(rows: &Rows) -> BTreeMap<String, String> {
    rows.iter()
        .filter(|(_, row)| row.status == Status::Ignored && is_authoritative(&row.reason))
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
            Status::Failing => counts.failing += 1,
            Status::Ignored => counts.ignored += 1,
        }
        if row.overridden {
            counts.overrides += 1;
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub key: String,
    pub from: String,
    pub to: String,
    pub reason: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope<'a> {
    Whole,
    Files(&'a BTreeSet<String>),
}

impl Scope<'_> {
    fn contains(self, key: &str) -> bool {
        match self {
            Self::Whole => true,
            Self::Files(files) => key
                .split_once(KEY_SEPARATOR)
                .is_some_and(|(file, _)| files.contains(file)),
        }
    }
}

/// A case whose status held while the reason regeneration would write for it
/// moved off the pinned one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReasonChange {
    pub key: String,
    pub status: String,
    pub was: String,
    pub now: String,
}

#[derive(Debug, Default)]
pub struct Diff {
    pub changed: Vec<Change>,
    pub reason_changed: Vec<ReasonChange>,
    pub added: Vec<(String, Row)>,
    pub removed: Vec<(String, Row)>,
    pub argued_elsewhere: Vec<Change>,
}

/// Reports every row `--update` would write differently. The bytes around the
/// rows — header, order, line endings — are `unwritten`'s to check.
pub fn diff(committed: &Rows, measured: &Rows, scope: Scope<'_>) -> Diff {
    let mut out = Diff::default();
    for (key, row) in measured {
        match committed.get(key) {
            Some(pinned) if pinned.status != row.status || pinned.overridden != row.overridden => {
                out.changed.push(Change {
                    key: key.clone(),
                    from: pinned.status_field(),
                    to: row.status_field(),
                    reason: row.reason.clone(),
                });
            }
            Some(pinned) => {
                if let Some(answered) = argued_about(&pinned.reason)
                    && answered != row.reason
                {
                    out.argued_elsewhere.push(Change {
                        key: key.clone(),
                        from: answered.to_owned(),
                        to: row.reason.clone(),
                        reason: argument_of(&pinned.reason).to_owned(),
                    });
                    continue;
                }
                let rewritten = regenerated(Some(pinned), row);
                if rewritten.reason != pinned.reason {
                    out.reason_changed.push(ReasonChange {
                        key: key.clone(),
                        status: pinned.status_field(),
                        was: pinned.reason.clone(),
                        now: rewritten.reason,
                    });
                }
            }
            None => out.added.push((key.clone(), row.clone())),
        }
    }
    for (key, row) in committed {
        if scope.contains(key) && !measured.contains_key(key) {
            out.removed.push((key.clone(), row.clone()));
        }
    }
    out
}

/// The row regeneration writes for a case pinned as `pinned` and measured as
/// `row`. `diff` compares against this same row, so the run and `--update`
/// cannot disagree about which reasons survive.
///
/// Only a divergence's argument outlives the measurement. A `nondeterministic:`
/// or `declined:` reason survives because the tier hands it back as its
/// measurement (smallquery's engine tier does, see `authoritative`); on any other
/// row the tier measured the case, so its reason replaces the pinned one.
fn regenerated(pinned: Option<&Row>, row: &Row) -> Row {
    match pinned {
        Some(pinned)
            if pinned.status == row.status
                && pinned.overridden == row.overridden
                && pinned.reason.starts_with(DIVERGENCE) =>
        {
            Row {
                reason: format!("{}{MEASURED}{}", argument_of(&pinned.reason), row.reason),
                ..row.clone()
            }
        }
        _ => row.clone(),
    }
}

pub fn measured_view(committed: &Rows, measured: &Rows) -> Rows {
    measured
        .iter()
        .map(|(key, row)| (key.clone(), regenerated(committed.get(key), row)))
        .collect()
}

pub fn regenerate(committed: &Rows, measured: &Rows, scope: Scope<'_>) -> Rows {
    let mut out = measured_view(committed, measured);
    for (key, row) in committed {
        if !scope.contains(key) {
            out.entry(key.clone()).or_insert_with(|| row.clone());
        }
    }
    out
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

impl Diff {
    pub fn is_empty(&self) -> bool {
        self.changed.is_empty()
            && self.reason_changed.is_empty()
            && self.added.is_empty()
            && self.removed.is_empty()
            && self.argued_elsewhere.is_empty()
    }

    pub fn failure(&self, tier: Tier) -> Option<String> {
        if self.is_empty() {
            return None;
        }
        let mut out = format!(
            "the committed rows of the `{}` tier do not match this run \
             ({})\n",
            tier.name,
            tier.path().display(),
        );
        if !self.changed.is_empty() {
            out.push_str(&format!(
                "\n{} case(s) changed status. A case that started passing is as much \
                 a change to review as one that stopped:\n",
                self.changed.len(),
            ));
            report::some_of(&mut out, &self.changed, |out, change| {
                out.push_str(&format!(
                    "  {}\n    {} -> {}: {}\n",
                    change.key,
                    change.from,
                    change.to,
                    truncated(&change.reason, 160),
                ));
            });
        }
        if !self.reason_changed.is_empty() {
            out.push_str(&format!(
                "\n{} case(s) kept their status, but this run measures a different reason. \
                 The reason is what the next reader takes the gap to be, so a stale one \
                 misdirects them:\n",
                self.reason_changed.len(),
            ));
            // Printed in full: two reasons can differ only past any cut, and
            // measured reasons run to a few hundred characters.
            report::some_of(&mut out, &self.reason_changed, |out, change| {
                out.push_str(&format!(
                    "  {}  ({})\n    was: {}\n    now: {}\n",
                    change.key, change.status, change.was, change.now,
                ));
            });
        }
        if !self.added.is_empty() {
            out.push_str(&format!(
                "\n{} case(s) are new to the corpus:\n",
                self.added.len()
            ));
            report::some_of(&mut out, &self.added, |out, (key, row)| {
                out.push_str(&format!("  + {key}  ({})\n", row.status_field()));
            });
        }
        if !self.removed.is_empty() {
            out.push_str(&format!(
                "\n{} pinned case(s) the corpus no longer has:\n",
                self.removed.len()
            ));
            report::some_of(&mut out, &self.removed, |out, (key, row)| {
                out.push_str(&format!("  - {key}  ({})\n", row.status_field()));
            });
        }
        if !self.argued_elsewhere.is_empty() {
            out.push_str(&format!(
                "\n{} argued row(s) still fail, but not for the failure the argument \
                 answers. Re-read the argument against the new message before \
                 regenerating: if it is about something else now, the row owes a fresh \
                 measurement rather than a rewritten second half:\n",
                self.argued_elsewhere.len(),
            ));
            report::some_of(&mut out, &self.argued_elsewhere, |out, change| {
                out.push_str(&format!(
                    "  {}\n    argued: {}\n    was:    {}\n    now:    {}\n",
                    change.key,
                    truncated(&change.reason, 160),
                    change.from,
                    change.to,
                ));
            });
        }
        out.push_str(&format!(
            "\nIf every line above is intended, regenerate the pin and review the \
             diff it prints:\n  {}\n",
            tier.update_command,
        ));
        Some(out)
    }

    pub fn regeneration_summary(&self, tier: Tier) -> String {
        let name = tier.name;
        if self.is_empty() {
            return format!("{name}: no change.");
        }
        let mut out = format!(
            "{name}: {} changed, {} with a new reason, {} added, {} removed, {} argued \
             elsewhere\n",
            self.changed.len(),
            self.reason_changed.len(),
            self.added.len(),
            self.removed.len(),
            self.argued_elsewhere.len(),
        );
        report::some_of(&mut out, &self.changed, |out, change| {
            out.push_str(&format!(
                "  ~ {}  {} -> {}\n",
                change.key, change.from, change.to
            ));
        });
        report::some_of(&mut out, &self.reason_changed, |out, change| {
            out.push_str(&format!(
                "  = {}  ({}) new reason\n",
                change.key, change.status
            ));
        });
        report::some_of(&mut out, &self.added, |out, (key, row)| {
            out.push_str(&format!("  + {key}  ({})\n", row.status_field()));
        });
        report::some_of(&mut out, &self.removed, |out, (key, row)| {
            out.push_str(&format!("  - {key}  ({})\n", row.status_field()));
        });
        report::some_of(&mut out, &self.argued_elsewhere, |out, change| {
            out.push_str(&format!(
                "  ? {}  argued about another failure\n",
                change.key
            ));
        });
        out
    }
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
            ("k\tpassing\t\textra", "a fourth column"),
            ("k\tmaybe\treason", "unknown status"),
            ("k\tfailing(override)\tboom", "only meaningful on a pass"),
            ("k\tpassing\tbecause", "passing row carries no reason"),
            ("k\tfailing\t", "must say why"),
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
    fn any_status_change_is_a_failure_in_either_direction() {
        let committed = rows(&[
            ("f :: won", Row::failing("boom")),
            ("f :: lost", Row::passing()),
            ("f :: gone", Row::ignored("skipped")),
            ("f :: substituted", Row::passing()),
            ("f :: unsubstituted", Row::passing_override()),
        ]);
        let measured = rows(&[
            ("f :: won", Row::passing()),
            ("f :: lost", Row::failing("now broken")),
            ("f :: new", Row::passing()),
            ("f :: substituted", Row::passing_override()),
            ("f :: unsubstituted", Row::passing()),
        ]);

        let whole = diff(&committed, &measured, Scope::Whole);
        assert_eq!(whole.changed.len(), 4);
        assert_eq!(whole.added.len(), 1);
        assert_eq!(whole.removed.len(), 1);
        let failure = whole.failure(TIER).expect("a change must fail");
        assert!(
            failure.contains("f :: won\n    failing -> passing"),
            "{failure}"
        );
        assert!(
            failure.contains("f :: lost\n    passing -> failing"),
            "{failure}"
        );
        assert!(
            failure.contains("f :: substituted\n    passing -> passing(override)"),
            "{failure}"
        );
        assert!(
            failure.contains("f :: unsubstituted\n    passing(override) -> passing"),
            "{failure}"
        );
        assert!(failure.contains("+ f :: new"), "{failure}");
        assert!(failure.contains("- f :: gone"), "{failure}");
        assert!(failure.contains(TIER.update_command), "{failure}");

        assert!(diff(&committed, &committed, Scope::Whole).is_empty());
        assert!(
            diff(&committed, &committed, Scope::Whole)
                .failure(TIER)
                .is_none()
        );
    }

    #[test]
    fn a_reason_change_under_an_unchanged_status_is_a_failure() {
        let committed = rows(&[
            (
                "f :: failing",
                Row::failing("internal error: columns do not line up"),
            ),
            (
                "f :: ignored",
                Row::ignored("unsupported: correlated ARRAY subquery"),
            ),
            ("f :: unmoved", Row::failing("result mismatch: 1 vs 2")),
        ]);
        let measured = rows(&[
            (
                "f :: failing",
                Row::failing("unsupported: a correlated MATCH_RECOGNIZE"),
            ),
            (
                "f :: ignored",
                Row::ignored("unsupported: correlated IN subquery"),
            ),
            ("f :: unmoved", Row::failing("result mismatch: 1 vs 2")),
        ]);

        let failure = diff(&committed, &measured, Scope::Whole)
            .failure(TIER)
            .expect("a row whose reason moved must fail the run, as a status change does");
        assert!(
            failure.contains(
                "  f :: failing  (failing)\n    \
                 was: internal error: columns do not line up\n    \
                 now: unsupported: a correlated MATCH_RECOGNIZE\n"
            ),
            "{failure}"
        );
        assert!(
            failure.contains(
                "  f :: ignored  (ignored)\n    \
                 was: unsupported: correlated ARRAY subquery\n    \
                 now: unsupported: correlated IN subquery\n"
            ),
            "{failure}"
        );
        assert!(!failure.contains("f :: unmoved"), "{failure}");
        assert!(failure.contains(TIER.update_command), "{failure}");
    }

    /// Pinned rows, and measurements regeneration writes each of them back
    /// unchanged for: a plain reason measured again, a divergence whose
    /// recorded failure is the measured one, and an authoritative `ignored`
    /// row a tier hands back verbatim instead of measuring it.
    fn unchanged_by_regeneration() -> (Rows, Rows) {
        let argued = format!("{DIVERGENCE}the service answers 3, measured 2026-08-09");
        let random = format!("{NONDETERMINISTIC}the CTE draws a random 4-of-10");
        let declined = format!("{DECLINED}the framework enforces a primary key");
        let committed = rows(&[
            ("f :: passing", Row::passing()),
            ("f :: substituted", Row::passing_override()),
            ("f :: failing", Row::failing("result mismatch: 1 vs 2")),
            ("f :: ignored", Row::ignored("requires a language feature")),
            (
                "f :: argued",
                Row::failing(format!("{argued}{MEASURED}result mismatch: 1 vs 9")),
            ),
            ("f :: drawn", Row::ignored(random.clone())),
            ("f :: declined", Row::ignored(declined.clone())),
        ]);
        let measured = rows(&[
            ("f :: passing", Row::passing()),
            ("f :: substituted", Row::passing_override()),
            ("f :: failing", Row::failing("result mismatch: 1 vs 2")),
            ("f :: ignored", Row::ignored("requires a language feature")),
            ("f :: argued", Row::failing("result mismatch: 1 vs 9")),
            ("f :: drawn", Row::ignored(random)),
            ("f :: declined", Row::ignored(declined)),
        ]);
        (committed, measured)
    }

    /// Pinned rows carrying an authoritative prefix the tier does not hand
    /// back, with what the tier measures for each instead.
    fn authoritative_but_measured() -> (Rows, Rows) {
        let declined = format!("{DECLINED}the framework enforces a primary key");
        let committed = rows(&[
            (
                "f :: misfiled",
                Row::failing(format!("{NONDETERMINISTIC}on a failing row")),
            ),
            ("f :: declined_and_measured", Row::ignored(declined)),
            (
                "f :: relabelled",
                Row::failing(format!("{DECLINED}wrong tree: got A (want B)")),
            ),
        ]);
        let measured = rows(&[
            ("f :: misfiled", Row::failing("result mismatch: 5 vs 6")),
            (
                "f :: declined_and_measured",
                Row::ignored("requires a language feature"),
            ),
            (
                "f :: relabelled",
                Row::failing("wrong tree: got A (want B)"),
            ),
        ]);
        (committed, measured)
    }

    #[test]
    fn an_unchanged_ledger_passes() {
        let (committed, measured) = unchanged_by_regeneration();
        let unchanged = diff(&committed, &measured, Scope::Whole);
        assert!(unchanged.is_empty(), "{unchanged:?}");
        assert_eq!(unchanged.failure(TIER), None);
        assert_eq!(regenerate(&committed, &measured, Scope::Whole), committed);
    }

    #[test]
    fn an_authoritative_reason_survives_only_where_the_tier_hands_it_back() {
        let (committed, mut measured) = unchanged_by_regeneration();
        let rewritten = regenerate(&committed, &measured, Scope::Whole);
        for key in ["f :: drawn", "f :: declined"] {
            assert_eq!(rewritten[key], committed[key], "{key}");
            let alone = rows(&[(key, measured[key].clone())]);
            let unchanged = diff(&committed, &alone, Scope::Files(&BTreeSet::new()));
            assert!(unchanged.is_empty(), "{key}: {unchanged:?}");
        }

        // Anywhere else the tier measured the case: the prefix is no excuse
        // for a reason the measurement does not give.
        let (pinned, measurement) = authoritative_but_measured();
        let failure = diff(&pinned, &measurement, Scope::Whole)
            .failure(TIER)
            .expect("a measured row must not keep an authoritative prefix");
        for (key, row) in &pinned {
            assert!(
                failure.contains(&format!(
                    "  {key}  ({})\n    was: {}\n    now: {}\n",
                    row.status_field(),
                    row.reason,
                    measurement[key].reason,
                )),
                "{key}: {failure}"
            );
        }
        assert_eq!(regenerate(&pinned, &measurement, Scope::Whole), measurement);

        // Once the status the reason was written for moves, the measurement
        // replaces it and the run fails on the status change.
        measured.insert("f :: declined".to_owned(), Row::passing());
        let moved = measured;
        let changed = diff(&committed, &moved, Scope::Whole);
        assert_eq!(changed.changed.len(), 1, "{changed:?}");
        assert_eq!(
            regenerate(&committed, &moved, Scope::Whole)["f :: declined"],
            Row::passing()
        );
    }

    /// The row check fails exactly when `--update` would rewrite a row;
    /// `unwritten` covers the bytes around the rows.
    #[test]
    fn the_run_fails_exactly_when_regeneration_would_rewrite_a_row() {
        let (committed, unchanged) = unchanged_by_regeneration();
        let (authoritative, measured_instead) = authoritative_but_measured();
        let argued = committed["f :: argued"].clone();
        let mut cases: Vec<(&str, Row, Row)> = committed
            .iter()
            .map(|(key, row)| (key.as_str(), row.clone(), unchanged[key].clone()))
            .chain(
                authoritative
                    .iter()
                    .map(|(key, row)| (key.as_str(), row.clone(), measured_instead[key].clone())),
            )
            .collect();
        cases.extend([
            (
                "reworded failing",
                Row::failing("result mismatch: 1 vs 2"),
                Row::failing("result mismatch: 1 vs 3"),
            ),
            (
                "reworded ignored",
                Row::ignored("unsupported: correlated ARRAY subquery"),
                Row::ignored("unsupported: correlated IN subquery"),
            ),
            (
                "status change",
                Row::failing("result mismatch: 1 vs 2"),
                Row::passing(),
            ),
            ("override change", Row::passing(), Row::passing_override()),
            (
                "argued elsewhere",
                argued,
                Row::failing("result mismatch: 1 vs 8"),
            ),
        ]);
        for (name, pinned, measured) in cases {
            let committed = rows(&[("f :: case", pinned)]);
            let measured = rows(&[("f :: case", measured)]);
            assert_eq!(
                diff(&committed, &measured, Scope::Whole).is_empty(),
                regenerate(&committed, &measured, Scope::Whole) == committed,
                "{name}: the run must fail exactly when --update would rewrite the row",
            );
        }
    }

    #[test]
    fn regeneration_keeps_a_hand_written_reason_only_while_its_status_holds() {
        let committed = rows(&[
            (
                "f :: argued",
                Row::failing(format!("{DIVERGENCE}measured on the service 2026-08-09")),
            ),
            (
                "f :: fixed",
                Row::failing(format!("{DIVERGENCE}the corpus is the outlier")),
            ),
            ("f :: plain", Row::failing("result mismatch: 1 vs 2")),
            ("elsewhere :: unvisited", Row::passing()),
        ]);
        let measured = rows(&[
            ("f :: argued", Row::failing("result mismatch: 1 vs 2")),
            ("f :: fixed", Row::passing()),
            ("f :: plain", Row::failing("result mismatch: 3 vs 4")),
        ]);

        let whole = regenerate(&committed, &measured, Scope::Whole);
        assert_eq!(
            whole["f :: argued"].reason,
            format!(
                "{}{MEASURED}result mismatch: 1 vs 2",
                committed["f :: argued"].reason
            ),
        );
        assert_eq!(whole["f :: fixed"], Row::passing());
        assert_eq!(whole["f :: plain"].reason, "result mismatch: 3 vs 4");
        assert!(!whole.contains_key("elsewhere :: unvisited"));
        let files = BTreeSet::from(["f".to_owned()]);
        let visited = regenerate(&committed, &measured, Scope::Files(&files));
        assert_eq!(visited["elsewhere :: unvisited"], Row::passing());
    }

    #[test]
    fn filtered_runs_detect_removed_cases_and_preserve_unvisited_files() {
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
        // A selected file may lose every case, so scope must come from input
        // paths rather than the keys that happen to remain in measured output.
        let files = BTreeSet::from(["selected".to_owned(), "empty".to_owned()]);
        let scope = Scope::Files(&files);

        let changes = diff(&committed, &measured, scope);
        assert!(changes.changed.is_empty());
        assert_eq!(
            changes.added,
            vec![("selected :: added".to_owned(), Row::passing())]
        );
        assert_eq!(
            changes.removed,
            vec![
                ("empty :: removed".to_owned(), Row::failing("old failure")),
                ("selected :: removed".to_owned(), Row::passing()),
            ],
        );

        let rewritten = regenerate(&committed, &measured, scope);
        assert_eq!(
            rewritten,
            rows(&[
                ("selected :: kept", Row::passing()),
                ("selected :: added", Row::passing()),
                ("selected_more :: unvisited", Row::passing()),
            ]),
        );
        assert!(diff(&rewritten, &measured, scope).is_empty());
    }

    #[test]
    fn an_argued_row_records_the_failure_it_answers_and_fails_when_that_moves() {
        let argued = format!("{DIVERGENCE}the service answers 3, measured 2026-08-09");
        let committed = rows(&[(
            "f :: argued",
            Row::failing(format!("{argued}{MEASURED}result mismatch: 1 vs 2")),
        )]);

        let unmoved = rows(&[("f :: argued", Row::failing("result mismatch: 1 vs 2"))]);
        assert!(diff(&committed, &unmoved, Scope::Whole).is_empty());
        assert_eq!(
            regenerate(&committed, &unmoved, Scope::Whole)["f :: argued"].reason,
            committed["f :: argued"].reason,
        );

        let moved = rows(&[("f :: argued", Row::failing("result mismatch: 1 vs 9"))]);
        let diff = diff(&committed, &moved, Scope::Whole);
        assert!(diff.changed.is_empty());
        assert_eq!(diff.argued_elsewhere.len(), 1);
        assert!(
            diff.reason_changed.is_empty(),
            "an argued row is reported once, with its argument: {diff:?}"
        );
        let failure = diff
            .failure(TIER)
            .expect("an argued row failing for another reason must fail the gate");
        assert!(
            failure.contains("argued: divergence: the service answers 3"),
            "{failure}"
        );
        assert!(
            failure.contains("was:    result mismatch: 1 vs 2"),
            "{failure}"
        );
        assert!(
            failure.contains("now:    result mismatch: 1 vs 9"),
            "{failure}"
        );
        assert_eq!(
            regenerate(&committed, &moved, Scope::Whole)["f :: argued"].reason,
            format!("{argued}{MEASURED}result mismatch: 1 vs 9"),
        );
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
        let pinned = authoritative(&committed);
        assert_eq!(pinned.len(), 2);
        assert!(pinned.contains_key("with_queries :: with_run_once2"));
        assert!(pinned.contains_key("dml_insert :: insert_duplicate_row_error"));
        assert!(!pinned.contains_key("f :: argued"));
        assert!(!pinned.contains_key("f :: misfiled"));
    }

    #[test]
    fn a_divergence_is_not_authoritative() {
        assert!(!is_authoritative(&format!(
            "{DIVERGENCE}the corpus is the outlier"
        )));
        for unmeasurable in [
            format!("{NONDETERMINISTIC}a draw"),
            format!("{DECLINED}not BigQuery's question"),
        ] {
            assert!(is_authoritative(&unmeasurable));
        }
        assert!(!is_authoritative("result mismatch: 1 vs 2"));
    }

    #[test]
    fn an_argued_row_prints_both_failures_in_full() {
        let shared = "result mismatch: ".to_owned() + &"1, ".repeat(80);
        let committed = rows(&[(
            "f :: argued",
            Row::failing(format!(
                "{DIVERGENCE}the service answers 3{MEASURED}{shared}2"
            )),
        )]);
        let measured = rows(&[("f :: argued", Row::failing(format!("{shared}9")))]);
        let failure = diff(&committed, &measured, Scope::Whole)
            .failure(TIER)
            .expect("an argued row failing for another reason must fail");
        assert!(
            failure.contains(&format!("    was:    {shared}2\n    now:    {shared}9\n")),
            "{failure}"
        );
    }

    #[test]
    fn a_regeneration_summary_counts_and_names_new_reasons() {
        let argued = format!("{DIVERGENCE}the service answers 3{MEASURED}result mismatch: 1 vs 2");
        let committed = rows(&[
            ("f :: flipped", Row::failing("boom")),
            ("f :: reworded", Row::failing("result mismatch: 1 vs 2")),
            ("f :: removed", Row::passing()),
            ("f :: argued", Row::failing(argued)),
            ("f :: kept", Row::ignored("requires a language feature")),
        ]);
        let measured = rows(&[
            ("f :: flipped", Row::passing()),
            ("f :: reworded", Row::failing("result mismatch: 1 vs 3")),
            ("f :: added", Row::passing_override()),
            ("f :: argued", Row::failing("result mismatch: 1 vs 9")),
            ("f :: kept", Row::ignored("requires a language feature")),
        ]);
        let summary = diff(&committed, &measured, Scope::Whole).regeneration_summary(TIER);
        assert_eq!(
            summary,
            "engine: 1 changed, 1 with a new reason, 1 added, 1 removed, 1 argued elsewhere\n  \
             ~ f :: flipped  failing -> passing\n  \
             = f :: reworded  (failing) new reason\n  \
             + f :: added  (passing(override))\n  \
             - f :: removed  (passing)\n  \
             ? f :: argued  argued about another failure\n",
        );
        assert_eq!(
            diff(&measured, &measured, Scope::Whole).regeneration_summary(TIER),
            "engine: no change."
        );
    }

    /// `parse` reads every one of these files into the committed rows, so only
    /// the comparison with what `render` writes tells them apart.
    #[test]
    fn a_file_whose_rows_all_match_still_fails_unless_update_writes_it() {
        let committed = rows(&[
            ("a :: one", Row::passing()),
            ("b :: two", Row::failing("result mismatch: 1 vs 2")),
            ("c :: three", Row::ignored("requires a language feature")),
        ]);
        let written = render(TIER, &committed);
        assert_eq!(unwritten(TIER, &written, &committed), None);
        let swapped = written
            .replace("a :: one\tpassing\t\nb :: two", "b :: two")
            .replace("c :: three", "a :: one\tpassing\t\nc :: three");
        for (name, text) in [
            ("CRLF", written.replace('\n', "\r\n")),
            (
                "no final newline",
                written.trim_end_matches('\n').to_owned(),
            ),
            ("stray comment", format!("{written}# a stray comment\n")),
            ("blank line", format!("{written}\n")),
            (
                "edited header",
                written.replacen("# The pinned", "# A pinned", 1),
            ),
            ("rows out of order", swapped),
        ] {
            assert_eq!(
                parse(&text, name).expect("parses"),
                committed,
                "{name}: the rows must match for this to test the bytes",
            );
            let failure = unwritten(TIER, &text, &committed)
                .unwrap_or_else(|| panic!("{name}: a file --update rewrites must fail"));
            assert!(
                failure.contains("is not the file `--update` writes"),
                "{failure}"
            );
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

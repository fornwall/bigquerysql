use std::collections::BTreeMap;
use std::path::Path;

use crate::harness::outcome::{Evaluations, Kind, Reason};
use crate::harness::status::Counts;

const TIER_LABEL: usize = 9;

const COUNT: usize = 5;

/// The counts of a tier on one line.
pub fn headline(tier: &str, counts: &Counts) -> String {
    debug_assert_eq!(
        counts.passing + counts.failing + counts.ignored,
        counts.total,
        "a tier's statuses must partition its cases",
    );
    let (initial, rest) = tier.split_at(1);
    format!(
        "{:<TIER_LABEL$} {:>COUNT$} upstream cases - {:>COUNT$} passing (using {} overrides), \
         {:>COUNT$} failing ({} argued), {:>COUNT$} ignored ({} declined)",
        format!("{}{rest}:", initial.to_uppercase()),
        counts.total,
        counts.passing,
        counts.overrides,
        counts.failing,
        counts.divergences,
        counts.ignored,
        counts.declined,
    )
}

pub fn percent(numerator: usize, denominator: usize) -> f64 {
    if denominator == 0 {
        return 0.0;
    }
    100.0 * numerator as f64 / denominator as f64
}

/// Writes one `count  name` row per entry, the way every tally lists its counts.
pub fn count_rows<K: std::fmt::Display>(
    out: &mut String,
    rows: impl IntoIterator<Item = (K, usize)>,
) {
    for (name, count) in rows {
        out.push_str(&format!("    {count:>5}  {name}\n"));
    }
}

pub fn ranked_counts<K: Ord>(counts: &BTreeMap<K, usize>) -> Vec<(&K, usize)> {
    let mut rows: Vec<_> = counts.iter().map(|(name, count)| (name, *count)).collect();
    rows.sort_by(|(name_a, count_a), (name_b, count_b)| {
        count_b.cmp(count_a).then_with(|| name_a.cmp(name_b))
    });
    rows
}

/// The cases of a tier by what they count as and then by reason, most common first.
pub fn summary(tier: &str, dir: &Path, evaluations: &Evaluations) -> String {
    let mut groups: BTreeMap<Option<Kind>, BTreeMap<&str, usize>> = BTreeMap::new();
    for evaluation in evaluations.values() {
        let label = match evaluation.reason.map(Reason::label) {
            Some(label) => label,
            None if evaluation.expected.starts_with("ERROR: ") => "errors",
            None => "trees",
        };
        *groups
            .entry(evaluation.kind())
            .or_default()
            .entry(label)
            .or_default() += 1;
    }
    let count = |kind| {
        groups
            .get(&kind)
            .map_or(0, |group| group.values().sum::<usize>())
    };
    let passing = count(None) + count(Some(Kind::Override));
    let mut out = format!(
        "\nUpstream {tier} corpus ({}): {:.1}% of the cases that bigquerysql could pass today\n",
        dir.display(),
        percent(passing, passing + count(Some(Kind::Library))),
    );
    for (kind, by_reason) in &groups {
        let heading = match kind {
            None => "PASS as recorded",
            Some(Kind::Override) => "PASS with BigQuery's answer in place of the recorded one",
            Some(Kind::Library) => "FAIL for bigquerysql to fix",
            Some(Kind::Harness) => "FAIL blocked on the harness",
            Some(Kind::Inapplicable) => "IGNORED because the recording does not apply to BigQuery",
        };
        out.push_str(&format!("  {:>COUNT$} {heading}:\n", count(*kind)));
        count_rows(&mut out, ranked_counts(by_reason));
    }
    out
}

/// The expected and actual output of the cases whose reason contains the value of
/// `<TIER>_GOLDEN_DETAIL`, if that is set.
pub fn detail(tier: &str, evaluations: &Evaluations) -> String {
    let variable = format!("{}_GOLDEN_DETAIL", tier.to_uppercase());
    let Ok(filter) = std::env::var(&variable) else {
        return String::new();
    };
    let limit = std::env::var(format!("{variable}_LIMIT"));
    let limit = limit.map_or(MAX_REPORTED, |limit| {
        limit.parse().expect("a number of cases")
    });
    let is_asked_for = |reason: Reason| reason.label().contains(&filter);
    let matching: Vec<_> = evaluations
        .iter()
        .filter(|(_, evaluation)| evaluation.reason.is_some_and(is_asked_for))
        .collect();
    let mut out = String::new();
    for (key, evaluation) in matching.iter().take(limit) {
        out.push_str(&format!("\n  {key}\n"));
        out.push_str(&diff_block(&evaluation.expected, &evaluation.actual));
    }
    let shown = matching.len().min(limit);
    let total = matching.len();
    out + &format!("\n  {variable}={filter:?}: showed {shown} of {total} matching case(s)\n")
}

const MAX_REPORTED: usize = 20;

pub fn some_of<T>(out: &mut String, items: &[T], mut render: impl FnMut(&mut String, &T)) {
    for item in items.iter().take(MAX_REPORTED) {
        render(out, item);
    }
    if items.len() > MAX_REPORTED {
        out.push_str(&format!("\n  … and {} more.\n", items.len() - MAX_REPORTED));
    }
}

pub fn diff_block(expected: &str, actual: &str) -> String {
    const CONTEXT: usize = 2;
    let want: Vec<&str> = expected.lines().collect();
    let got: Vec<&str> = actual.lines().collect();

    let mut head = 0;
    while head < want.len() && head < got.len() && want[head] == got[head] {
        head += 1;
    }
    let mut tail = 0;
    while tail < want.len() - head
        && tail < got.len() - head
        && want[want.len() - 1 - tail] == got[got.len() - 1 - tail]
    {
        tail += 1;
    }

    let mut out = String::new();
    let context_start = head.saturating_sub(CONTEXT);
    if context_start > 0 {
        out.push_str(&format!("      … {context_start} identical line(s)\n"));
    }
    for line in &want[context_start..head] {
        out.push_str(&format!("      {line}\n"));
    }
    for line in &want[head..want.len() - tail] {
        out.push_str(&format!("    - {line}\n"));
    }
    for line in &got[head..got.len() - tail] {
        out.push_str(&format!("    + {line}\n"));
    }
    let context_end = (want.len() - tail + CONTEXT).min(want.len());
    for line in &want[want.len() - tail..context_end] {
        out.push_str(&format!("      {line}\n"));
    }
    if context_end < want.len() {
        out.push_str(&format!(
            "      … {} identical line(s)\n",
            want.len() - context_end,
        ));
    }
    out
}

#[test]
fn diff_block_shows_only_the_differing_lines() {
    let expected = "a\nb\nc\nd\ne\nf\ng\nh";
    let actual = "a\nb\nc\nd\nE\nf\ng\nh";
    assert_eq!(
        diff_block(expected, actual),
        "      … 2 identical line(s)\n      c\n      d\n    - e\n    + E\n      f\n      g\n      … 1 identical line(s)\n",
    );
    assert_eq!(diff_block("", "x"), "    + x\n");
    assert_eq!(diff_block("x", ""), "    - x\n");
    assert_eq!(diff_block("same", "same"), "      same\n");
}

/// Fails when a committed file is not byte for byte the one `update_command`
/// writes, naming the first line where they part.
pub fn not_regenerated(
    path: &str,
    committed: &str,
    written: &str,
    update_command: &str,
) -> Option<String> {
    let difference = first_difference(committed, written)?;
    Some(format!(
        "{path} is not the file `--update` writes from this run: {difference}\n\
         Regenerate it and review the diff:\n  {update_command}\n",
    ))
}

/// Lines are compared with their ends, so that a carriage return or a missing final newline is a
/// difference.
fn first_difference(committed: &str, written: &str) -> Option<String> {
    let mut ours = committed.split_inclusive('\n');
    let mut theirs = written.split_inclusive('\n');
    for number in 1.. {
        let lines = [ours.next(), theirs.next()];
        if lines[0] == lines[1] {
            lines[0]?;
            continue;
        }
        let [ours, theirs] =
            lines.map(|line| line.map_or_else(|| "none".to_owned(), |l| format!("{l:?}")));
        return Some(format!(
            "line {number} differs\n    committed:         {ours}\n    `--update` writes: {theirs}"
        ));
    }
    None
}

#[test]
fn a_file_that_update_would_change_fails_with_its_first_differing_line() {
    let written = "# header\na\tpassing\t\n";
    assert_eq!(first_difference(written, written), None);
    for (committed, number, ours, theirs) in [
        (
            "# header\r\na\tpassing\t\r\n",
            1,
            r##""# header\r\n""##,
            r##""# header\n""##,
        ),
        (
            "# header\na\tpassing\t",
            2,
            r#""a\tpassing\t""#,
            r#""a\tpassing\t\n""#,
        ),
        ("# header\n", 2, "none", r#""a\tpassing\t\n""#),
        (
            "# header\na\tpassing\t\n# more\n",
            3,
            r##""# more\n""##,
            "none",
        ),
    ] {
        let difference = format!(
            "line {number} differs\n    committed:         {ours}\n    `--update` writes: {theirs}"
        );
        assert_eq!(first_difference(committed, written), Some(difference));
    }
}

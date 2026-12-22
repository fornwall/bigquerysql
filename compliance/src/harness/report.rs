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

#[test]
fn the_three_headlines_line_up() {
    let counts = Counts {
        total: 12360,
        passing: 3767,
        overrides: 8,
        failing: 8,
        divergences: 7,
        ignored: 8585,
        declined: 12,
    };
    for (tier, start) in [
        ("engine", "Engine:   12360 upstream"),
        ("parser", "Parser:   12360 upstream"),
        ("analyzer", "Analyzer: 12360 upstream"),
    ] {
        let rest = " cases -  3767 passing (using 8 overrides),     8 failing (7 argued),  \
                    8585 ignored (12 declined)";
        assert_eq!(headline(tier, &counts), format!("{start}{rest}"));
    }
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

#[test]
fn a_long_list_is_truncated_and_says_how_many_it_dropped() {
    let items: Vec<usize> = (0..MAX_REPORTED + 3).collect();
    let mut out = String::new();
    some_of(&mut out, &items, |out, item| {
        out.push_str(&format!("  + {item}\n"));
    });
    assert_eq!(out.matches("  + ").count(), MAX_REPORTED);
    assert!(out.ends_with("  … and 3 more.\n"), "{out}");
}

#[test]
fn a_summary_groups_the_cases_by_what_they_count_as() {
    use crate::harness::outcome::Evaluation;
    let case = |reason, expected: &str| Evaluation {
        reason,
        expected: expected.to_owned(),
        actual: String::new(),
    };
    let evaluations = Evaluations::from([
        ("a".to_owned(), case(None, "QueryStmt")),
        ("b".to_owned(), case(None, "ERROR: x [at 1:1]")),
        (
            "c".to_owned(),
            case(Some(Reason::ProductModeInternal), "QueryStmt"),
        ),
        ("d".to_owned(), case(Some(Reason::WrongTree), "QueryStmt")),
        ("e".to_owned(), case(Some(Reason::CatalogGap), "QueryStmt")),
    ]);
    let summary = summary("analyzer", Path::new("dir"), &evaluations);
    assert_eq!(
        summary,
        "\nUpstream analyzer corpus (dir): 75.0% of the cases that bigquerysql could pass today\n  \
         \u{20}   2 PASS as recorded:\n        1  errors\n        1  trees\n  \
         \u{20}   1 PASS with BigQuery's answer in place of the recorded one:\n        1  recorded \
         under PRODUCT_INTERNAL (BigQuery is PRODUCT_EXTERNAL)\n  \
         \u{20}   1 FAIL for bigquerysql to fix:\n        1  wrong tree\n  \
         \u{20}   1 FAIL blocked on the harness:\n        1  catalog fixture does not model the table\n"
    );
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
    const UPDATE: &str = "cargo run -p a-scoring-crate -- --update";
    let written = "# header\na\tpassing\t\nb\tfailing\tboom\n";
    assert_eq!(not_regenerated("f", written, written, UPDATE), None);
    for (committed, number, ours, theirs) in [
        (
            written.replace('\n', "\r\n"),
            1,
            r##""# header\r\n""##,
            r##""# header\n""##,
        ),
        (
            "# header\na\tpassing\t\nb\tfailing\tboom\r\n".to_owned(),
            3,
            r#""b\tfailing\tboom\r\n""#,
            r#""b\tfailing\tboom\n""#,
        ),
        (
            "# header\na\tpassing\t\nb\tfailing\tboom".to_owned(),
            3,
            r#""b\tfailing\tboom""#,
            r#""b\tfailing\tboom\n""#,
        ),
        (
            "# header\nb\tfailing\tboom\na\tpassing\t\n".to_owned(),
            2,
            r#""b\tfailing\tboom\n""#,
            r#""a\tpassing\t\n""#,
        ),
        (
            format!("{written}# a stray comment\n"),
            4,
            r##""# a stray comment\n""##,
            "none",
        ),
        (
            "# header\na\tpassing\t\n".to_owned(),
            3,
            "none",
            r#""b\tfailing\tboom\n""#,
        ),
        (
            written.replace("# header", "# Header"),
            1,
            r##""# Header\n""##,
            r##""# header\n""##,
        ),
    ] {
        let failure = not_regenerated("cases.txt", &committed, written, UPDATE);
        let want = format!(
            "cases.txt is not the file `--update` writes from this run: line {number} differs\n    \
             committed:         {ours}\n    `--update` writes: {theirs}\n\
             Regenerate it and review the diff:\n  {UPDATE}\n"
        );
        assert_eq!(failure, Some(want));
    }
}

use std::collections::BTreeMap;
use std::path::Path;

use crate::harness::outcome::{Evaluations, Kind, Reason};

const TIER_LABEL: usize = 9;

const COUNT: usize = 5;

pub fn headline(tier: &str, counts: &crate::harness::status::Counts) -> String {
    debug_assert_eq!(
        counts.passing + counts.failing + counts.ignored,
        counts.total,
        "a tier's statuses must partition its cases",
    );
    let divergence_note = match (counts.divergences, counts.failing) {
        (0, _) => String::new(),
        (1, 1) => " (an argued upstream divergence)".to_owned(),
        (divergences, failing) if divergences == failing => {
            " (all argued upstream divergences)".to_owned()
        }
        (1, _) => " (1 argued upstream divergence)".to_owned(),
        (divergences, _) => format!(" ({divergences} argued upstream divergences)"),
    };
    let (initial, rest) = tier.split_at(1);
    format!(
        "{:<TIER_LABEL$} {:>COUNT$} upstream cases - {:>COUNT$} passing \
         (using {} overrides), {:>COUNT$} failing{divergence_note}, {:>COUNT$} ignored ({} declined)",
        format!("{}{rest}:", initial.to_uppercase()),
        counts.total,
        counts.passing,
        counts.overrides,
        counts.failing,
        counts.ignored,
        counts.declined,
    )
}

#[test]
fn the_three_headlines_line_up_and_add_up() {
    let counts = crate::harness::status::Counts {
        total: 12360,
        passing: 3767,
        overrides: 8,
        failing: 8,
        divergences: 8,
        ignored: 8585,
        declined: 12,
    };
    let engine = headline("engine", &counts);
    assert_eq!(
        engine,
        "Engine:   12360 upstream cases -  3767 passing (using 8 overrides),     8 failing (all argued upstream divergences),  8585 ignored (12 declined)",
    );
    for (line, tier) in [
        (headline("parser", &counts), "Parser"),
        (headline("analyzer", &counts), "Analyzer"),
        (engine, "Engine"),
    ] {
        assert!(line.starts_with(tier), "{line}");
        assert_eq!(
            line.find("upstream cases"),
            Some(TIER_LABEL + 1 + COUNT + 1),
            "{line}",
        );
    }
}

#[test]
fn a_headline_names_a_partial_set_of_argued_divergences() {
    let counts = crate::harness::status::Counts {
        total: 10,
        failing: 3,
        divergences: 1,
        ignored: 7,
        ..Default::default()
    };
    let headline = headline("analyzer", &counts);
    assert!(
        headline.contains("3 failing (1 argued upstream divergence)"),
        "{headline}",
    );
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
    let limit = detail_limit(&format!("{variable}_LIMIT"));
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

fn detail_limit(var: &str) -> usize {
    parse_detail_limit(std::env::var(var).ok().as_deref(), var)
}

fn parse_detail_limit(raw: Option<&str>, var: &str) -> usize {
    let Some(raw) = raw else {
        return MAX_REPORTED;
    };
    match raw.trim().parse::<usize>() {
        Ok(0) => usize::MAX,
        Ok(limit) => limit,
        Err(e) => panic!("{var}={raw:?} is not a number of cases ({e}); 0 means no cap"),
    }
}

#[test]
fn a_detail_limit_defaults_to_the_cap_and_zero_lifts_it() {
    assert_eq!(parse_detail_limit(None, "X"), MAX_REPORTED);
    assert_eq!(parse_detail_limit(Some("0"), "X"), usize::MAX);
    assert_eq!(parse_detail_limit(Some("5"), "X"), 5);
    assert_eq!(parse_detail_limit(Some(" 5 "), "X"), 5);
}

#[test]
#[should_panic(expected = "is not a number of cases")]
fn a_detail_limit_that_is_not_a_number_fails_loudly() {
    parse_detail_limit(Some("all"), "PARSER_GOLDEN_DETAIL_LIMIT");
}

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

/// Lines are compared with their terminators, so a carriage return or a
/// missing final newline is named rather than hidden by `str::lines`.
fn first_difference(committed: &str, written: &str) -> Option<String> {
    let mut ours = committed.split_inclusive('\n');
    let mut theirs = written.split_inclusive('\n');
    for number in 1.. {
        let difference = match (ours.next(), theirs.next()) {
            (None, None) => return None,
            (Some(a), Some(b)) if a == b => continue,
            (Some(a), Some(b)) if a.strip_suffix("\r\n") == b.strip_suffix('\n') => format!(
                "line {number} ends in a carriage return before its newline (CRLF); \
                 `--update` writes LF line endings"
            ),
            (Some(a), Some(b)) if Some(a) == b.strip_suffix('\n') => {
                format!("line {number}, the last, lacks the final newline `--update` writes")
            }
            (Some(a), Some(b)) => format!(
                "line {number} differs\n    committed:       {a:?}\n    `--update` writes: {b:?}"
            ),
            (Some(a), None) => format!(
                "line {number} is past the end of the file `--update` writes\n    \
                 committed: {a:?}"
            ),
            (None, Some(b)) => format!(
                "the committed file ends before line {number}\n    \
                 `--update` writes: {b:?}"
            ),
        };
        return Some(difference);
    }
    unreachable!("a line iterator ends")
}

#[test]
fn a_regenerated_file_names_its_first_differing_line_and_its_line_endings() {
    const UPDATE: &str = "cargo run -p a-scoring-crate -- --update";
    let written = "# header\na\tpassing\t\nb\tfailing\tboom\n";
    assert_eq!(not_regenerated("f", written, written, UPDATE), None);
    for (committed, want) in [
        (
            written.replace('\n', "\r\n"),
            "line 1 ends in a carriage return before its newline (CRLF)",
        ),
        (
            "# header\na\tpassing\t\nb\tfailing\tboom\r\n".to_owned(),
            "line 3 ends in a carriage return",
        ),
        (
            "# header\na\tpassing\t\nb\tfailing\tboom".to_owned(),
            "line 3, the last, lacks the final newline",
        ),
        (
            "# header\nb\tfailing\tboom\na\tpassing\t\n".to_owned(),
            "line 2 differs\n    committed:       \"b\\tfailing\\tboom\\n\"\n    \
             `--update` writes: \"a\\tpassing\\t\\n\"",
        ),
        (
            format!("{written}# a stray comment\n"),
            "line 4 is past the end of the file `--update` writes\n    \
             committed: \"# a stray comment\\n\"",
        ),
        (
            "# header\na\tpassing\t\n".to_owned(),
            "the committed file ends before line 3\n    \
             `--update` writes: \"b\\tfailing\\tboom\\n\"",
        ),
        (written.replace("# header", "# Header"), "line 1 differs"),
    ] {
        let failure = not_regenerated("data/engine/cases.txt", &committed, written, UPDATE)
            .unwrap_or_else(|| panic!("{committed:?} must fail"));
        assert!(
            failure.starts_with(
                "data/engine/cases.txt is not the file `--update` writes from this run: "
            ),
            "{failure}"
        );
        assert!(failure.contains(want), "want {want:?} in:\n{failure}");
        assert!(
            failure.ends_with("\n  cargo run -p a-scoring-crate -- --update\n"),
            "{failure}"
        );
    }
}

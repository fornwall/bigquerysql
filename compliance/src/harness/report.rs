use std::collections::BTreeMap;

use crate::harness::outcome::{Evaluation, Reach};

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
    format!(
        "{:<TIER_LABEL$} {:>COUNT$} upstream cases - {:>COUNT$} passing \
         (using {} overrides), {:>COUNT$} failing{divergence_note}, {:>COUNT$} ignored ({} declined)",
        format!("{tier}:"),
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
    let engine = headline("Engine", &counts);
    assert_eq!(
        engine,
        "Engine:   12360 upstream cases -  3767 passing (using 8 overrides),     8 failing (all argued upstream divergences),  8585 ignored (12 declined)",
    );
    for (line, tier) in [
        (headline("Parser", &counts), "Parser"),
        (headline("Analyzer", &counts), "Analyzer"),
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
    let headline = headline("Analyzer", &counts);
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

pub fn group_counts<K: Copy, G: Ord>(
    counts: &BTreeMap<K, usize>,
    group: impl Fn(K) -> G,
) -> BTreeMap<G, Vec<(K, usize)>> {
    let mut groups: BTreeMap<G, Vec<(K, usize)>> = Default::default();
    for (&item, &count) in counts {
        groups.entry(group(item)).or_default().push((item, count));
    }
    groups
}

pub fn group_total<K, G: Ord>(groups: &BTreeMap<G, Vec<(K, usize)>>, group: &G) -> usize {
    groups
        .get(group)
        .map_or(0, |rows| rows.iter().map(|(_, count)| count).sum())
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

/// Counts of the cases that do not pass, grouped by [`Reach`] and then by
/// reason. `ignored` describes the tier's `ignored` rows.
pub fn fail_by_reason<R: Copy>(
    out: &mut String,
    groups: &BTreeMap<Reach, Vec<(R, usize)>>,
    label: impl Fn(R) -> &'static str,
    ignored: &str,
) {
    for (reach, rows) in groups {
        let (status, heading) = match reach {
            Reach::Library => ("FAIL", "for bigquerysql to fix"),
            Reach::Harness => ("FAIL", "blocked on the harness"),
            Reach::Never => ("IGNORED", ignored),
        };
        out.push_str(&format!(
            "  {status} {:>5} {heading}, by reason:\n",
            group_total(groups, reach),
        ));
        count_rows(
            out,
            rows.iter().map(|&(reason, count)| (label(reason), count)),
        );
    }
}

pub fn golden_detail<'a, R: 'a>(
    out: &mut String,
    var: &str,
    matching: impl FnOnce(&str) -> Vec<(String, &'a Evaluation<R>)>,
) {
    let Ok(filter) = std::env::var(var) else {
        return;
    };
    let limit = detail_limit(&format!("{var}_LIMIT"));
    let matching = matching(&filter);
    for (key, evaluation) in matching.iter().take(limit) {
        out.push_str(&format!("\n  {key}\n"));
        out.push_str(&diff_block(&evaluation.expected, &evaluation.actual));
    }
    out.push_str(&format!(
        "\n  {var}={filter:?}: showed {} of {} matching case(s)\n",
        matching.len().min(limit),
        matching.len(),
    ));
}

const MAX_REPORTED: usize = 20;

pub fn detail_limit(var: &str) -> usize {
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

pub fn keys(out: &mut String, items: &[&String], marker: char) {
    some_of(out, items, |out, key| {
        out.push_str(&format!("  {marker} {key}\n"));
    });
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
    let items: Vec<String> = (0..MAX_REPORTED + 3).map(|i| i.to_string()).collect();
    let borrowed: Vec<&String> = items.iter().collect();
    let mut out = String::new();
    keys(&mut out, &borrowed, '+');
    assert_eq!(
        out.lines().filter(|l| l.starts_with("  +")).count(),
        MAX_REPORTED
    );
    assert!(out.ends_with("  … and 3 more.\n"), "{out}");

    let mut out = String::new();
    keys(&mut out, &borrowed[..2], '-');
    assert_eq!(out, "  - 0\n  - 1\n");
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

//! Checks SQL against its recorded outcome, written as text:
//!
//! ```text
//! # Comments and blank lines are skipped.
//! SELECT 1
//! SELECT TRUE IS NULL
//!   tree: $is_null(Literal(Bool(true)) [BOOL]) [BOOL]
//! SELECT safe(label) FROM t
//!   Function not found: safe at [1:8]
//! ```
//!
//! An unindented line is one input, with `⏎` for a line break. The lines indented under it say
//! what becomes of it; a line indented further continues the one above.
//!
//! - An error is its message with its position. Its kind may come first, and must when it is
//!   `Lex` or when an error without a position is not a `BigQueryRestriction`. `…` stands for
//!   any text.
//! - Without an error the input must be accepted. `tree: ` is a line fragment its tree
//!   contains, or its whole tree when that has several lines. Run the tests with
//!   `UPDATE_TREES=1` to rewrite the whole trees and fill in `tree: ?`.
//! - `BigQuery: ` is how BigQuery is known to answer differently: its error, or `accepted`.

use bigquerysql::{AnalysisKind, Error, ErrorKind};

const ACCEPTED: &str = "accepted";

/// Checks the cases in each `<topic>.txt` of `directory`, a path from the repository root.
/// `run_for` gives the check of a topic: it renders the tree of an input it accepts.
#[track_caller]
pub(crate) fn assert_case_files<R: Fn(&str) -> Result<String, Error>>(
    directory: &str,
    run_for: impl Fn(&str) -> R,
) {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(directory).expect("the directory exists") {
        let path = entry.expect("a directory entry").path();
        if path.extension().is_some_and(|extension| extension == "txt") {
            let mut cases = std::fs::read_to_string(&path).expect("a case file is text");
            let topic = path.file_stem().and_then(|stem| stem.to_str());
            let run = run_for(topic.expect("a topic is text"));
            if std::env::var_os("UPDATE_TREES").is_some() {
                cases = with_current_trees(&cases, &run);
                std::fs::write(&path, &cases).expect("a case file is writable");
            }
            found.extend(mismatches(&path.display().to_string(), &cases, run));
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
}

fn with_current_trees(cases: &str, run: impl Fn(&str) -> Result<String, Error>) -> String {
    let mut out = String::new();
    let mut sql = "";
    let mut lines = cases.lines().peekable();
    while let Some(line) = lines.next() {
        if !line.starts_with("  ") {
            sql = line;
        }
        let mut written = format!("{line}\n");
        while let Some(more) = lines.next_if(|more| more.starts_with("   ")) {
            written += &format!("{more}\n");
        }
        let is_whole = written.lines().count() > 1 || line == "  tree: ?";
        if is_whole
            && line.starts_with("  tree: ")
            && let Ok(tree) = run(&sql.replace('⏎', "\n"))
        {
            written = format!("  tree: {}\n", tree.trim_end().replace('\n', "\n  "));
        }
        out += &written;
    }
    out
}

/// Describes each expectation in `cases` that does not hold, after its place in `file`.
pub(crate) fn mismatches(
    file: &str,
    cases: &str,
    run: impl Fn(&str) -> Result<String, Error>,
) -> Vec<String> {
    let mut found = Vec::new();
    let mut lines = (1..)
        .zip(cases.lines())
        .filter(|(_, line)| !line.is_empty() && !line.starts_with('#'))
        .map(|(number, line)| (number, line.replace('⏎', "\n")))
        .peekable();
    while let Some((number, sql)) = lines.next() {
        let mut expectations: Vec<String> = Vec::new();
        while let Some((_, line)) = lines.next_if(|(_, line)| line.starts_with("  ")) {
            match expectations.last_mut() {
                Some(last) if line.starts_with("   ") => *last += &format!("\n{}", &line[2..]),
                _ => expectations.push(line[2..].to_string()),
            }
        }
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&sql)))
            .unwrap_or_else(|_| panic!("{file}:{number}: `{sql}` panicked"));
        let outcome = outcome(&result);
        let tree = result.as_deref().unwrap_or_default();
        let mut mismatch = |what: String| found.push(format!("{file}:{number}: `{sql}`\n{what}"));
        let mut accepted = true;
        for expected in &expectations {
            if let Some(fragment) = expected.strip_prefix("tree: ") {
                if !tree_matches(tree, fragment) {
                    mismatch(format!("  lacks: {fragment}\n  tree: {tree}"));
                }
            } else if let Some(bigquery) = expected.strip_prefix("BigQuery: ") {
                if outcome == bigquery {
                    mismatch("  now agrees with BigQuery".to_string());
                }
            } else {
                accepted = false;
                if !matches(&outcome, expected)
                    && !result
                        .as_ref()
                        .is_err_and(|e| matches(&with_kind(e), expected))
                {
                    mismatch(format!("  expected: {expected}\n  got: {outcome}"));
                }
            }
        }
        if accepted && result.is_err() {
            mismatch(format!("  expected: {ACCEPTED}\n  got: {outcome}"));
        }
    }
    found
}

/// Whether `tree` is `expected` or, if that is one line, contains it up to the end of a word.
fn tree_matches(tree: &str, expected: &str) -> bool {
    let in_word = |c: char| c.is_alphanumeric() || c == '_';
    tree.trim_end() == expected
        || !expected.contains('\n')
            && tree.match_indices(expected).any(|(start, _)| {
                !expected.ends_with(in_word) || !tree[start + expected.len()..].starts_with(in_word)
            })
}

/// Whether `text` is `expected`, in which `…` stands for any text.
fn matches(text: &str, expected: &str) -> bool {
    let Some((start, rest)) = expected.split_once('…') else {
        return text == expected;
    };
    let (middle, end) = rest.rsplit_once('…').unwrap_or(("", rest));
    let inside = text
        .strip_prefix(start)
        .and_then(|text| text.strip_suffix(end));
    let mut parts = middle.split('…');
    inside.is_some_and(|text| {
        parts
            .try_fold(text, |text, part| Some(text.split_once(part)?.1))
            .is_some()
    })
}

/// [`ACCEPTED`], or the error with its kind where a case must name that.
fn outcome<T>(result: &Result<T, Error>) -> String {
    let Err(error) = result else {
        return ACCEPTED.to_string();
    };
    match error.kind() {
        ErrorKind::Analysis(kind)
            if kind != AnalysisKind::BigQueryRestriction && error.span().is_none() =>
        {
            with_kind(error)
        }
        ErrorKind::Lex => with_kind(error),
        _ => error.to_string(),
    }
}

fn with_kind(error: &Error) -> String {
    match error.kind() {
        ErrorKind::Analysis(kind) => format!("{kind:?}: {error}"),
        kind => format!("{kind:?}: {error}"),
    }
}

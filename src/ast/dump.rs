//! Renders a syntax tree as the indented text of
//! [`Visitable::debug_string`](super::visit::Visitable::debug_string).

use super::visit::Node;
use crate::ascii::is_space_char;
use crate::error::Span;
use std::fmt::Write as _;

/// Renders the tree below `root`, one line for each node that has a label.
pub(super) fn render(root: Node, sql: &str, snippets: bool) -> String {
    let mut out = String::new();
    let mut children = Vec::new();
    let mut stack = vec![(root, 0)];
    while let Some((node, mut depth)) = stack.pop() {
        let label = node.label(sql);
        if !label.is_empty() {
            let Span { start, end } = node.span();
            let indent = depth * 2;
            let _ = write!(out, "{:indent$}{label} [{start}-{end}]", "");
            if snippets {
                let _ = write!(out, " [{}]", summary_string(node.span().text(sql)));
            }
            out.push('\n');
            depth += 1;
        }
        node.children(&mut children);
        stack.extend(children.drain(..).rev().map(|child| (child, depth)));
    }
    out
}

const MAX_SNIPPET_CHARS: usize = 30;

const ELLIPSIS: &str = "...";
const ELLIPSIS_LEN: usize = ELLIPSIS.len();

fn summary_string(s: &str) -> String {
    let normalized = normalize_whitespace(s);
    if normalized.chars().count() <= MAX_SNIPPET_CHARS {
        return normalized;
    }

    let min_side = std::cmp::min(
        (MAX_SNIPPET_CHARS - ELLIPSIS_LEN) / 2,
        MAX_SNIPPET_CHARS / 3,
    );

    let (prefix, prefix_len) = prefix_before_ellipsis(&normalized, min_side);
    let suffix = suffix_after_ellipsis(&normalized, min_side, MAX_SNIPPET_CHARS - prefix_len);
    format!("{prefix}{ELLIPSIS}{suffix}")
}

fn is_word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn normalize_whitespace(s: &str) -> String {
    let s = s.trim_matches(is_space_char);
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if !is_space_char(c) {
            out.push(c);
            continue;
        }
        if c == '\r' && chars.peek() == Some(&'\n') {
            chars.next();
        }
        out.push(' ');
    }
    out
}

fn prefix_before_ellipsis(s: &str, min_side: usize) -> (String, usize) {
    let max_prefix = MAX_SNIPPET_CHARS - ELLIPSIS_LEN - min_side;
    let mut prefix = String::new();
    let mut len = 0;
    let mut trailing_spaces = 0;
    let mut in_word = false;
    for c in s.chars() {
        let prev_in_word = in_word;
        in_word = is_word_char(c);
        if len >= min_side && !(prev_in_word && in_word) {
            break;
        }
        prefix.push(c);
        len += 1;
        trailing_spaces = if is_space_char(c) {
            trailing_spaces + 1
        } else {
            0
        };
        if len >= max_prefix {
            break;
        }
    }
    let trimmed = prefix.trim_end_matches(is_space_char);
    (trimmed.to_string(), len - trailing_spaces)
}

fn suffix_after_ellipsis(s: &str, min_side: usize, budget: usize) -> String {
    let max_suffix = budget - ELLIPSIS_LEN;
    let mut rev: Vec<char> = Vec::new();
    let mut len = 0;
    let mut in_word = false;
    for c in s.chars().rev() {
        let prev_in_word = in_word;
        in_word = is_word_char(c);
        if len >= min_side && !(prev_in_word && in_word) {
            break;
        }
        rev.push(c);
        len += 1;
        if len >= max_suffix {
            break;
        }
    }
    let suffix: String = rev.iter().rev().collect();
    suffix.trim_start_matches(is_space_char).to_string()
}

#[cfg(test)]
mod tests {
    use super::summary_string;

    #[test]
    fn a_snippet_is_whitespace_normalized_and_abbreviated_at_a_word_boundary() {
        for (input, want) in [
            ("", ""),
            ("select 1", "select 1"),
            ("  select\n\tx  ", "select  x"),
            ("a\r\nb", "a b"),
            (
                "\"\\\"...\"       as double_double_quote",
                "\"\\\"...\"...double_double_quote",
            ),
            (
                "b\"\"\"\\\"...\"\"\"  as double_double_quote",
                "b\"\"\"\\\"...\"...uble_double_quote",
            ),
        ] {
            assert_eq!(summary_string(input), want, "{input:?}");
        }
        assert_eq!(summary_string(&"a".repeat(30)), "a".repeat(30));
        assert_eq!(
            summary_string(&"a".repeat(31)),
            "aaaaaaaaaaaaaaaaa...aaaaaaaaaa"
        );
    }
}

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
/// How much of either end a shortened snippet keeps at least, however long the words there are.
const MIN_SIDE_CHARS: usize = 10;

/// The text with each line break or other space as a blank, and an ellipsis for the middle of a
/// long one.
fn summary_string(text: &str) -> String {
    let text = text.trim_matches(is_space_char).replace("\r\n", " ");
    let blank_space = |c| if is_space_char(c) { ' ' } else { c };
    let text: Vec<char> = text.chars().map(blank_space).collect();
    if text.len() <= MAX_SNIPPET_CHARS {
        return text.iter().collect();
    }
    let room = MAX_SNIPPET_CHARS - ELLIPSIS.len();
    let prefix = side(text.iter(), room - MIN_SIDE_CHARS);
    let suffix = side(text.iter().rev(), room - prefix.len());
    let prefix: String = prefix.iter().collect();
    let suffix: String = suffix.iter().rev().collect();
    prefix + ELLIPSIS + &suffix
}

/// The first `max` of `chars`, or fewer if a word ends before, without the spaces at the end.
fn side<'a>(chars: impl Iterator<Item = &'a char>, max: usize) -> Vec<char> {
    let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut side: Vec<char> = Vec::new();
    for &c in chars.take(max) {
        let continues_word = is_word(c) && side.last().is_some_and(|&last| is_word(last));
        if side.len() >= MIN_SIDE_CHARS && !continues_word {
            break;
        }
        side.push(c);
    }
    while side.last() == Some(&' ') {
        side.pop();
    }
    side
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

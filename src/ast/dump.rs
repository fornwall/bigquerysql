//! Renders a syntax tree as the indented text of
//! [`Visitable::debug_string`](super::visit::Visitable::debug_string).

use crate::ascii::is_space_char;
use crate::error::Span;
use std::fmt::Write as _;

pub(crate) fn dump_root(node: &dyn Dump, src: &str) -> String {
    dump_with(node, src, true)
}

pub(crate) fn dump_root_without_snippets(node: &dyn Dump, src: &str) -> String {
    dump_with(node, src, false)
}

fn dump_with(node: &dyn Dump, src: &str, snippets: bool) -> String {
    let mut d = Dumper {
        src,
        out: String::new(),
        depth: 0,
        label_only: false,
        snippets,
    };
    node.dump(&mut d);
    d.out
}

macro_rules! affixed_labels {
    (
        $enum:ident, $(#[$m:meta])* $vis:vis fn $name:ident, $prefix:literal, $suffix:literal,
        [$($v:ident),* $(,)?]
    ) => {
        $crate::ast::dump::affixed_labels!(
            $enum, $(#[$m])* $vis fn $name, $prefix, $suffix, [$($v),*], []
        );
    };
    (
        $enum:ident, $(#[$m:meta])* $vis:vis fn $name:ident, $prefix:literal, $suffix:literal,
        [$($v:ident),* $(,)?], [$($ov:ident => $olabel:literal),* $(,)?]
    ) => {
        impl $enum {
            $(#[$m])*
            $vis fn $name(&self) -> &'static str {
                match self {
                    $($enum::$v { .. } => concat!($prefix, stringify!($v), $suffix),)*
                    $($enum::$ov { .. } => $olabel,)*
                }
            }
        }
    };
}

pub(crate) use affixed_labels;

macro_rules! dump_delegating {
    ($ty:ident { $($variant:ident),+ $(,)? }) => {
        impl $crate::ast::dump::Dump for $ty {
            fn dump(&self, d: &mut $crate::ast::dump::Dumper) {
                match self {
                    $($ty::$variant(inner) => $crate::ast::dump::Dump::dump(inner, d),)+
                }
            }
        }
    };
    ($ty:ident { $($variant:ident),+ $(,)? } else |$d:ident| { $($arm:tt)+ }) => {
        impl $crate::ast::dump::Dump for $ty {
            fn dump(&self, $d: &mut $crate::ast::dump::Dumper) {
                match self {
                    $($ty::$variant(inner) => $crate::ast::dump::Dump::dump(inner, $d),)+
                    $($arm)+
                }
            }
        }
    };
}

pub(crate) use dump_delegating;

pub(crate) trait Dump {
    fn dump(&self, d: &mut Dumper);
}

impl<T: Dump + ?Sized> Dump for Box<T> {
    fn dump(&self, d: &mut Dumper) {
        (**self).dump(d);
    }
}

pub(crate) struct Dumper<'a> {
    src: &'a str,
    out: String,
    depth: usize,
    label_only: bool,
    snippets: bool,
}

impl Dumper<'_> {
    pub(crate) fn single_node_label(&self, node: &dyn Dump) -> String {
        let mut d = Dumper {
            src: self.src,
            out: String::new(),
            depth: 0,
            label_only: true,
            snippets: self.snippets,
        };
        node.dump(&mut d);
        d.out
    }

    pub(crate) fn line(&mut self, label: &str, span: Span) {
        if self.label_only {
            if self.out.is_empty() {
                self.out.push_str(label);
            }
            return;
        }
        for _ in 0..self.depth {
            self.out.push_str("  ");
        }
        self.out.push_str(label);
        let _ = if self.snippets {
            let snippet = summary_string(span.text(self.src));
            writeln!(self.out, " [{}-{}] [{}]", span.start, span.end, snippet)
        } else {
            writeln!(self.out, " [{}-{}]", span.start, span.end)
        };
    }

    pub(crate) fn image(&self, span: Span) -> &str {
        span.text(self.src)
    }

    pub(crate) fn child(&mut self, f: impl FnOnce(&mut Self)) {
        if self.label_only {
            return;
        }
        self.depth += 1;
        f(self);
        self.depth -= 1;
    }

    pub(crate) fn list_node<T: Dump>(&mut self, label: &str, span: Span, items: &[T]) {
        self.line(label, span);
        self.children(items);
    }

    pub(crate) fn wrap<T: Dump>(&mut self, label: &str, span: Span, item: &T) {
        self.line(label, span);
        self.child(|d| item.dump(d));
    }

    pub(crate) fn pair<A: Dump, B: Dump>(
        &mut self,
        label: &str,
        span: Span,
        first: &A,
        second: &B,
    ) {
        self.line(label, span);
        self.child(|d| {
            first.dump(d);
            second.dump(d);
        });
    }

    pub(crate) fn children<T: Dump>(&mut self, items: &[T]) {
        self.child(|d| {
            for item in items {
                item.dump(d);
            }
        });
    }

    pub(crate) fn each<T: Dump>(&mut self, items: &[T]) {
        for item in items {
            item.dump(self);
        }
    }

    pub(crate) fn opt<T: Dump>(&mut self, item: Option<&T>) {
        if let Some(item) = item {
            item.dump(self);
        }
    }

    pub(crate) fn spine<T>(
        &mut self,
        root: &T,
        link: impl Fn(&T) -> Option<&T>,
        head: impl Fn(&T, &mut Self),
        tail: impl Fn(&T, &mut Self),
        base: impl FnOnce(&T, &mut Self),
    ) {
        let mut nodes = vec![root];
        let mut last = root;
        while let Some(next) = link(last) {
            nodes.push(next);
            last = next;
        }
        for node in &nodes {
            head(node, self);
            self.depth += 1;
        }
        base(last, self);
        for node in nodes.iter().rev() {
            tail(node, self);
            self.depth -= 1;
        }
    }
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

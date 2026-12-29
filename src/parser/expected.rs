use super::Parser;
use super::cursor::Terminal;
use crate::ascii::is_space_char;
use crate::error::{Error, Span};
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;
use crate::stable_sort;
use std::fmt;

/// Renders one alternative of an `Expected ... but got ...` message: a keyword in upper case,
/// a token's text, or a description such as `end of input` as it is.
fn render_expected(name: &str) -> String {
    let is_keyword = name.bytes().all(|b| b.is_ascii_uppercase());
    if is_keyword {
        format!("keyword {name}")
    } else if name.len() == 1 || matches!(name, "+=" | "-=" | "@@") {
        format!("\"{name}\"")
    } else {
        name.to_string()
    }
}

impl Parser<'_> {
    #[cold]
    pub(super) fn unexpected(&self) -> Error {
        self.special_case_error().unwrap_or_else(|| {
            self.error(
                self.cursor_error_span(),
                format!("Unexpected {}", self.describe_current()),
            )
        })
    }

    fn special_case_error(&self) -> Option<Error> {
        if self.at(kw::OVER) {
            return Some(self.error(self.span(), "OVER keyword must follow a function call"));
        }
        if self.at(kw::EXCEPT) && !self.at_nth(1, TokenKind::LParen) && !self.except_operator_at(0)
        {
            return Some(self.error_unprefixed(
                self.span(),
                r#"EXCEPT must be followed by ALL, DISTINCT, or "(""#,
            ));
        }
        if matches!(self.kind(), TokenKind::ScriptLabelIsReservedKeyword) {
            let raw = self.text(self.span());
            return Some(self.error_unprefixed(
                self.span(),
                format!(
                    "Reserved keyword '{raw}' may not be used as a label name without backticks"
                ),
            ));
        }
        None
    }

    #[cold]
    pub(super) fn expected(&self, want: impl Terminal) -> Error {
        self.expected_one_of(&want.names())
    }

    /// The error for a token other than the `alternatives`, which are rendered as
    /// [`render_expected`] does. Like GoogleSQL, it names at most four tokens and otherwise
    /// only the unexpected one, and leaves out alternatives that would confuse more than they
    /// help or be offered almost everywhere.
    #[cold]
    pub(super) fn expected_one_of(&self, alternatives: &[&'static str]) -> Error {
        const HINT: &str = "@ for hint";
        const MAX_TOKENS: usize = 4;
        let mut names = alternatives.to_vec();
        stable_sort::sort_by(&mut names, Ord::cmp);
        names.dedup();
        // A hint starts with one of three tokens.
        let tokens = names.len() + if names.contains(&HINT) { 2 } else { 0 };
        names.retain(|name| !matches!(*name, "?" | "|>" | "FROM" | "OR"));
        if tokens > MAX_TOKENS || names.is_empty() {
            return self.unexpected();
        }
        self.special_case_error().unwrap_or_else(|| {
            let mut expected: Vec<String> =
                names.iter().map(|name| render_expected(name)).collect();
            stable_sort::sort_by(&mut expected, Ord::cmp);
            self.error(
                self.cursor_error_span(),
                format!(
                    "Expected {} but got {}",
                    expected.join(" or "),
                    self.describe_current()
                ),
            )
        })
    }

    pub(super) fn describe_current(&self) -> String {
        match self.kind() {
            TokenKind::Eof => format!("end of {}", self.mode),
            kind => kind.describe(self.text(self.span())),
        }
    }

    pub(super) fn cursor_error_span(&self) -> Span {
        if !self.at_eof() {
            return self.span();
        }
        let end_of_input = self.span().start;
        let offset = if self.at_first_token() {
            0
        } else {
            self.prev_span().end
        };
        let unread = self
            .src()
            .get(offset..end_of_input)
            .unwrap_or("")
            .trim_start_matches(is_space_char);
        if !["--", "#", "/*"]
            .iter()
            .any(|open| unread.starts_with(open))
        {
            return Span::new(offset, offset);
        }
        let comments = unread.trim_end_matches(is_space_char);
        let offset = if comments.ends_with("*/") {
            end_of_input - (unread.len() - comments.len())
        } else {
            end_of_input
        };
        Span::new(offset, offset)
    }

    pub(super) fn error(&self, span: Span, message: impl fmt::Display) -> Error {
        Error::parse(self.src(), span, message)
    }

    pub(super) fn error_unprefixed(&self, span: Span, message: impl Into<String>) -> Error {
        Error::parse_unprefixed(self.src(), span, message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_names_up_to_four_alternatives_and_leaves_some_out() {
        let sql = "select";
        let p = Parser::new(crate::lexer::lex(sql, 0).0, sql, "statement", 0);
        #[rustfmt::skip]
        let cases: &[(&[&str], Option<&str>)] = &[
            (&["NULL"], Some("keyword NULL")),
            (&["CASCADE", "NO", "RESTRICT", "SET"], Some("keyword CASCADE or keyword NO or keyword RESTRICT or keyword SET")),
            (&["SYSTEM_TIME", "SYSTEM"], Some("SYSTEM_TIME or keyword SYSTEM")),
            (&[")", ","], Some(r#"")" or ",""#)),
            (&[".", "ON"], Some(r#""." or keyword ON"#)),
            (&["+=", "-=", "="], Some(r#""+=" or "-=" or "=""#)),
            (&["@", "@@", "integer literal"], Some(r#""@" or "@@" or integer literal"#)),
            (&["=>", "<=", ">>", "||"], Some("<= or => or >> or ||")),
            (&["integer literal", "string literal"], Some("integer literal or string literal")),
            (&["end of input"], Some("end of input")),
            (&["UNION", "EXCEPT", "UNION", "INTERSECT"], Some("keyword EXCEPT or keyword INTERSECT or keyword UNION")),
            (&["A", "B", "C", "D", "A"], Some("keyword A or keyword B or keyword C or keyword D")),
            (&["A", "B", "C", "D", "E"], None),
            (&["@ for hint", "BY"], Some("@ for hint or keyword BY")),
            (&["@ for hint", "AND", "BY"], None),
            (&["@ for hint", "@ for hint"], Some("@ for hint")),
            (&["?", "|>", "FROM"], None),
            (&["OR", "NULL"], Some("keyword NULL")),
        ];
        for (alternatives, expected) in cases {
            let want = match expected {
                Some(expected) => {
                    format!("Syntax error: Expected {expected} but got keyword SELECT")
                }
                None => "Syntax error: Unexpected keyword SELECT".to_string(),
            };
            assert_eq!(
                p.expected_one_of(alternatives).message(),
                want,
                "{alternatives:?}"
            );
        }
    }
}

use super::Parser;
use crate::ascii::is_space_char;
use crate::ast::{Expr, Statement};
use crate::error::{Error, ErrorKind, Result, Span};
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;
use crate::stable_sort;
use std::fmt::Display;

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
    /// Notes `error` unless there was one before it, and moves to the end of the input.
    #[cold]
    pub(super) fn fail_with(&mut self, error: Error) {
        if self.failure.is_none() {
            let lex_error = self.lex_error.take().filter(|_| self.at_eof());
            self.failure = Some(lex_error.unwrap_or(error));
            self.skip_to_eof();
        }
    }

    /// `parsed`, or the first error on the way to it. Every parse ends here, so that no node of
    /// a production that failed leaves the parser.
    pub(super) fn finish<T>(&mut self, parsed: T) -> Result<T> {
        if self.at_eof()
            && let Some(error) = self.lex_error.take()
        {
            self.fail_with(error);
        }
        self.failure.take().map_or(Ok(parsed), Err)
    }

    /// Fails with a syntax error at `span`.
    #[cold]
    pub(super) fn fail(&mut self, span: Span, message: impl Display) {
        if self.failure.is_none() {
            self.fail_with(self.error(span, message));
        }
    }

    /// Fails with an error at `span` that BigQuery does not call a syntax error.
    #[cold]
    pub(super) fn fail_unprefixed(&mut self, span: Span, message: impl Display) {
        if self.failure.is_none() {
            self.fail_with(self.error_unprefixed(span, message));
        }
    }

    pub(super) fn error(&self, span: Span, message: impl Display) -> Error {
        self.error_unprefixed(span, format_args!("Syntax error: {message}"))
    }

    fn error_unprefixed(&self, span: Span, message: impl Display) -> Error {
        Error::in_source(ErrorKind::Parse, self.src(), span, message.to_string())
    }

    /// Stands in for the expression of a production that failed.
    pub(super) fn no_expr(&self) -> Expr {
        Expr::NullLiteral { span: self.span() }
    }

    /// Stands in for the statement of a production that failed.
    pub(super) fn no_statement(&self) -> Statement {
        self.not_supported("", self.span())
    }

    /// Fails at a token that nothing can start with.
    #[cold]
    pub(super) fn fail_unexpected(&mut self) {
        self.fail_expected(&[]);
    }

    /// Fails at a token other than the `alternatives`, which are rendered as
    /// [`render_expected`] does. Like GoogleSQL, it names at most four tokens and otherwise
    /// only the unexpected one, and leaves out alternatives that would confuse more than they
    /// help or be offered almost everywhere.
    #[cold]
    pub(super) fn fail_expected(&mut self, alternatives: &[&'static str]) {
        const HINT: &str = "@ for hint";
        const MAX_TOKENS: usize = 4;
        if self.failure.is_some() || self.fail_at_special_token() {
            return;
        }
        let mut names = alternatives.to_vec();
        stable_sort::sort_by(&mut names, Ord::cmp);
        names.dedup();
        // A hint starts with one of three tokens.
        let tokens = names.len() + if names.contains(&HINT) { 2 } else { 0 };
        names.retain(|name| !matches!(*name, "?" | "|>" | "FROM" | "OR"));
        let found = self.describe_current();
        let message = if tokens > MAX_TOKENS || names.is_empty() {
            if let Some(closer) = self.closer_of_list_starting_here() {
                return self.require(closer);
            }
            format!("Unexpected {found}")
        } else {
            let mut expected: Vec<String> =
                names.iter().map(|name| render_expected(name)).collect();
            stable_sort::sort_by(&mut expected, Ord::cmp);
            format!("Expected {} but got {found}", expected.join(" or "))
        };
        self.fail(self.cursor_error_span(), message);
    }

    /// Fails at a token after some of the optional `clauses`, each given with whether it was there,
    /// where one of `required` must follow unless a later clause does.
    #[cold]
    pub(super) fn fail_after_clauses(
        &mut self,
        clauses: &[(bool, &'static str)],
        required: &[&'static str],
    ) {
        let last = clauses.iter().rposition(|(is_present, _)| *is_present);
        let later = &clauses[last.map_or(0, |last| last + 1)..];
        let names = later.iter().map(|(_, name)| name).chain(required);
        self.fail_expected(&names.copied().collect::<Vec<_>>());
    }

    /// Fails at a token whose error is the same wherever it is unexpected.
    fn fail_at_special_token(&mut self) -> bool {
        let span = self.span();
        if self.at(kw::OVER) {
            self.fail(span, "OVER keyword must follow a function call");
        } else if self.at(kw::EXCEPT)
            && !self.at_nth(1, TokenKind::LParen)
            && !self.except_operator_at(0)
        {
            let message = r#"EXCEPT must be followed by ALL, DISTINCT, or "(""#;
            self.fail_unprefixed(span, message);
        } else if self.at(TokenKind::ScriptLabelIsReservedKeyword) {
            let label = self.text(span);
            let message = format!(
                "Reserved keyword '{label}' may not be used as a label name without backticks"
            );
            self.fail_unprefixed(span, message);
        }
        self.failure.is_some()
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_names_up_to_four_alternatives_and_leaves_some_out() {
        let sql = "select";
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
            let mut p = Parser::new(crate::lexer::lex(sql, 0), sql, "statement", 0);
            p.fail_expected(alternatives);
            let error = p.finish(()).unwrap_err();
            assert_eq!(error.message(), want, "{alternatives:?}");
        }
    }
}

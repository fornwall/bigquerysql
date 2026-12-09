use super::Parser;
use crate::ascii::AsciiCase as _;
use crate::ascii::is_space_char;
use crate::error::{Error, Span};
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;
use std::borrow::Cow;

/// The most tokens GoogleSQL names in an `Expected ... but got ...` message; with more, it
/// reports only the unexpected token.
const MAX_EXPECTED: usize = 4;

/// One alternative in an `Expected ... but got ...` message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Expectation {
    Keyword(&'static str),
    Token(&'static str),
    EndOfInput,
    Text(&'static str),
    Hint,
}

impl Expectation {
    /// How many of GoogleSQL's tokens this alternative stands for against [`MAX_EXPECTED`]:
    /// `@ for hint` names each of its three hint-opening tokens.
    fn terminal_count(self) -> usize {
        match self {
            Expectation::Hint => 3,
            _ => 1,
        }
    }

    fn render_keyword(kw: &str) -> String {
        let name = kw.to_upper();
        if !name.is_empty() && name.bytes().all(|b| b.is_ascii_uppercase()) {
            format!("keyword {name}")
        } else {
            name
        }
    }

    fn render_token(text: &str) -> String {
        if matches!(text.as_bytes(), [b] if !b.is_ascii_alphabetic())
            || text == "+="
            || text == "-="
            || text == "@@"
        {
            format!("\"{text}\"")
        } else {
            text.to_string()
        }
    }

    fn render(self) -> String {
        match self {
            Expectation::Keyword(kw) => Expectation::render_keyword(kw),
            Expectation::Token(t) => Expectation::render_token(t),
            Expectation::EndOfInput => "end of input".to_string(),
            Expectation::Text(t) => t.to_string(),
            Expectation::Hint => "@ for hint".to_string(),
        }
    }
}

/// Whether GoogleSQL leaves this alternative out of its messages: `?` and `|>` confuse more
/// than they help, and end of input, `FROM` and `OR` would be offered almost everywhere.
fn erased_expectation(rendered: &str) -> bool {
    matches!(
        rendered,
        "\"?\"" | "$end" | "|>" | "keyword FROM" | "keyword OR"
    )
}

impl Parser<'_> {
    pub(super) fn unexpected(&self) -> Error {
        self.special_case_error().unwrap_or_else(|| {
            let mut message = b"Unexpected ".to_vec();
            message.extend_from_slice(&self.desc_bytes());
            self.error_bytes(self.cursor_error_span(), &message)
        })
    }

    fn special_case_error(&self) -> Option<Error> {
        if self.at_keyword(kw!("over")) {
            return Some(self.error(self.span(), "OVER keyword must follow a function call"));
        }
        if self.at_token(&TokenKind::ExceptInUnexpectedContext) {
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

    fn expected(&self, what: &str) -> Error {
        self.special_case_error().unwrap_or_else(|| {
            let mut message = format!("Expected {what} but got ").into_bytes();
            message.extend_from_slice(&self.desc_bytes());
            self.error_bytes(self.cursor_error_span(), &message)
        })
    }

    pub(super) fn expected_one_of(&self, alternatives: &[Expectation]) -> Error {
        match self.expectation_list(alternatives) {
            Some(list) => self.expected(&list),
            None => self.unexpected(),
        }
    }

    pub(super) fn expected_dot_or(&self, next: Expectation) -> Error {
        self.expected_one_of(&[Expectation::Token("."), next])
    }

    fn expectation_list(&self, alternatives: &[Expectation]) -> Option<String> {
        let mut terminals: Vec<Expectation> = Vec::with_capacity(alternatives.len());
        for alternative in alternatives {
            if !terminals.contains(alternative) {
                terminals.push(*alternative);
            }
        }
        if terminals.iter().map(|e| e.terminal_count()).sum::<usize>() > MAX_EXPECTED {
            return None;
        }
        let mut rendered: Vec<String> = terminals
            .iter()
            .copied()
            .map(Expectation::render)
            .filter(|e| !erased_expectation(e))
            .collect();
        rendered.sort_unstable();
        rendered.dedup();
        if rendered.is_empty() {
            return None;
        }
        Some(rendered.join(" or "))
    }

    pub(super) fn desc_bytes(&self) -> Cow<'static, [u8]> {
        match self.kind() {
            TokenKind::Eof => format!("end of {}", self.mode).into_bytes().into(),
            kind => kind.describe_bytes(self.text(self.span())),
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
        let tail = self
            .src()
            .get(offset..end_of_input)
            .unwrap_or("")
            .trim_start_matches(is_space_char);
        if !["--", "#", "/*"].iter().any(|open| tail.starts_with(open)) {
            return Span::new(offset, offset);
        }
        let stripped = tail.trim_end_matches(is_space_char);
        let offset = if stripped.ends_with("*/") {
            end_of_input - (tail.len() - stripped.len())
        } else {
            end_of_input
        };
        Span::new(offset, offset)
    }

    pub(super) fn error(&self, span: Span, message: impl Into<String>) -> Error {
        Error::parse(self.src(), span, message)
    }

    fn error_bytes(&self, span: Span, message: &[u8]) -> Error {
        Error::parse(self.src(), span, String::from_utf8_lossy(message))
    }

    pub(super) fn error_unprefixed(&self, span: Span, message: impl Into<String>) -> Error {
        Error::parse_unprefixed(self.src(), span, message)
    }

    pub(super) fn expected_token(&self, want: &TokenKind) -> Error {
        self.expected_one_of(want.symbol().map(Expectation::Token).as_slice())
    }

    pub(super) fn expected_kw(&self, kw: &str) -> Error {
        let rendered = Expectation::render_keyword(kw);
        if erased_expectation(&rendered) {
            return self.unexpected();
        }
        self.expected(&rendered)
    }
}

#[cfg(test)]
mod expectation_tests {
    use super::Expectation::{EndOfInput, Hint, Keyword, Text, Token};
    use super::*;
    use crate::dialect::ErrorExt as _;

    fn parser(sql: &'static str) -> Parser<'static> {
        let tokens = crate::lexer::lex(sql).expect("lexes");
        Parser::new(tokens, sql, "statement", 0)
    }

    #[test]
    fn static_token_descriptions_remain_borrowed() {
        for sql in [",", "|>", "+=", "EXCEPT ALL SELECT 1"] {
            let p = parser(sql);
            let description = p.desc_bytes();
            assert!(matches!(description, Cow::Borrowed(_)), "{sql:?}");
            assert_eq!(description, p.kind().describe(sql).as_bytes());
        }
    }

    const FOUR: &str = "keyword A or keyword B or keyword C or keyword D";
    #[rustfmt::skip]
    const FIVE: &[Expectation] = &[Keyword("a"), Keyword("b"), Keyword("c"), Keyword("d"), Keyword("e")];
    #[rustfmt::skip]
    const ERASED: &[Expectation] = &[Token("?"), Token("|>"), Keyword("from"), Keyword("or"), Text("$end")];

    #[rustfmt::skip]
    const CASES: &[(&[Expectation], Option<&str>)] = &[
        (&[Keyword("null")], Some("keyword NULL")),
        (&[Keyword("")], Some("")),
        (&[Keyword("cascade"), Keyword("no"), Keyword("restrict"), Keyword("set")], Some("keyword CASCADE or keyword NO or keyword RESTRICT or keyword SET")),
        (&[Keyword("system_time"), Keyword("system")], Some("SYSTEM_TIME or keyword SYSTEM")),
        (&[Token(")"), Token(",")], Some(r#"")" or ",""#)),
        (&[Token("."), Keyword("on")], Some(r#""." or keyword ON"#)),
        (&[Token("+="), Token("-="), Token("=")], Some(r#""+=" or "-=" or "=""#)),
        (&[Text("integer literal")], Some("integer literal")),
        (&[Text("integer literal"), Text("string literal")], Some("integer literal or string literal")),
        (&[EndOfInput], Some("end of input")),
        (&[Keyword("union"), Keyword("except"), Keyword("union"), Keyword("intersect")], Some("keyword EXCEPT or keyword INTERSECT or keyword UNION")),
        (&[Keyword("a"), Keyword("b"), Keyword("c"), Keyword("d")], Some(FOUR)),
        (&[Keyword("a"), Keyword("b"), Keyword("c"), Keyword("d"), Keyword("a")], Some(FOUR)),
        (FIVE, None),
        (&[Hint, Keyword("by")], Some("@ for hint or keyword BY")),
        (&[Hint, Keyword("and"), Keyword("by")], None),
        (&[Hint, Hint], Some("@ for hint")),
    ];

    #[test]
    fn each_rendering_rule_reaches_the_message_it_should() {
        let p = parser("select");
        for (alternatives, expected) in CASES {
            assert_eq!(
                p.expectation_list(alternatives).as_deref(),
                *expected,
                "rendering {alternatives:?}"
            );
        }
    }

    #[test]
    fn a_list_too_long_to_render_falls_back_to_the_unexpected_message() {
        let p = parser("select");
        assert_eq!(
            p.expected_one_of(FIVE).upstream_string(),
            p.unexpected().upstream_string()
        );
    }

    #[test]
    fn the_erased_expectations_never_reach_a_message() {
        let p = parser("select");
        for &erased in ERASED {
            assert_eq!(
                p.expectation_list(&[erased, Keyword("select")]).as_deref(),
                Some("keyword SELECT"),
                "{erased:?} should have been erased"
            );
            assert_eq!(p.expectation_list(&[erased]), None);
        }
    }

    #[test]
    fn render_token_quotes_only_what_upstream_quotes() {
        for one in ["(", ")", ",", ";", "=", "<", ">", "[", "]", "{", "}", "-"] {
            assert_eq!(Expectation::render_token(one), format!("\"{one}\""));
        }
        for many in ["->", "=>", "!=", "<>", "<=", ">=", "<<", ">>", "||", "|>"] {
            assert_eq!(Expectation::render_token(many), many);
        }
        for named in ["+=", "-=", "@@"] {
            assert_eq!(Expectation::render_token(named), format!("\"{named}\""));
        }
        assert_eq!(Expectation::render_token("a"), "a");
        assert_eq!(Expectation::render_keyword("A"), "keyword A");
    }
}

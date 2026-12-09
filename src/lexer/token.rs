use crate::ascii::AsciiCase as _;
use crate::error::Span;
use crate::lexer::keyword::KeywordId;
use std::borrow::Cow;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Token {
    pub kind: TokenKind,
    pub span: Span,
}

macro_rules! punctuation_tokens {
    ($($variant:ident => $symbol:literal,)+) => {
        #[derive(Debug, Clone, PartialEq)]
        pub(crate) enum TokenKind {
            /// A keyword BigQuery reserves.
            Keyword(KeywordId),
            Identifier {
                /// The unescaped name of a quoted identifier; `None` when the source
                /// text is the name.
                text: Option<String>,
                quoted: bool,
                /// The non-reserved keyword an unquoted identifier spells, unless it
                /// follows a path's `.`.
                keyword: Option<KeywordId>,
            },
            IntLiteral,
            FloatLiteral {
                leading_dot: bool,
                trailing_dot: bool,
            },
            StringLiteral {
                value: String,
            },
            BytesLiteral {
                value: Vec<u8>,
            },
            /// `$name`, `$$name` or `$123`.
            MacroToken,
            /// `EXCEPT` followed by `ALL`, `DISTINCT` or a hint: a set operation.
            ExceptInSetOp,
            /// `EXCEPT` followed by anything but `(`, `ALL`, `DISTINCT` or a hint.
            ExceptInUnexpectedContext,
            /// A word followed by `:` and a loop or block keyword at the start of a script
            /// statement; holds the name as [`TokenKind::Identifier`]'s `text` does.
            ScriptLabel(Option<String>),
            /// A reserved keyword where a script label would be.
            ScriptLabelIsReservedKeyword,
            /// A word directly after a number with no space between, as in `1d`.
            AttachedAlias,
            Eof,
            $($variant,)+
        }

        impl TokenKind {
            pub(crate) fn describe(&self, source: &str) -> Cow<'static, str> {
                match self {
                    TokenKind::Identifier { quoted: true, .. } => {
                        format!("identifier {source}").into()
                    }
                    TokenKind::Keyword(kw)
                    | TokenKind::Identifier {
                        keyword: Some(kw), ..
                    } => format!("keyword {}", kw.as_str().to_upper()).into(),
                    TokenKind::Identifier { text, .. } => {
                        format!("identifier \"{}\"", text.as_deref().unwrap_or(source)).into()
                    }
                    TokenKind::IntLiteral => format!("integer literal \"{source}\"").into(),
                    TokenKind::FloatLiteral { .. } => {
                        format!("floating point literal \"{source}\"").into()
                    }
                    TokenKind::StringLiteral { .. } | TokenKind::BytesLiteral { .. } => {
                        String::from_utf8_lossy(&self.literal_description(source))
                            .into_owned()
                            .into()
                    }
                    TokenKind::MacroToken
                    | TokenKind::ScriptLabel(_)
                    | TokenKind::ScriptLabelIsReservedKeyword
                    | TokenKind::AttachedAlias => format!("\"{source}\"").into(),
                    TokenKind::ExceptInSetOp | TokenKind::ExceptInUnexpectedContext => {
                        "keyword EXCEPT".into()
                    }
                    TokenKind::Eof => "end of input".into(),
                    $(TokenKind::$variant => concat!("\"", $symbol, "\"").into(),)+
                }
            }

            pub(crate) fn symbol(&self) -> Option<&'static str> {
                match self {
                    $(TokenKind::$variant => Some($symbol),)+
                    _ => None,
                }
            }
        }
    };
}

const MAX_ERROR_LITERAL_LENGTH: usize = 50;

#[rustfmt::skip]
punctuation_tokens! {
    Comma => ",", Dot => ".", Semicolon => ";", Colon => ":", Backslash => "\\",
    DoubleColon => "::", SafeDoubleColon => "?::",
    LParen => "(", RParen => ")", LBracket => "[", RBracket => "]",
    LBrace => "{", RBrace => "}",
    Star => "*", DoubleStar => "**", UpdateManyStar => "*", Plus => "+", Minus => "-",
    Slash => "/", Percent => "%", PlusEq => "+=", MinusEq => "-=",
    Eq => "=", NotEq => "!=", NotEqAngle => "<>", Excl => "!",
    Lt => "<", LtEq => "<=", Gt => ">", GtEq => ">=", Shl => "<<", Shr => ">>",
    Amp => "&", Pipe => "|", Caret => "^", Tilde => "~", ConcatOp => "||",
    FatArrow => "=>", Arrow => "->", PipeOperator => "|>",
    NamedParameter => "@", AtSign => "@", SystemVariable => "@@", DoubleAt => "@@",
    PositionalParameter => "?", Dollar => "$",
}

impl TokenKind {
    /// Whether this token is the keyword `kw` written as a bare word. A keyword BigQuery
    /// reserves lexes as [`TokenKind::Keyword`], any other as an unquoted identifier.
    pub(crate) fn is_keyword(&self, kw: KeywordId) -> bool {
        self.keyword() == Some(kw)
    }

    /// The keyword this token is written as a bare word, as [`TokenKind::is_keyword`] reads it.
    pub(crate) fn keyword(&self) -> Option<KeywordId> {
        match self {
            TokenKind::Keyword(k)
            | TokenKind::Identifier {
                keyword: Some(k), ..
            } => Some(*k),
            _ => None,
        }
    }

    pub(crate) fn describe_bytes(&self, source: &str) -> Cow<'static, [u8]> {
        match self {
            TokenKind::BytesLiteral { .. } => self.literal_description(source).into(),
            _ => match self.describe(source) {
                Cow::Borrowed(description) => Cow::Borrowed(description.as_bytes()),
                Cow::Owned(description) => Cow::Owned(description.into_bytes()),
            },
        }
    }

    fn literal_description(&self, source: &str) -> Vec<u8> {
        let (noun, keep_chars_whole) = match self {
            TokenKind::BytesLiteral { .. } => ("bytes literal ", false),
            _ => ("string literal ", true),
        };
        [noun.as_bytes(), &shorten_literal(source, keep_chars_whole)].concat()
    }
}

fn literal_excerpt(literal: &str) -> String {
    let mut excerpt = String::with_capacity(literal.len().min(MAX_ERROR_LITERAL_LENGTH + 4));
    for ch in literal.chars() {
        match ch {
            '\r' => excerpt.push_str("\\r"),
            '\n' => excerpt.push_str("\\n"),
            _ => excerpt.push(ch),
        }
        if excerpt.len() >= MAX_ERROR_LITERAL_LENGTH + 4 {
            break;
        }
    }
    excerpt
}

fn end_quote_count(literal: &str) -> usize {
    let quoted = literal.trim_start_matches(['b', 'B', 'r', 'R']);
    if quoted.starts_with("\"\"\"") || quoted.starts_with("'''") {
        3
    } else {
        1
    }
}

fn shorten_literal(literal: &str, keep_chars_whole: bool) -> Vec<u8> {
    let mut excerpt = literal_excerpt(literal).into_bytes();
    if excerpt.len() >= MAX_ERROR_LITERAL_LENGTH + 4 {
        let num_end_quotes = end_quote_count(literal);
        let mut end = MAX_ERROR_LITERAL_LENGTH - num_end_quotes;
        while keep_chars_whole && excerpt[end] & 0xC0 == 0x80 {
            end -= 1;
        }
        excerpt.truncate(end);
        excerpt.extend_from_slice(b"...");
        excerpt.extend_from_slice(&literal.as_bytes()[literal.len() - num_end_quotes..]);
    }
    excerpt
}

#[cfg(test)]
mod tests {
    use super::{MAX_ERROR_LITERAL_LENGTH, TokenKind, literal_excerpt, shorten_literal};
    use crate::lexer::keyword::kw;

    fn ident(
        name: &str,
        quoted: bool,
        keyword: Option<crate::lexer::keyword::KeywordId>,
    ) -> TokenKind {
        TokenKind::Identifier {
            text: Some(name.into()),
            quoted,
            keyword,
        }
    }

    fn string(raw: &str) -> TokenKind {
        TokenKind::StringLiteral { value: raw.into() }
    }

    fn bytes(raw: &str) -> TokenKind {
        TokenKind::BytesLiteral { value: raw.into() }
    }

    #[test]
    fn every_token_kind_has_upstream_s_description() {
        #[rustfmt::skip]
        let cases: &[(TokenKind, &str)] = &[
            (TokenKind::Keyword(kw!("select")), "keyword SELECT"),
            (ident("options", false, Some(kw!("options"))), "keyword OPTIONS"),
            (ident("x", false, None), "identifier \"x\""), (ident("x", true, None), "identifier `x`"),
            (ident("a`b", true, None), "identifier `a\\`b`"), (ident("A", true, None), "identifier `\\x41`"),
            (TokenKind::IntLiteral, "integer literal \"0x1\""),
            (TokenKind::FloatLiteral { leading_dot: false, trailing_dot: false }, "floating point literal \"1.5\""),
            (string("'a'"), "string literal 'a'"), (bytes("b\"a\""), "bytes literal b\"a\""),
            (string("'a\nb'"), "string literal 'a\\nb'"), (bytes("b'a\r\nb'"), "bytes literal b'a\\r\\nb'"),
            (TokenKind::NamedParameter, "\"@\""),
            (TokenKind::SystemVariable, "\"@@\""), (TokenKind::PositionalParameter, "\"?\""),
            (TokenKind::AtSign, "\"@\""), (TokenKind::DoubleAt, "\"@@\""), (TokenKind::Comma, "\",\""),
            (TokenKind::Dot, "\".\""), (TokenKind::LParen, "\"(\""), (TokenKind::RParen, "\")\""),
            (TokenKind::LBracket, "\"[\""), (TokenKind::RBracket, "\"]\""), (TokenKind::LBrace, "\"{\""),
            (TokenKind::RBrace, "\"}\""), (TokenKind::Semicolon, "\";\""), (TokenKind::Star, "\"*\""),
            (TokenKind::DoubleStar, "\"**\""), (TokenKind::UpdateManyStar, "\"*\""),
            (TokenKind::Plus, "\"+\""), (TokenKind::Minus, "\"-\""), (TokenKind::Slash, "\"/\""),
            (TokenKind::Percent, "\"%\""), (TokenKind::Eq, "\"=\""), (TokenKind::NotEq, "\"!=\""),
            (TokenKind::NotEqAngle, "\"<>\""), (TokenKind::Lt, "\"<\""), (TokenKind::LtEq, "\"<=\""),
            (TokenKind::Gt, "\">\""), (TokenKind::GtEq, "\">=\""), (TokenKind::Amp, "\"&\""),
            (TokenKind::Pipe, "\"|\""), (TokenKind::Caret, "\"^\""), (TokenKind::Dollar, "\"$\""),
            (TokenKind::MacroToken, "\"$foo\""), (TokenKind::Tilde, "\"~\""),
            (TokenKind::Shl, "\"<<\""), (TokenKind::Shr, "\">>\""), (TokenKind::ConcatOp, "\"||\""),
            (TokenKind::FatArrow, "\"=>\""), (TokenKind::Arrow, "\"->\""),
            (TokenKind::PipeOperator, "\"|>\""), (TokenKind::Colon, "\":\""), (TokenKind::Excl, "\"!\""),
            (TokenKind::Backslash, "\"\\\""), (TokenKind::ExceptInSetOp, "keyword EXCEPT"),
            (TokenKind::ExceptInUnexpectedContext, "keyword EXCEPT"),
            (TokenKind::ScriptLabel(Some("lbl".into())), "\"lbl\""),
            (TokenKind::ScriptLabel(Some("a b".into())), "\"`a b`\""),
            (TokenKind::ScriptLabelIsReservedKeyword, "\"SELECT\""), (TokenKind::AttachedAlias, "\"abc\""),
            (TokenKind::PlusEq, "\"+=\""), (TokenKind::MinusEq, "\"-=\""), (TokenKind::Eof, "end of input"),
            (TokenKind::DoubleColon, "\"::\""), (TokenKind::SafeDoubleColon, "\"?::\""),
        ];
        for (kind, want) in cases {
            let source = match kind {
                TokenKind::Identifier { quoted: true, .. } => {
                    want.strip_prefix("identifier ").unwrap_or(want)
                }
                TokenKind::Identifier { text, .. } => text.as_deref().unwrap_or(""),
                TokenKind::IntLiteral => "0x1",
                TokenKind::FloatLiteral { .. } => "1.5",
                TokenKind::StringLiteral { value } => value,
                TokenKind::BytesLiteral { value } => std::str::from_utf8(value).unwrap(),
                TokenKind::MacroToken
                | TokenKind::ScriptLabel(_)
                | TokenKind::ScriptLabelIsReservedKeyword
                | TokenKind::AttachedAlias => want.trim_matches('"'),
                _ => "",
            };
            assert_eq!(kind.describe(source), *want, "describe({kind:?})");
        }
        let covered: std::collections::HashSet<_> = cases
            .iter()
            .map(|(kind, _)| std::mem::discriminant(kind))
            .collect();
        assert_eq!(
            covered.len(),
            59,
            "a new TokenKind variant needs a row of its own here"
        );
    }

    #[test]
    fn literal_excerpts_escape_both_line_break_spellings() {
        for (input, want) in [
            ("a\nb", "a\\nb"),
            ("a\rb", "a\\rb"),
            ("a\r\nb", "a\\r\\nb"),
            ("plain", "plain"),
        ] {
            assert_eq!(literal_excerpt(input), want, "{input:?}");
        }
    }

    #[test]
    fn literal_excerpt_length_and_capacity_are_bounded() {
        for content in ["a", "\r\n", "é", "😀"] {
            let input = content.repeat(1 << 20);
            let excerpt = literal_excerpt(&input);
            assert!(excerpt.len() <= MAX_ERROR_LITERAL_LENGTH + 7);
            assert!(excerpt.capacity() <= 2 * (MAX_ERROR_LITERAL_LENGTH + 4));
        }
    }

    #[test]
    fn literal_shortening_counts_escaped_newlines_before_the_cutoff() {
        for (literal, expected) in [
            (
                format!("'{}'", "\n".repeat(25)),
                format!("'{}'", "\\n".repeat(25)),
            ),
            (
                format!("'{}'", "\n".repeat(26)),
                format!("'{}...'", "\\n".repeat(24)),
            ),
            (
                format!("r'''{}'''", "\r\n".repeat(20)),
                format!("r'''{}\\r\\...'''", "\\r\\n".repeat(10)),
            ),
        ] {
            assert_eq!(
                shorten_literal(&literal, true),
                expected.as_bytes(),
                "{literal:?}"
            );
        }
        assert_eq!(
            shorten_literal(&format!("Br\"\"\"{}\"\"\"", "\r\n".repeat(20)), false),
            format!("Br\"\"\"{}\\r...\"\"\"", "\\r\\n".repeat(10)).into_bytes(),
        );
    }

    #[test]
    fn over_long_literals_are_shortened_exactly_where_upstream_shortens_them() {
        let a = |n: usize| "a".repeat(n);

        for (literal, want) in [
            (format!("'{}'", a(60)), format!("'{}...'", a(48))),
            (format!("'''{}'''", a(60)), format!("'''{}...'''", a(44))),
            (format!("'{}'", a(52)), format!("'{}...'", a(48))),
            (
                format!("'{}'", "é".repeat(26)),
                format!("'{}...'", "é".repeat(24)),
            ),
        ] {
            assert_eq!(
                shorten_literal(&literal, true),
                want.as_bytes(),
                "{literal}"
            );
        }
        for (literal, want) in [
            (format!("b'{}'", a(60)), format!("b'{}...'", a(47))),
            (format!("b'''{}'''", a(60)), format!("b'''{}...'''", a(43))),
        ] {
            assert_eq!(
                shorten_literal(&literal, false),
                want.as_bytes(),
                "{literal}"
            );
        }
        for prefix in ["", "r", "R"] {
            let literal = format!("{prefix}'''{}'''", a(60));
            assert!(
                shorten_literal(&literal, true).ends_with(b"...'''"),
                "{literal} was shortened as if single-quoted",
            );
        }
        for prefix in ["b", "B", "rb", "RB", "br", "Br", "bR"] {
            let literal = format!("{prefix}\"\"\"{}\"\"\"", a(60));
            assert!(
                shorten_literal(&literal, false).ends_with(b"...\"\"\""),
                "{literal} was shortened as if single-quoted",
            );
        }

        assert_eq!(format!("'{}'", a(48)).len(), MAX_ERROR_LITERAL_LENGTH);
        assert_eq!(format!("b'{}'", a(47)).len(), MAX_ERROR_LITERAL_LENGTH);
        for n in 48..=51 {
            let literal = format!("'{}'", a(n));
            assert_eq!(
                shorten_literal(&literal, true),
                literal.as_bytes(),
                "{n} a's"
            );
        }
        let fifty_bytes = format!("b'{}'", a(47));
        assert_eq!(shorten_literal(&fifty_bytes, false), fifty_bytes.as_bytes());
    }

    #[test]
    fn string_shortening_walks_back_but_bytes_shortening_does_not() {
        let straddling = format!("'a{}'", "€".repeat(20));
        assert_eq!(
            shorten_literal(&straddling, true),
            format!("'a{}...'", "€".repeat(15)).as_bytes(),
        );

        let wide_bytes = format!("b'{}'", "é".repeat(26));
        let mut expected = format!("b'{}", "é".repeat(23)).into_bytes();
        expected.push(0xc3);
        expected.extend_from_slice(b"...'");
        let shortened = shorten_literal(&wide_bytes, false);
        assert_eq!(shortened, expected);
        assert!(std::str::from_utf8(&shortened).is_err());

        let kind = bytes(&wide_bytes);
        assert_eq!(
            kind.describe(&wide_bytes),
            format!("bytes literal b'{}\u{fffd}...'", "é".repeat(23)),
        );
        let mut expected_description = b"bytes literal ".to_vec();
        expected_description.extend_from_slice(&expected);
        assert_eq!(kind.describe_bytes(&wide_bytes), expected_description);
    }
}

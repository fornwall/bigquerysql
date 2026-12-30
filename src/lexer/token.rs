use crate::error::Span;
use crate::lexer::keyword::Keyword;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Token {
    pub kind: TokenKind,
    pub span: Span,
}

macro_rules! punctuation_tokens {
    ($($variant:ident => $symbol:literal,)+) => {
        // A tag of its own puts the keyword of both kinds of word in one place, for the many tests
        // of `keyword()`.
        #[derive(Debug, Clone, Copy, PartialEq)]
        #[repr(u8)]
        pub(crate) enum TokenKind {
            /// A keyword BigQuery reserves.
            Keyword(Keyword),
            Identifier {
                quoted: bool,
                /// The non-reserved keyword an unquoted identifier spells, unless it
                /// follows a path's `.`.
                keyword: Option<Keyword>,
            },
            IntLiteral,
            FloatLiteral,
            StringLiteral,
            BytesLiteral,
            /// `$name`, `$$name` or `$123`.
            MacroToken,
            /// A word followed by `:` and a loop or block keyword at the start of a script
            /// statement.
            ScriptLabel,
            /// A reserved keyword where a script label would be.
            ScriptLabelIsReservedKeyword,
            /// A word directly after a number with no space between, as in `1d`, and the
            /// keyword it spells.
            AttachedAlias(Option<Keyword>),
            Eof,
            $($variant,)+
        }

        impl TokenKind {
            /// The text of a punctuation token.
            pub(crate) fn symbol(self) -> Option<&'static str> {
                match self {
                    $(TokenKind::$variant => Some($symbol),)+
                    _ => None,
                }
            }
        }
    };
}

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
    /// The token, whose text is `source`, as messages name it.
    pub(crate) fn describe(self, source: &str) -> String {
        match self {
            TokenKind::Keyword(keyword)
            | TokenKind::Identifier {
                keyword: Some(keyword),
                ..
            } => format!("keyword {}", keyword.as_str()),
            TokenKind::Identifier { quoted: true, .. } => format!("identifier {source}"),
            TokenKind::Identifier { .. } => format!("identifier \"{source}\""),
            TokenKind::IntLiteral => format!("integer literal \"{source}\""),
            TokenKind::FloatLiteral => format!("floating point literal \"{source}\""),
            TokenKind::StringLiteral => format!("string literal {}", shorten_literal(source, true)),
            TokenKind::BytesLiteral => format!("bytes literal {}", shorten_literal(source, false)),
            _ => format!("\"{}\"", self.symbol().unwrap_or(source)),
        }
    }

    /// The kind of an unquoted word that spells `keyword`.
    pub(crate) fn word(keyword: Option<Keyword>) -> TokenKind {
        match keyword {
            Some(keyword) if keyword.is_reserved() => TokenKind::Keyword(keyword),
            keyword => TokenKind::Identifier {
                quoted: false,
                keyword,
            },
        }
    }

    /// The keyword this token is, reserved or not: a word in backquotes or after a path's
    /// `.` is none.
    pub(crate) fn keyword(self) -> Option<Keyword> {
        match self {
            TokenKind::Keyword(keyword) => Some(keyword),
            TokenKind::Identifier { keyword, .. } => keyword,
            _ => None,
        }
    }
}

/// The literal `source` on one line and at most about 50 bytes long, as messages quote it.
/// GoogleSQL may cut a bytes literal in the middle of a character.
fn shorten_literal(source: &str, keep_chars_whole: bool) -> String {
    const MAX_LEN: usize = 50;
    const MAX_UNCUT_LEN: usize = MAX_LEN + 3;
    let start: String = source.chars().take(MAX_UNCUT_LEN + 1).collect();
    let line = start.replace('\r', "\\r").replace('\n', "\\n");
    if line.len() <= MAX_UNCUT_LEN {
        return line;
    }
    let triple = source.ends_with("'''") || source.ends_with("\"\"\"");
    let quote = &source[source.len() - if triple { 3 } else { 1 }..];
    let mut end = MAX_LEN - quote.len();
    while keep_chars_whole && !line.is_char_boundary(end) {
        end -= 1;
    }
    let kept = String::from_utf8_lossy(&line.as_bytes()[..end]);
    format!("{kept}...{quote}")
}

#[cfg(test)]
mod tests {
    use super::{TokenKind, shorten_literal};
    use crate::lexer::keyword::{Keyword, kw};

    fn ident(quoted: bool, keyword: Option<Keyword>) -> TokenKind {
        TokenKind::Identifier { quoted, keyword }
    }

    #[test]
    fn every_token_kind_has_upstream_s_description() {
        #[rustfmt::skip]
        let cases: &[(TokenKind, &str, &str)] = &[
            (TokenKind::Keyword(kw::SELECT), "Select", "keyword SELECT"),
            (TokenKind::Keyword(kw::EXCEPT), "except", "keyword EXCEPT"),
            (ident(false, Some(kw::OPTIONS)), "options", "keyword OPTIONS"),
            (ident(false, None), "x", "identifier \"x\""), (ident(true, None), "`x`", "identifier `x`"),
            (ident(true, None), "`a\\`b`", "identifier `a\\`b`"), (ident(true, None), "`\\x41`", "identifier `\\x41`"),
            (TokenKind::IntLiteral, "0x1", "integer literal \"0x1\""),
            (TokenKind::FloatLiteral, "1.5", "floating point literal \"1.5\""),
            (TokenKind::StringLiteral, "'a'", "string literal 'a'"),
            (TokenKind::StringLiteral, "'a\nb'", "string literal 'a\\nb'"),
            (TokenKind::BytesLiteral, "b\"a\"", "bytes literal b\"a\""),
            (TokenKind::BytesLiteral, "b'a\r\nb'", "bytes literal b'a\\r\\nb'"),
            (TokenKind::MacroToken, "$foo", "\"$foo\""),
            (TokenKind::ScriptLabel, "lbl", "\"lbl\""), (TokenKind::ScriptLabel, "`a b`", "\"`a b`\""),
            (TokenKind::ScriptLabelIsReservedKeyword, "SELECT", "\"SELECT\""),
            (TokenKind::AttachedAlias(None), "abc", "\"abc\""),
            (TokenKind::NamedParameter, "@p", "\"@\""), (TokenKind::SystemVariable, "@@p", "\"@@\""),
            (TokenKind::UpdateManyStar, "*", "\"*\""), (TokenKind::PipeOperator, "|>", "\"|>\""),
            (TokenKind::Backslash, "\\", "\"\\\""),
        ];
        for (kind, source, want) in cases {
            assert_eq!(kind.describe(source), *want, "{kind:?}");
        }
    }

    #[test]
    fn over_long_literals_are_shortened_exactly_where_upstream_shortens_them() {
        let quoted = |prefix: &str, quote: &str, content: &str, count: usize| {
            format!("{prefix}{quote}{}{quote}", content.repeat(count))
        };
        let shortened = |prefix: &str, quote: &str, content: &str, count: usize| {
            format!("{prefix}{quote}{}...{quote}", content.repeat(count))
        };
        #[rustfmt::skip]
        let cases = [
            (quoted("", "'", "a", 51), true, quoted("", "'", "a", 51)),
            (quoted("", "'", "a", 52), true, shortened("", "'", "a", 48)),
            (quoted("", "'''", "a", 60), true, shortened("", "'''", "a", 44)),
            (quoted("R", "'''", "a", 60), true, shortened("R", "'''", "a", 43)),
            (quoted("", "'", "é", 26), true, shortened("", "'", "é", 24)),
            (quoted("", "'", "\n", 25), true, quoted("", "'", "\\n", 25)),
            (quoted("", "'", "\n", 26), true, shortened("", "'", "\\n", 24)),
            (quoted("r", "'''", "\r\n", 20), true, format!("r'''{}\\r\\...'''", "\\r\\n".repeat(10))),
            (quoted("'a", "", "€", 20) + "'", true, shortened("'a", "", "€", 15) + "'"),
            (quoted("b", "'", "a", 47), false, quoted("b", "'", "a", 47)),
            (quoted("b", "'", "a", 60), false, shortened("b", "'", "a", 47)),
            (quoted("b", "'''", "a", 60), false, shortened("b", "'''", "a", 43)),
            (quoted("bR", r#"""""#, "a", 60), false, shortened("bR", r#"""""#, "a", 42)),
            (quoted("Br", r#"""""#, "\r\n", 20), false, format!(r#"Br"""{}\r...""""#, r"\r\n".repeat(10))),
            (quoted("b", "'", "é", 26), false, format!("b'{}\u{fffd}...'", "é".repeat(23))),
        ];
        for (source, keep_chars_whole, want) in cases {
            assert_eq!(shorten_literal(&source, keep_chars_whole), want, "{source}");
        }
    }
}

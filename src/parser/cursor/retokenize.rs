//! Re-lexing where the parser knows more than the lexer did.
//!
//! GoogleSQL's lexer decides a few tokens from the token before them, its lookback: a
//! `.` after a name, `)` or parameter separates path components, where elsewhere `.5` is
//! a number; a word directly after a number, as in `1d`, is an alias attached to it; and
//! `name:` opens a script label only where a statement starts. GoogleSQL's parser
//! overrides that lookback where it knows a statement or clause begins, so that in
//! `@2select 1` the hint `@2` leaves `select` a keyword. This crate lexes the whole input
//! before parsing, so where GoogleSQL's parser would override the lookback, the functions
//! here re-lex or retag the tokens that follow.

use super::Parser;
use crate::error::Span;
use crate::lexer::token::{Token, TokenKind};

#[cfg(test)]
thread_local! {
    static RETOKENIZED_BYTES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn lex_from(sql: &str, from: usize) -> crate::error::Result<Vec<Token>> {
    #[cfg(test)]
    RETOKENIZED_BYTES.set(RETOKENIZED_BYTES.get() + sql.len() - from);
    crate::lexer::lex_from(sql, from)
}

fn stable_resynchronization_token(kind: &TokenKind) -> bool {
    !matches!(
        kind,
        TokenKind::Dot
            | TokenKind::UpdateManyStar
            | TokenKind::ExceptInSetOp
            | TokenKind::ExceptInUnexpectedContext
            | TokenKind::ScriptLabel(_)
            | TokenKind::ScriptLabelIsReservedKeyword
            | TokenKind::AttachedAlias
            | TokenKind::Eof
    )
}

fn resynchronization_point<'a>(
    old: impl DoubleEndedIterator<Item = &'a Token> + ExactSizeIterator,
    new: &[Token],
) -> Option<(usize, usize)> {
    let old_len = old.len();
    let common = old
        .rev()
        .zip(new.iter().rev())
        .take_while(|(old, new)| old == new)
        .count();
    let old_start = old_len - common;
    let new_start = new.len() - common;
    (0..common.saturating_sub(1)).find_map(|offset| {
        let first = &new[new_start + offset];
        let second = &new[new_start + offset + 1];
        (stable_resynchronization_token(&first.kind)
            && stable_resynchronization_token(&second.kind))
        .then_some((old_start + offset + 2, new_start + offset + 2))
    })
}

impl Parser<'_> {
    /// Re-lexes what follows the current token as GoogleSQL's lexer would once its parser
    /// overrode the lookback there.
    pub(in crate::parser) fn override_lookback_at_cursor(&mut self) {
        self.override_lookback(self.pos);
    }

    /// Re-lexes what follows the token just consumed as GoogleSQL's lexer would once its
    /// parser overrode the lookback there.
    pub(in crate::parser) fn override_lookback_behind_cursor(&mut self) {
        self.override_lookback(self.pos - 1);
    }

    /// Re-lexes the tokens after token `at` as if a statement or clause started there.
    ///
    /// Only a `.` or a word attached to a number can lex differently, so nothing happens
    /// unless one follows `at`. The re-lexed tokens replace the old ones up to where two
    /// consecutive tokens agree again, re-lexing a window that doubles until they do.
    pub(in crate::parser) fn override_lookback(&mut self, at: usize) {
        self.relex_after(at);
        self.refresh_current();
    }

    fn relex_after(&mut self, at: usize) {
        debug_assert!(
            at + 1 == self.pos || at == self.pos || at == self.pos + 1,
            "re-lexing starts at most one token behind the cursor, which never moves back over \
             tokens it has read; only the split `@@ p` bound starts one token ahead of it"
        );
        let Some(next) = self.tokens.get(at + 1) else {
            return;
        };
        if !matches!(next.kind, TokenKind::Dot | TokenKind::AttachedAlias) {
            return;
        }
        let from = next.span.start;
        let start = at + 1;
        let mut end = (start + 4).min(self.tokens.len());
        loop {
            let complete = end == self.tokens.len();
            let lexed = self.tokens[end - 1].span.end;
            let tail = match lex_from(&self.src[..lexed], from) {
                Ok(tail) => tail,
                Err(_) if !complete => {
                    end = (start + 2 * (end - start)).min(self.tokens.len());
                    continue;
                }
                Err(_) => return,
            };
            if complete {
                self.tokens.replace(start..self.tokens.len(), tail);
                return;
            }
            let mut tail = tail;
            let eof = tail.pop().expect("every re-lexed prefix ends in Eof");
            debug_assert!(matches!(eof.kind, TokenKind::Eof));
            if let Some((old_end, new_end)) =
                resynchronization_point(self.tokens.range(start..end), &tail)
            {
                self.tokens
                    .replace(start..start + old_end, tail.into_iter().take(new_end));
                return;
            }
            end = (start + 2 * (end - start)).min(self.tokens.len());
        }
    }

    /// Reads a word followed by `:` and a loop or block keyword at the cursor as a script
    /// label, as GoogleSQL's lexer does where a statement starts.
    pub(in crate::parser) fn override_script_label_lookback(&mut self) {
        crate::lexer::retag_script_label_at(self.tokens.suffix_mut(self.pos), 0);
        self.refresh_current();
    }

    /// Splits the first `>` off the run of adjacent `>` and `>>` tokens at the cursor, so
    /// that it can close a type's `<...>`, and pairs the rest of the run into `>>` again.
    pub(in crate::parser) fn repair_angle_run(&mut self) {
        let start = self.span().start;
        let mut end = start;
        let mut tokens = 0;
        for token in self.tokens.range(self.pos..self.tokens.len()) {
            if token.span.start != end || !matches!(token.kind, TokenKind::Gt | TokenKind::Shr) {
                break;
            }
            end = token.span.end;
            tokens += 1;
        }
        let mut at = start;
        let mut i = self.pos;
        while at < end {
            let width = if at > start && end - at >= 2 { 2 } else { 1 };
            let token = Token {
                kind: if width == 1 {
                    TokenKind::Gt
                } else {
                    TokenKind::Shr
                },
                span: Span::new(at, at + width),
            };
            if i < self.pos + tokens {
                self.tokens[i] = token;
            } else {
                self.tokens.insert(i, token);
            }
            at += width;
            i += 1;
        }
        self.refresh_current();
    }
}

#[cfg(test)]
mod tests {
    use super::super::tokens::TOKEN_MOVE_CHARGES;
    use super::{Parser, RETOKENIZED_BYTES};
    use crate::error::Span;
    use crate::lexer::token::{Token, TokenKind};

    fn retokenized_bytes(statements: usize) -> usize {
        let sql = "@2select 1;".repeat(statements);
        RETOKENIZED_BYTES.set(0);
        crate::parser::parse_script(&sql).expect("the attached alias becomes each statement head");
        RETOKENIZED_BYTES.get()
    }

    #[test]
    fn repeated_lookback_overrides_resynchronize_in_linear_work() {
        let once = retokenized_bytes(64);
        let twice = retokenized_bytes(128);
        assert!(
            twice <= 2 * once + 64,
            "doubling the script from 64 to 128 overrides retokenized {once} then {twice} bytes"
        );
    }

    fn angle_repair_work(width: usize, statements: bool) -> (usize, usize) {
        let expression = "CAST(NULL AS ARRAY<STRUCT<x INT64>>)";
        let sql = if statements {
            format!("SELECT {expression}; @2select 8 >> 1;").repeat(width)
        } else {
            format!("SELECT {}", vec![expression; width].join(", "))
        };
        let tokens = crate::lexer::lex(&sql).unwrap().len();
        TOKEN_MOVE_CHARGES.set(0);
        if statements {
            assert_eq!(
                crate::parse_statements(&sql).map(Result::unwrap).count(),
                2 * width
            );
        } else {
            crate::parse(&sql).unwrap();
        }
        (TOKEN_MOVE_CHARGES.get(), tokens)
    }

    #[test]
    fn repeated_angle_repairs_move_linear_tokens_in_queries_and_statement_iterators() {
        for statements in [false, true] {
            for width in [64, 128, 256] {
                let (moves, tokens) = angle_repair_work(width, statements);
                assert!(
                    moves <= 6 * tokens,
                    "{width} nested types in {} charged {moves} token moves for {tokens} tokens",
                    if statements {
                        "statements"
                    } else {
                        "one query"
                    },
                );
            }
        }
    }

    #[test]
    fn statement_resumption_preserves_split_angles_and_script_retagging() {
        let sql = "SELECT CAST(NULL AS ARRAY<STRUCT<x INT64>>); \
                   @2select CAST(NULL AS ARRAY<STRUCT<x INT64>>); \
                   outer_label: LOOP inner_label: BEGIN SELECT 8 >> 1; END; \
                   BREAK; END LOOP; SELECT 9;";
        let script = crate::parse_script(sql).unwrap();
        let mut statements = crate::parse_script_statements(sql);
        for expected in &script.statements {
            let parsed = statements.next().unwrap().unwrap();
            assert_eq!(parsed, *expected);
            assert!(statements.resume_offset() >= expected.span.end);
        }
        assert!(statements.next().is_none());
        assert_eq!(statements.resume_offset(), sql.len());
        assert!(statements.at_end_of_input());
    }

    fn full_tail_reference(src: &str, mut tokens: Vec<Token>, at: usize) -> Vec<Token> {
        let from = tokens[at + 1].span.start;
        let lexed = tokens.last().expect("a token stream ends in Eof").span.end;
        let Ok(tail) = crate::lexer::lex_from(&src[..lexed], from) else {
            return tokens;
        };
        tokens.truncate(at + 1);
        tokens.extend(tail);
        tokens
    }

    fn override_pair(src: &str) -> (Vec<Token>, Vec<Token>) {
        let tokens = crate::lexer::lex(src).expect("the boundary case lexes before the override");
        let at = tokens
            .windows(2)
            .position(|pair| matches!(pair[1].kind, TokenKind::Dot | TokenKind::AttachedAlias))
            .unwrap_or_else(|| panic!("the boundary case reaches a lookback override: {src:?}"));
        let reference = full_tail_reference(src, tokens.clone(), at);
        let mut parser = Parser::new(tokens, src, "statement", at);
        parser.override_lookback(at);
        let (resynchronized, _) = parser.into_tokens_and_position();
        (
            resynchronized
                .range(0..resynchronized.len())
                .cloned()
                .collect(),
            reference,
        )
    }

    #[test]
    fn resynchronization_preserves_tokens_spans_eof_and_deferred_error_boundaries() {
        for sql in [
            "@2select 1",
            "@2select 'é';\r\nSELECT 2",
            "WITH q AS (SELECT 1).5 SELECT 'é'",
        ] {
            let (resynchronized, reference) = override_pair(sql);
            assert_eq!(resynchronized, reference, "{sql:?}");
        }
        let error = crate::parser::parse_script("@2select 1;\r\n@2select é")
            .expect_err("the trailing non-ASCII byte remains the deferred lexer error");
        assert_eq!(error.kind(), crate::ErrorKind::Lex);
        assert_eq!(error.span(), Some(Span::new(22, 24)));
        assert_eq!(
            error.position(),
            Some(crate::Position {
                line: 2,
                column: 10
            })
        );
        assert_eq!(
            error.message(),
            "Syntax error: Illegal input character \"\\303\""
        );
    }
}

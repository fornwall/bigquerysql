use std::mem;

use super::Parser;
use super::cursor::Tokens;
use super::expected::Expectation;
use crate::ast::Statement;
use crate::error::{Error, Result};
use crate::lexer::token::TokenKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Root {
    NextStatement,
    NextScriptStatement,
}

/// Parses successive SQL statements, excluding script-only statements such as `DECLARE`.
pub fn parse_statements(sql: &str) -> Statements<'_> {
    Statements::new(sql, Root::NextStatement)
}

/// Parses successive script statements, returning each procedural block as one statement.
pub fn parse_script_statements(sql: &str) -> Statements<'_> {
    Statements::new(sql, Root::NextScriptStatement)
}

/// A statement iterator that stops permanently after its first error or end of input.
///
/// Returned spans refer to the full input. Advancing the iterator requires
/// [`crate::REQUIRED_STACK_SIZE`] bytes of stack on the calling thread.
#[derive(Debug)]
pub struct Statements<'a> {
    src: &'a str,
    root: Root,
    tokens: Tokens,
    next_token: usize,
    resume: usize,
    at_end: bool,
    lex_error: Option<Error>,
    done: bool,
}

impl<'a> Statements<'a> {
    fn new(src: &'a str, root: Root) -> Self {
        let (tokens, lex_error) = crate::lexer::lex_deferring(src);
        Statements {
            src,
            root,
            tokens: tokens.into(),
            next_token: 0,
            resume: 0,
            at_end: false,
            lex_error,
            done: false,
        }
    }

    /// Parses the next statement; returns `None` after completion or a previous error.
    pub(crate) fn next_statement(&mut self) -> Result<Option<Statement>> {
        if self.done {
            return Ok(None);
        }
        let outcome = self.parse_one();
        self.done |= outcome.is_err();
        if self.done {
            self.tokens = Tokens::default();
            self.lex_error = None;
        }
        outcome.map(Some)
    }

    /// Returns the byte offset after the last successful statement's terminator, or input end.
    pub fn resume_offset(&self) -> usize {
        self.resume
    }

    /// Reports whether the last successful parse reached the end of the input.
    pub fn at_end_of_input(&self) -> bool {
        self.at_end
    }

    fn parse_one(&mut self) -> Result<Statement> {
        let mut p = Parser::new(
            mem::take(&mut self.tokens),
            self.src,
            "statement",
            self.next_token,
        );
        let outcome = self.parse_one_with(&mut p);
        let stopped_at_last_token = p.at_last_token();
        let (tokens, stopped_at) = p.into_tokens_and_position();
        self.tokens = tokens;

        match outcome {
            Ok((statement, semicolon_end, at_eoi)) => {
                if at_eoi && let Some(error) = self.lex_error.take() {
                    self.done = true;
                    return Err(error);
                }
                self.next_token = stopped_at;
                self.resume = if at_eoi {
                    self.src.len()
                } else {
                    semicolon_end.expect("only end of input ends a statement without a `;`")
                };
                self.at_end = at_eoi;
                self.done = at_eoi;
                Ok(statement)
            }
            Err(err) if super::lexical_error_wins(stopped_at_last_token, Some(&err)) => {
                Err(self.lex_error.take().unwrap_or(err))
            }
            Err(err) => Err(err),
        }
    }

    fn parse_one_with(&self, p: &mut Parser<'a>) -> Result<(Statement, Option<usize>, bool)> {
        let statement = match self.root {
            Root::NextStatement => p.parse_statement()?,
            Root::NextScriptStatement => p.parse_script_statement()?,
        };
        let semicolon_end = if p.at_token(&TokenKind::Semicolon) {
            Some(p.bump().end)
        } else if p.at_eof() {
            None
        } else {
            return Err(p.expected_one_of(&[Expectation::Token(";"), Expectation::EndOfInput]));
        };
        Ok((statement, semicolon_end, p.at_eof()))
    }
}

impl Iterator for Statements<'_> {
    type Item = Result<Statement>;

    fn next(&mut self) -> Option<Self::Item> {
        self.next_statement().transpose()
    }
}

impl std::iter::FusedIterator for Statements<'_> {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dialect::ErrorExt as _;
    use crate::error::Span;

    fn walk(sql: &str) -> (Vec<String>, Option<String>) {
        walk_with(parse_statements(sql), sql)
    }

    fn walk_script(sql: &str) -> (Vec<String>, Option<String>) {
        walk_with(parse_script_statements(sql), sql)
    }

    fn walk_with(mut it: Statements<'_>, sql: &str) -> (Vec<String>, Option<String>) {
        let mut texts = Vec::new();
        loop {
            match it.next_statement() {
                Ok(None) => return (texts, None),
                Ok(Some(statement)) => {
                    texts.push(sql[statement.span.start..statement.span.end].to_string());
                }
                Err(err) => return (texts, Some(err.upstream_string())),
            }
        }
    }

    #[rustfmt::skip]
    const CASES: &[(&str, &[&str], Option<&str>)] = &[
        ("SELECT 1; SELECT 2", &["SELECT 1", "SELECT 2"], None),
        ("CREATE PROCEDURE p() BEGIN SELECT 1; SELECT 2; END; SELECT 3", &["CREATE PROCEDURE p() BEGIN SELECT 1; SELECT 2; END", "SELECT 3"], None),
        ("SELECT 1;;", &["SELECT 1"], Some("Unexpected \";\" [at 1:10]")),
        (";", &[], Some("Unexpected \";\" [at 1:1]")),
        ("SELECT 1; ;SELECT 2", &["SELECT 1"], Some("Unexpected \";\" [at 1:11]")),
        ("", &[], Some("Unexpected end of statement [at 1:1]")),
        ("/* comment */", &[], Some("Unexpected end of statement [at 1:14]")),
        ("  \n ", &[], Some("Unexpected end of statement [at 1:1]")),
        ("SELECT 1 SELECT 2", &[], Some("Expected \";\" or end of input but got keyword SELECT [at 1:10]")),
        ("SELECT 1; SELECT 2 SELECT 3", &["SELECT 1"], Some("Expected \";\" or end of input but got keyword SELECT [at 1:20]")),
        ("SELECT 1; SELECT 'abc", &["SELECT 1"], Some("Unclosed string literal [at 1:18]")),
        ("SELECT 1; 'abc", &[], Some("Unclosed string literal [at 1:11]")),
    ];

    #[test]
    fn the_walk_splits_and_rejects_as_bigquery_does() {
        for (sql, texts, err) in CASES {
            let (walked, error) = walk(sql);
            assert_eq!(walked, *texts, "{sql:?}");
            let want = err.map(|body| format!("ERROR: Syntax error: {body}"));
            assert_eq!(error, want, "{sql:?}");
        }
    }

    #[test]
    fn resume_offset_is_past_the_semicolon() {
        let sql = "SELECT 1;\nSELECT 2";
        let mut it = parse_statements(sql);
        assert_eq!(it.resume_offset(), 0);
        assert!(!it.at_end_of_input());

        let first = it.next_statement().unwrap().unwrap();
        assert_eq!(first.span, Span::new(0, 8));
        assert_eq!(it.resume_offset(), 9);
        assert!(!it.at_end_of_input());

        let second = it.next_statement().unwrap().unwrap();
        assert_eq!(second.span, Span::new(10, 18));
        assert_eq!(it.resume_offset(), sql.len());
        assert!(it.at_end_of_input());

        assert!(it.next_statement().unwrap().is_none());
    }

    #[rustfmt::skip]
    const TERMINATIONS: &[&str] = &["SELECT 1", "SELECT 1;", "SELECT 1;   ", "SELECT 1; -- trailing\n", "SELECT 1; /* c */ \n\n", "SELECT 1; # trailing"];

    #[test]
    fn the_walk_ends_at_the_last_statement_however_it_is_terminated() {
        for sql in TERMINATIONS {
            let (texts, err) = walk(sql);
            assert_eq!(texts, ["SELECT 1"], "{sql:?}");
            assert_eq!(err, None, "{sql:?}");
            let mut it = parse_statements(sql);
            assert_eq!(it.next_statement().unwrap().unwrap().span, Span::new(0, 8));
            assert_eq!(it.resume_offset(), sql.len(), "{sql:?}");
            assert!(it.at_end_of_input(), "{sql:?}");
        }
    }

    #[test]
    fn the_single_statement_entry_point_is_unchanged() {
        let err = super::super::parse("SELECT 1 SELECT 2").unwrap_err();
        assert_eq!(
            err.upstream_string(),
            "ERROR: Syntax error: Expected end of input but got keyword SELECT [at 1:10]"
        );
    }

    #[test]
    fn an_error_ends_the_walk() {
        let mut it = parse_statements("SELECT 1; SELECT ) FROM t; SELECT 3");
        it.next_statement().unwrap().unwrap();
        let resume = it.resume_offset();
        assert_eq!(resume, 9);
        assert!(it.next_statement().is_err());
        assert_eq!(it.resume_offset(), resume, "not updated after an error");
        assert!(it.next_statement().unwrap().is_none());
        assert!(it.next().is_none(), "fused");
    }

    #[test]
    fn finished_iterators_release_tokens_and_deferred_errors() {
        for sql in [
            "SELECT 1",
            "SELECT 1; SELECT 2",
            "SELECT )",
            "SELECT 1; SELECT )",
            "SELECT 1; SELECT é",
            "SELECT ) é",
        ] {
            let mut it = parse_statements(sql);
            for result in it.by_ref() {
                if result.is_err() {
                    break;
                }
            }
            assert!(it.tokens.is_empty(), "{sql:?}");
            assert_eq!(it.tokens.capacity(), 0, "{sql:?}");
            assert!(it.lex_error.is_none(), "{sql:?}");
            assert!(it.next().is_none(), "{sql:?}");
        }
    }

    #[test]
    fn a_deferred_lexical_error_is_returned_without_cloning() {
        let mut it = parse_statements("SELECT é");
        let original_message = it.lex_error.as_ref().unwrap().message().as_ptr();
        let error = it.next_statement().unwrap_err();
        assert_eq!(error.message().as_ptr(), original_message);
    }

    #[rustfmt::skip]
    const BLOCKS: &[&str] = &["DECLARE x INT64 DEFAULT 1", "IF x > 0 THEN SELECT x; END IF", "SELECT 2"];

    #[test]
    fn the_script_flavour_returns_a_block_whole() {
        let sql = "DECLARE x INT64 DEFAULT 1;\nIF x > 0 THEN SELECT x; END IF;\nSELECT 2";
        let (texts, err) = walk_script(sql);
        assert_eq!(texts, BLOCKS);
        assert_eq!(err, None);
        assert!(walk("DECLARE x INT64").1.is_some());
        assert!(walk_script("DECLARE x INT64").1.is_none());
        let procedure = "CREATE PROCEDURE p() BEGIN SELECT 1; SELECT 2; END; SELECT 3";
        assert_eq!(walk_script(procedure).0.len(), 2);
        assert_eq!(walk("SELECT ';'; SELECT 2 -- ;\n").0.len(), 2);
    }

    #[test]
    fn collects_as_a_result() {
        let sql = "SELECT 1; SELECT 2; SELECT 3";
        let parsed: Result<Vec<Statement>> = parse_statements(sql).collect();
        assert_eq!(parsed.unwrap().len(), 3);
        let broken: Result<Vec<Statement>> = parse_statements("SELECT 1; SELECT )").collect();
        assert!(broken.is_err());
    }
}

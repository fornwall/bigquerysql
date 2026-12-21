use std::mem;

use super::Parser;
use crate::ast::Statement;
use crate::error::{Error, Result};
use crate::lexer::token::{Token, TokenKind};

/// Parses successive SQL statements, excluding script-only statements such as `DECLARE`.
pub fn parse_statements(sql: &str) -> Statements<'_> {
    Statements::new(sql, false)
}

/// Parses successive script statements, returning each procedural block as one statement.
pub fn parse_script_statements(sql: &str) -> Statements<'_> {
    Statements::new(sql, true)
}

/// A statement iterator that stops permanently after its first error or end of input.
///
/// Returned spans refer to the full input. Advancing the iterator requires
/// [`crate::REQUIRED_STACK_SIZE`] bytes of stack on the calling thread.
#[derive(Debug)]
pub struct Statements<'a> {
    src: &'a str,
    is_script: bool,
    tokens: Vec<Token>,
    next_token: usize,
    lex_error: Option<Error>,
    done: bool,
}

impl<'a> Statements<'a> {
    fn new(src: &'a str, is_script: bool) -> Self {
        let (tokens, lex_error) = crate::lexer::lex(src, 0);
        Statements {
            src,
            is_script,
            tokens,
            next_token: 0,
            lex_error,
            done: false,
        }
    }
}

impl Iterator for Statements<'_> {
    type Item = Result<Statement>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        let tokens = mem::take(&mut self.tokens);
        let mut p = Parser::new(tokens, self.src, "statement", self.next_token);
        let mut outcome = if self.is_script {
            p.parse_script_statement()
        } else {
            p.parse_statement()
        };
        if outcome.is_ok() && !p.eat(TokenKind::Semicolon) && !p.at_eof() {
            outcome = Err(p.expected([TokenKind::Semicolon, TokenKind::Eof]));
        }
        if super::lexical_error_wins(&p, &outcome)
            && let Some(error) = self.lex_error.take()
        {
            outcome = Err(error);
        }
        self.done = outcome.is_err() || p.at_eof();
        (self.tokens, self.next_token) = p.into_tokens_and_position();
        Some(outcome)
    }
}

impl std::iter::FusedIterator for Statements<'_> {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dialect::ErrorExt as _;

    fn walk(sql: &str) -> (Vec<String>, Option<String>) {
        walk_with(parse_statements(sql), sql)
    }

    fn walk_script(sql: &str) -> (Vec<String>, Option<String>) {
        walk_with(parse_script_statements(sql), sql)
    }

    fn walk_with(statements: Statements<'_>, sql: &str) -> (Vec<String>, Option<String>) {
        let mut texts = Vec::new();
        for statement in statements {
            match statement {
                Ok(statement) => texts.push(statement.span.text(sql).to_string()),
                Err(err) => return (texts, Some(err.upstream_string())),
            }
        }
        (texts, None)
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

    #[rustfmt::skip]
    const TERMINATIONS: &[&str] = &["SELECT 1", "SELECT 1;", "SELECT 1;   ", "SELECT 1; -- trailing\n", "SELECT 1; /* c */ \n\n", "SELECT 1; # trailing"];

    #[test]
    fn the_walk_ends_at_the_last_statement_however_it_is_terminated() {
        for sql in TERMINATIONS {
            let (texts, err) = walk(sql);
            assert_eq!(texts, ["SELECT 1"], "{sql:?}");
            assert_eq!(err, None, "{sql:?}");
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
        assert!(it.next().unwrap().is_ok());
        assert!(it.next().unwrap().is_err());
        assert!(it.next().is_none());
        assert!(it.next().is_none(), "fused");
    }

    #[test]
    fn a_deferred_lexical_error_is_returned_without_cloning() {
        let mut it = parse_statements("SELECT é");
        let original_message = it.lex_error.as_ref().unwrap().message().as_ptr();
        let error = it.next().unwrap().unwrap_err();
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

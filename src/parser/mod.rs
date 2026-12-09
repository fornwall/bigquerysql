//! A recursive-descent parser that follows GoogleSQL's grammar, down to which error it
//! reports first and where.
//!
//! The lexer turns the whole input into tokens before the parser starts. Each production
//! is a method named for what it parses, in a module per construct. Recursive productions
//! go through `Parser::recurse`, which bounds the nesting depth and checks the remaining
//! stack; left-deep chains such as `a + b + c` and joins are built in loops.

mod alias;
mod alter;
mod alter_action;
mod analyze;
mod assign;
mod batch;
mod block;
mod column;
mod connection;
mod constraint;
mod create;
mod cursor;
mod define;
mod dml;
mod drop;
mod entity;
mod expected;
mod export;
mod expr;
mod from;
mod function;
mod grant;
mod graph;
mod group_by;
mod hint;
mod index;
mod introspect;
mod join;
mod list;
mod load;
mod lookahead;
mod match_recognize;
mod merge;
mod model;
mod modules;
pub(crate) mod next;
mod object_kind;
mod options;
mod partition_and_cluster_by;
mod path;
mod pipe;
mod policy;
mod property_graph;
mod query;
mod rename;
mod script;
mod select;
mod set_op;
mod stmt;
mod table;
mod table_op;
mod tvf;
mod txn;
mod ty;
mod view;
mod window;

use crate::ast::{Expr, Script, Statement, Type};
use crate::error::{Error, Result};
use crate::lexer;
use crate::lexer::token::TokenKind;
use crate::parser::cursor::Parser;
use crate::parser::expected::Expectation;

/// Parses exactly one SQL statement, allowing one trailing semicolon.
///
/// The calling thread must provide [`crate::REQUIRED_STACK_SIZE`] bytes of stack.
pub fn parse(sql: &str) -> Result<Statement> {
    parse_root(sql, "statement", |p| {
        let stmt = p.parse_statement()?;
        p.eat_token(&TokenKind::Semicolon);
        Ok(stmt)
    })
}

/// Parses a complete script, including procedural statements and blocks.
///
/// The calling thread must provide [`crate::REQUIRED_STACK_SIZE`] bytes of stack.
pub fn parse_script(sql: &str) -> Result<Script> {
    parse_root(sql, "script", Parser::parse_script)
}

/// Parses a complete type expression without resolving named types or validating parameters.
///
/// The calling thread must provide [`crate::REQUIRED_STACK_SIZE`] bytes of stack.
pub fn parse_type(sql: &str) -> Result<Type> {
    parse_root(sql, "type", Parser::parse_type)
}

/// Parses a complete expression without resolving names or checking types.
///
/// The calling thread must provide [`crate::REQUIRED_STACK_SIZE`] bytes of stack.
pub fn parse_expression(sql: &str) -> Result<Expr> {
    parse_root(sql, "expression", |p| p.parse_expr(0))
}

fn parse_root<'a, T>(
    src: &'a str,
    mode: &'static str,
    production: impl FnOnce(&mut Parser<'a>) -> Result<T>,
) -> Result<T> {
    let (tokens, lex_error) = lexer::lex_deferring(src);
    let mut p = Parser::new(tokens, src, mode, 0);
    let outcome = production(&mut p);
    if let Some(lex_error) = lex_error
        && lexical_error_wins(p.at_last_token(), outcome.as_ref().err())
    {
        return Err(lex_error);
    }
    let parsed = outcome?;
    if !p.at_eof() {
        return Err(p.expected_one_of(&[Expectation::EndOfInput]));
    }
    Ok(parsed)
}

/// Whether the lexer's error, found where lexing stopped, outranks the parse `outcome`: the
/// parser read every token the lexer produced, or failed with an unsupported construct.
fn lexical_error_wins(stopped_at_last_token: bool, outcome: Option<&Error>) -> bool {
    stopped_at_last_token || matches!(outcome, Some(Error::Unsupported { .. }))
}

/// Passes `parsed` through, except that an unsupported construct gives way to the
/// `deferred` error.
///
/// Some rejections, such as of `UNDROP TABLE`, surface only once the rest of the statement
/// has parsed, so that a syntax error later in the statement is the one reported; the
/// caller then returns the deferred error with [`raise_deferred`].
fn deferred_survives<T>(deferred: &mut Option<Error>, parsed: Result<T>) -> Result<T> {
    match parsed {
        Err(inner) if inner.is_unsupported() => Err(deferred.take().unwrap_or(inner)),
        other => other,
    }
}

fn raise_deferred(deferred: Option<Error>) -> Result<()> {
    deferred.map_or(Ok(()), Err)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Span;

    #[test]
    fn a_deferred_error_keeps_its_message_buffer_until_it_is_returned() {
        let mut deferred = Some(Error::parse("SELECT", Span::new(0, 6), "deferred"));
        let message = deferred.as_ref().unwrap().message().as_ptr();
        assert_eq!(deferred_survives(&mut deferred, Ok(17)).unwrap(), 17);
        let inner = Error::parse("SELECT", Span::new(0, 6), "inner");
        let inner_message = inner.message().as_ptr();
        let error = deferred_survives::<()>(&mut deferred, Err(inner)).unwrap_err();
        assert_eq!(error.message().as_ptr(), inner_message);
        assert_eq!(deferred.as_ref().unwrap().message().as_ptr(), message);
        let error =
            deferred_survives::<()>(&mut deferred, Err(Error::unsupported("inner"))).unwrap_err();
        assert_eq!(error.message().as_ptr(), message);
        assert!(deferred.is_none());
    }
}

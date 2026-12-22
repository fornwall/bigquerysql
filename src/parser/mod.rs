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
use crate::error::Result;
use crate::lexer;
use crate::lexer::token::TokenKind;
use crate::parser::cursor::Parser;

/// Parses exactly one SQL statement, allowing one trailing semicolon.
///
/// The calling thread must provide [`crate::REQUIRED_STACK_SIZE`] bytes of stack.
pub fn parse(sql: &str) -> Result<Statement> {
    parse_root(sql, "statement", |p| {
        let stmt = p.parse_statement()?;
        p.eat(TokenKind::Semicolon);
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
    let (tokens, lex_error) = lexer::lex(src, 0);
    let mut p = Parser::new(tokens, src, mode, 0);
    let outcome = production(&mut p);
    // Lexing stopped where the parser found the end.
    if p.at_eof()
        && let Some(lex_error) = lex_error
    {
        return Err(lex_error);
    }
    let parsed = outcome?;
    if !p.at_eof() {
        return Err(p.expected(TokenKind::Eof));
    }
    Ok(parsed)
}

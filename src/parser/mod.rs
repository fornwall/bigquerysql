//! A recursive-descent parser that follows GoogleSQL's grammar, down to which error it reports
//! first and where. Each production is a method named for what it parses. Recursive ones go through
//! `Parser::recurse`, which bounds the nesting depth; left-deep chains are built in loops.
//!
//! A production fails with one of the `Parser::fail` methods and still returns any node: the first
//! failure moves the cursor to the end of the input, so the productions around it end too, and the
//! caller gets the error. Code after a failure must not rely on what the tokens before it promised.

mod alias;
mod alter;
mod alter_action;
mod assign;
mod block;
mod column;
mod connection;
mod constraint;
mod create;
mod cursor;
mod dml;
mod drop;
mod entity;
mod export;
mod expr;
mod failure;
mod from;
mod function;
mod grant;
mod graph;
mod group_by;
mod hint;
mod index;
mod join;
mod list;
mod load;
mod lookahead;
mod match_recognize;
mod merge;
mod model;
pub(crate) mod next;
mod not_supported;
mod object_kind;
mod options;
mod partition_and_cluster_by;
mod path;
mod pipe;
mod policy;
mod property_graph;
mod query;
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

use crate::ast::node::Nodes;
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer;
use crate::lexer::keyword::{Keyword, kw};
use crate::lexer::token::TokenKind;
use cursor::Parser;

/// Parses one SQL statement, with or without a semicolon after it.
pub fn parse(sql: &str) -> Result<Statement> {
    parse_root(sql, "statement", |p| {
        let statement = p.parse_statement();
        p.eat(TokenKind::Semicolon);
        statement
    })
}

/// Parses a script, with procedural statements and blocks.
pub fn parse_script(sql: &str) -> Result<Script> {
    parse_root(sql, "script", Parser::parse_script)
}

/// Parses a type, without resolving its names or checking its parameters.
pub fn parse_type(sql: &str) -> Result<Type> {
    parse_root(sql, "type", Parser::parse_type)
}

/// Parses the type of a column, with what its fields tell beside their types.
pub(crate) fn parse_column_schema(sql: &str) -> Result<ColumnSchema> {
    parse_root(sql, "column schema", Parser::parse_column_schema_inner)
}

/// Parses an expression.
pub fn parse_expression(sql: &str) -> Result<Expr> {
    parse_root(sql, "expression", |p| p.parse_expr(0))
}

fn parse_root<'a, T>(
    src: &'a str,
    mode: &'static str,
    production: impl FnOnce(&mut Parser<'a>) -> T,
) -> Result<T> {
    let mut p = Parser::new(lexer::lex(src, 0), src, mode, 0);
    let parsed = production(&mut p);
    p.expect(TokenKind::Eof);
    p.finish(parsed)
}

#![forbid(unsafe_code)]
#![warn(missing_docs)]
#![doc = include_str!("../README.md")]
//!
//! # A tour of the API
//!
//! [`parse`] turns SQL text into a syntax tree of the module [`ast`]; [`parse_script`],
//! [`parse_statements`], [`parse_expression`] and [`parse_type`] read other pieces of SQL.
//!
//! [`analyze`], [`analyze_with`] and [`analyze_parsed`] resolve a statement against a [`Catalog`],
//! which looks up the tables, functions and other objects by the path written in the SQL.
//! [`SimpleCatalog`] holds them in memory. The result is an [`Analysis`], a tree of the module
//! [`resolved`].
//!
//! An [`Error`] in the SQL has BigQuery's message and mostly a position. One of
//! [`ErrorKind::Unsupported`] is no verdict on the SQL.
//!
//! Three modules serve programs that also run SQL: [`service`] has the rules that BigQuery applies
//! around analysis when it runs a request, [`encoding`] the text and binary encodings of values,
//! and [`column_schema`] a table's stored schema.
//!
//! # Stack size
//!
//! SQL that nests too deeply is refused before it overflows the stack, provided that the calling
//! thread has [`REQUIRED_STACK_SIZE`] left. The main thread on Linux and macOS has; elsewhere, as
//! on Windows, in a thread pool or in an async runtime, make a thread with room for the parser, the
//! analyzer and your own code. On that stack SQL may nest 128 levels deep. BigQuery accepts about
//! 1,000, which tools that generate SQL do reach; [`with_stack_size`] shows how to accept as many.

// First, so that every module sees its macros.
#[macro_use]
mod error;

mod analysis;
mod analyzer;
mod ascii;
pub mod ast;
mod bigquery;
pub mod catalog;
pub mod column_schema;
mod descendants;
pub mod dialect;
pub mod encoding;
mod function;
mod hash;
mod labelled_enum;
mod lexer;
mod options;
mod parser;
pub mod resolved;
mod script;
pub mod service;
mod spine;
mod stable_sort;
mod stack;
mod system_variable;
pub mod types;

pub use analysis::{Analysis, ExpressionAnalysis, UndeclaredParameter};
pub use analyzer::{analyze_parsed, standalone::analyze_expression};
pub use catalog::{Catalog, Column, SimpleCatalog, SimpleTable};
pub use error::{AnalysisKind, Error, ErrorKind, Position, Result, Span};
pub use options::{AnalyzeOptions, QueryParameter, QueryParameters, TimeZone, TimeZoneOffsets};
pub use parser::next::{Statements, parse_statements};
pub use parser::{parse, parse_expression, parse_script, parse_type};
pub use script::variables::{Variable, Variables};
pub use stack::{REQUIRED_STACK_SIZE, stack_size, with_stack_size};
pub use types::{AnalyzedType, Type};

/// Parses one statement and analyzes it against `catalog` with the default [`AnalyzeOptions`].
pub fn analyze(sql: &str, catalog: &dyn Catalog) -> Result<Analysis> {
    analyze_with(sql, catalog, &AnalyzeOptions::default())
}

/// Parses one statement and analyzes it as [`analyze`] does, with `options`.
pub fn analyze_with(
    sql: &str,
    catalog: &dyn Catalog,
    options: &AnalyzeOptions,
) -> Result<Analysis> {
    let statement = parse(sql)?;
    analyze_parsed(&statement, sql, catalog, options)
}

/// Resolves a type parsed from `sql`, with its parameters and collation.
pub fn analyze_type(ty: &ast::Type, sql: &str) -> Result<AnalyzedType> {
    analyzer::types::resolve_standalone_type(ty, sql).map_err(|error| error.with_source(sql))
}

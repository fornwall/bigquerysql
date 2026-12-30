#![forbid(unsafe_code)]
#![warn(missing_docs)]
#![doc = include_str!("../README.md")]
//!
//! # A tour of the API
//!
//! **Parsing** turns SQL text into a syntax tree of the module [`ast`]. [`parse`] reads one
//! statement, [`parse_statements`] a sequence of them, and [`parse_expression`], [`parse_type`] and
//! [`parse_script`] an expression, a type and a script. Every node has the byte span of its text.
//!
//! **Analysis** resolves a statement against a catalog: it finds tables, columns and functions,
//! infers and checks types, applies implicit coercions and enforces BigQuery's rules. [`analyze`]
//! parses and analyzes one statement, [`analyze_with`] does so with [`AnalyzeOptions`],
//! [`analyze_parsed`] takes a statement already parsed, and [`analyze_statements`] a sequence.
//!
//! **The catalog** looks up the tables, functions and other objects that a statement names, by the
//! path written in the SQL. [`SimpleCatalog`] holds them in memory. To analyze against metadata of
//! your own, implement [`Catalog`].
//!
//! **The result** is an [`Analysis`], whose statement is the root of a tree of the module
//! [`resolved`]: queries are trees of relational scans, which compute typed expressions over
//! numbered columns. [`resolved::visit`] walks a tree and [`resolved::validate`] checks its
//! invariants.
//!
//! **Errors** are one type, [`Error`], whose [`ErrorKind`] says what went wrong. An error in the SQL
//! has BigQuery's message and mostly a position; [`Error::caret_string`] shows it in the source.
//! [`ErrorKind::Unsupported`] is no verdict on the SQL.
//!
//! **Beyond analysis**, three modules serve programs that also run SQL: [`service`] has the rules
//! that BigQuery applies around analysis when it runs a request, [`encoding`] the text and binary
//! encodings of values, and [`column_schema`] a table's stored schema. [`dialect`] states which parts
//! of GoogleSQL BigQuery enables, for tools that compare this crate with GoogleSQL's own test corpora.
//!
//! # Stack size
//!
//! SQL that nests too deeply is refused before it overflows the stack, provided that the calling
//! thread has [`REQUIRED_STACK_SIZE`] left. The main thread on Linux and macOS has; elsewhere, as on
//! Windows, in a thread pool or in an async runtime, make a thread with room for the parser, the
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
pub use catalog::{Catalog, Column, SimpleCatalog, SimpleTable};
pub use error::{AnalysisKind, Error, ErrorKind, Position, Result, Span};
pub use options::{AnalyzeOptions, QueryParameter, QueryParameters, TimeZone, TimeZoneOffsets};
pub use parser::next::{Statements, parse_script_statements, parse_statements};
pub use parser::{parse, parse_expression, parse_script, parse_type};
pub use stack::{REQUIRED_STACK_SIZE, stack_size, with_stack_size};
pub use types::{AnalyzedType, Type};

use std::iter::FusedIterator;

/// Parses one statement and analyzes it against `catalog` with the default
/// [`AnalyzeOptions`]: resolves its names, checks its types and applies BigQuery's rules,
/// without running it.
///
/// Fails with the error BigQuery would report for invalid SQL, or with an
/// [`ErrorKind::Unsupported`] error for valid SQL this crate cannot analyze yet. The calling
/// thread must provide [`REQUIRED_STACK_SIZE`] bytes of stack.
///
/// ```
/// use bigquerysql::{Column, SimpleCatalog, SimpleTable, Type, analyze};
///
/// let catalog = SimpleCatalog::new()
///     .with_table(SimpleTable::new("t", vec![Column::new("x", Type::Int64)]));
/// let analysis = analyze("SELECT x / 2 AS half FROM t", &catalog)?;
/// assert_eq!(analysis.output_columns().unwrap()[0].column.ty, Type::Float64);
///
/// let error = analyze("SELECT x FROM t WHERE x", &catalog).unwrap_err();
/// assert_eq!(
///     error.to_string(),
///     "WHERE clause should return type BOOL, but returns INT64 at [1:23]",
/// );
/// # Ok::<(), bigquerysql::Error>(())
/// ```
pub fn analyze(sql: &str, catalog: &dyn Catalog) -> Result<Analysis> {
    analyze_with(sql, catalog, &AnalyzeOptions::default())
}

/// Parses one statement and analyzes it as [`analyze`] does, with `options`; see
/// [`AnalyzeOptions`] for an example.
///
/// The calling thread must provide [`REQUIRED_STACK_SIZE`] bytes of stack.
pub fn analyze_with(
    sql: &str,
    catalog: &dyn Catalog,
    options: &AnalyzeOptions,
) -> Result<Analysis> {
    let statement = parse(sql)?;
    analyze_parsed(&statement, sql, catalog, options)
}

/// Parses and analyzes the statements of `sql`, separated by semicolons, one at a time as the
/// iterator advances; it ends after the first error.
///
/// Each statement is analyzed on its own against `catalog`: since nothing runs, a table an
/// earlier `CREATE TABLE` creates does not exist for later statements. Script statements such
/// as `DECLARE` and `IF` are not accepted; [`parse_script`] parses a script.
///
/// ```
/// use bigquerysql::{SimpleCatalog, analyze_statements};
///
/// let catalog = SimpleCatalog::new();
/// let sql = "SELECT 1; SELECT 'two'; SELECT nope";
/// let results: Vec<_> = analyze_statements(sql, &catalog, &Default::default()).collect();
/// assert_eq!(results.len(), 3);
/// assert!(results[0].is_ok() && results[1].is_ok());
/// assert_eq!(
///     results[2].as_ref().unwrap_err().to_string(),
///     "Unrecognized name: nope at [1:32]",
/// );
/// ```
pub fn analyze_statements<'sql, 'catalog>(
    sql: &'sql str,
    catalog: &'catalog dyn Catalog,
    options: &AnalyzeOptions,
) -> impl FusedIterator<Item = Result<Analysis>> + use<'sql, 'catalog> {
    let options = options.clone();
    let mut failed = false;
    parse_statements(sql)
        .map(move |statement| analyze_parsed(&statement?, sql, catalog, &options))
        .take_while(move |analysis| !std::mem::replace(&mut failed, analysis.is_err()))
        .fuse()
}

/// Analyzes a statement [`parse`] returned for `sql`, as [`analyze_with`] does, for a caller
/// that also needs the syntax tree.
///
/// `sql` must be the complete text the statement was parsed from, since the statement's byte
/// spans, and so the positions of errors, refer to it. The calling thread must provide
/// [`REQUIRED_STACK_SIZE`] bytes of stack.
pub fn analyze_parsed(
    statement: &ast::Statement,
    sql: &str,
    catalog: &dyn Catalog,
    options: &AnalyzeOptions,
) -> Result<Analysis> {
    analyzer::analyze(statement, sql, catalog, options)
}

/// Analyzes an expression parsed from `sql`, such as one [`parse_expression`] returned, on its
/// own, coercing it to `assigned_to` when that is given.
///
/// `sql` must be the complete text the expression was parsed from. The calling thread must
/// provide [`REQUIRED_STACK_SIZE`] bytes of stack. An expression a script statement evaluates
/// follows other rules; [`service::script::analyze_expression`] applies them.
pub fn analyze_expression(
    expression: &ast::Expr,
    sql: &str,
    catalog: &dyn Catalog,
    options: &AnalyzeOptions,
    assigned_to: Option<&Type>,
) -> Result<ExpressionAnalysis> {
    analyzer::standalone::analyze_expression(
        expression,
        sql,
        catalog,
        options,
        analysis::ExpressionContext::Standalone,
        assigned_to,
        |_| false,
    )
}

/// Resolves a type parsed from `sql`, such as one [`parse_type`] returned, with its parameters
/// and collation.
///
/// `sql` must be the complete text the type was parsed from. The calling thread must provide
/// [`REQUIRED_STACK_SIZE`] bytes of stack.
pub fn analyze_type(ty: &ast::Type, sql: &str) -> Result<AnalyzedType> {
    analyzer::types::resolve_standalone_type(ty, sql).map_err(|error| error.with_source(sql))
}

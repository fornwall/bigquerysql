#![forbid(unsafe_code)]
#![doc = include_str!("../README.md")]

mod analysis;
mod analyzer;
mod ascii;
/// Parsed syntax trees with byte spans into the original SQL.
pub mod ast;
/// The objects analysis resolves names against: the [`Catalog`] trait, the object traits its
/// lookups return, and [`SimpleCatalog`], an in-memory implementation of them all.
pub mod catalog;
/// Stored column types and their written type parameters, as a catalog keeps them.
pub mod column_schema;
pub mod dialect;
/// Shared SQL value encodings and literal conversion helpers.
pub mod encoding;
mod error;
mod function;
mod labelled_enum;
mod lexer;
mod options;
mod parser;
mod product;
/// Typed, name-resolved trees for inspection or lowering to an execution engine.
pub mod resolved;
mod script;
pub mod service;
mod spine;
mod stack;
mod system_variable;
/// The GoogleSQL type system: [`Type`], its parameters and collations, and the proto, enum,
/// graph and measure types it refers to.
pub mod types;
mod visit_nodes;

pub use analysis::{
    Analysis, DeprecationKind, DeprecationWarning, ExpressionAnalysis, ExpressionContext,
    UndeclaredParameters,
};
pub use analyzer::analyses::Analyses;
pub use catalog::{Catalog, Column, SimpleCatalog, SimpleTable};
pub use error::{AnalysisContext, AnalysisKind, Error, ErrorKind, Position, Result, Span};
pub use options::{
    AnalyzeOptions, NamedParameters, QueryParameters, TimeZone, TimeZoneOffsets, ZoneOffset,
};
pub use parser::next::{Statements, parse_script_statements, parse_statements};
pub use parser::{parse, parse_expression, parse_script, parse_type};
pub use stack::REQUIRED_STACK_SIZE;
pub use types::{AnalyzedType, Type};

pub(crate) use function::{BuiltinFunction, Function, FunctionKind, UserDefinedFunction};

/// A parsed node paired with the exact SQL source its byte spans refer to.
#[derive(Debug)]
pub struct ParsedIn<'a, T> {
    /// The parsed node, which may be a subtree of the original input.
    pub node: &'a T,
    /// The complete original input; do not substitute a slice around the node.
    pub sql: &'a str,
}

impl<'a, T> ParsedIn<'a, T> {
    /// Pairs a node with its source without checking that its spans match.
    pub fn new(node: &'a T, sql: &'a str) -> Self {
        ParsedIn { node, sql }
    }
}

impl<T> Clone for ParsedIn<'_, T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for ParsedIn<'_, T> {}

/// Parses and analyzes one statement with default options, without executing it.
///
/// The calling thread must provide [`REQUIRED_STACK_SIZE`] bytes of stack.
pub fn analyze(sql: &str, catalog: &dyn Catalog) -> Result<Analysis> {
    analyze_with(sql, catalog, &AnalyzeOptions::default())
}

/// Parses and analyzes one statement using the supplied catalog and options.
///
/// The calling thread must provide [`REQUIRED_STACK_SIZE`] bytes of stack.
pub fn analyze_with(
    sql: &str,
    catalog: &dyn Catalog,
    options: &AnalyzeOptions,
) -> Result<Analysis> {
    let stmt = parse(sql)?;
    analyze_parsed(ParsedIn::new(&stmt, sql), catalog, options)
}

/// Analyzes successive statements with a shared catalog and a copy of the options, stopping at
/// the first error.
///
/// Statements are not executed, so this does not install objects declared by earlier statements.
pub fn analyze_statements<'sql, 'catalog>(
    sql: &'sql str,
    catalog: &'catalog dyn Catalog,
    options: &AnalyzeOptions,
) -> Analyses<'sql, 'catalog> {
    Analyses::new(sql, catalog, options.clone())
}

/// Resolves an already parsed statement against a catalog and analysis options.
///
/// The calling thread must provide [`REQUIRED_STACK_SIZE`] bytes of stack.
pub fn analyze_parsed(
    stmt: ParsedIn<'_, ast::Statement>,
    catalog: &dyn Catalog,
    options: &AnalyzeOptions,
) -> Result<Analysis> {
    analyzer::analyze(stmt.node, stmt.sql, catalog, options)
}

/// Resolves an expression in the selected context, optionally coercing it to an assignment type.
///
/// The calling thread must provide [`REQUIRED_STACK_SIZE`] bytes of stack.
pub fn analyze_expression(
    expr: ParsedIn<'_, ast::Expr>,
    catalog: &dyn Catalog,
    options: &AnalyzeOptions,
    context: ExpressionContext,
    assigned_to: Option<&Type>,
) -> Result<ExpressionAnalysis> {
    analyzer::standalone::analyze_expression(
        expr.node,
        expr.sql,
        catalog,
        options,
        context,
        assigned_to,
        |_| false,
    )
}

/// Resolves a parsed type and its parameters and collation against the catalog.
///
/// The calling thread must provide [`REQUIRED_STACK_SIZE`] bytes of stack.
pub fn analyze_type(ty: ParsedIn<'_, ast::Type>, catalog: &dyn Catalog) -> Result<AnalyzedType> {
    analyzer::types::resolve_standalone_type(ty.node, catalog, ty.sql)
        .map_err(|error| error.with_source(ty.sql))
}

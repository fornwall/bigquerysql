#![forbid(unsafe_code)]
#![warn(missing_docs)]
// Rustdoc targets for the README's links. They precede the README, so they take
// precedence over its own definitions, which point GitHub readers at the sources.
//! [`ast`]: ast
//! [`parse`]: parse
//! [`parse_statements`]: parse_statements
//! [`parse_expression`]: parse_expression
//! [`parse_type`]: parse_type
//! [`parse_script`]: parse_script
//! [`analyze`]: analyze
//! [`analyze_with`]: analyze_with
//! [`analyze_parsed`]: analyze_parsed
//! [`analyze_statements`]: analyze_statements
//! [`AnalyzeOptions`]: AnalyzeOptions
//! [`QueryParameters`]: QueryParameters
//! [`Catalog`]: Catalog
//! [`SimpleCatalog`]: SimpleCatalog
//! [`catalog`]: catalog
//! [`Analysis`]: Analysis
//! [`resolved`]: resolved
//! [`resolved::Statement`]: resolved::Statement
//! [`resolved::visit`]: resolved::visit
//! [`debug_string`]: crate::resolved::Statement::debug_string
//! [`resolved::validate`]: resolved::validate
//! [`Error`]: Error
//! [`ErrorKind`]: ErrorKind
//! [`ErrorKind::Lex`]: ErrorKind::Lex
//! [`ErrorKind::Parse`]: ErrorKind::Parse
//! [`ErrorKind::Analysis`]: ErrorKind::Analysis
//! [`ErrorKind::Unsupported`]: ErrorKind::Unsupported
//! [`AnalysisKind`]: AnalysisKind
//! [`caret_string`]: Error::caret_string
//! [`types`]: types
//! [`column_schema`]: column_schema
//! [`encoding`]: encoding
//! [`service`]: service
//! [`dialect`]: dialect
//! [`REQUIRED_STACK_SIZE`]: REQUIRED_STACK_SIZE
//! [`with_stack_size`]: with_stack_size
#![doc = include_str!("../README.md")]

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

pub use analysis::{
    Analysis, DeprecationKind, DeprecationWarning, ExpressionAnalysis, UndeclaredParameters,
};
pub use catalog::{Catalog, Column, SimpleCatalog, SimpleTable};
pub use error::{AnalysisKind, Error, ErrorKind, Position, Result, Span};
pub use options::{
    AnalyzeOptions, NamedParameters, QueryParameters, StoredBodies, TemporaryTableHolder, TimeZone,
    TimeZoneOffsets, ZoneOffset,
};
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

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    /// Every label written as ``[`label`]`` in `text`, as a link or a link definition.
    fn code_link_labels(text: &str) -> BTreeSet<&str> {
        text.split("[`")
            .skip(1)
            .filter_map(|rest| rest.split_once("`]").map(|(label, _)| label))
            .collect()
    }

    #[test]
    fn every_readme_api_link_has_a_rustdoc_target_and_no_target_is_stale() {
        let readme = code_link_labels(include_str!("../README.md"));
        let header: String = include_str!("lib.rs")
            .lines()
            .take_while(|line| !line.starts_with("#![doc"))
            .filter(|line| line.starts_with("//! [`"))
            .collect();
        let targets = code_link_labels(&header);
        let untargeted: Vec<_> = readme.difference(&targets).collect();
        let stale: Vec<_> = targets.difference(&readme).collect();
        assert!(
            untargeted.is_empty(),
            "README links without a rustdoc target in lib.rs's header: {untargeted:?}"
        );
        assert!(
            stale.is_empty(),
            "lib.rs header targets the README no longer links: {stale:?}"
        );
    }
}

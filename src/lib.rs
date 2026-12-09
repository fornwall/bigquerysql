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
#![doc = include_str!("../README.md")]

mod analysis;
mod analyzer;
mod ascii;
pub mod ast;
pub mod catalog;
pub mod column_schema;
pub mod dialect;
pub mod encoding;
mod error;
mod function;
mod labelled_enum;
mod lexer;
mod options;
mod parser;
mod product;
pub mod resolved;
mod script;
pub mod service;
mod spine;
mod stack;
mod system_variable;
pub mod types;
mod visit_nodes;

pub use analysis::{
    Analysis, DeprecationKind, DeprecationWarning, ExpressionAnalysis, UndeclaredParameters,
};
pub use analyzer::analyses::Analyses;
pub use catalog::{Catalog, Column, SimpleCatalog, SimpleTable};
pub use error::{AnalysisKind, Error, ErrorKind, Position, Result, Span};
pub use options::{
    AnalyzeOptions, NamedParameters, QueryParameters, TimeZone, TimeZoneOffsets, ZoneOffset,
};
pub use parser::next::{Statements, parse_script_statements, parse_statements};
pub use parser::{parse, parse_expression, parse_script, parse_type};
pub use stack::REQUIRED_STACK_SIZE;
pub use types::{AnalyzedType, Type};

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
    let statement = parse(sql)?;
    analyze_parsed(&statement, sql, catalog, options)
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

/// Analyzes a statement [`parse`] returned for `sql`.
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
/// and collation, against the catalog.
///
/// `sql` must be the complete text the type was parsed from. The calling thread must provide
/// [`REQUIRED_STACK_SIZE`] bytes of stack.
pub fn analyze_type(ty: &ast::Type, sql: &str, catalog: &dyn Catalog) -> Result<AnalyzedType> {
    analyzer::types::resolve_standalone_type(ty, catalog, sql)
        .map_err(|error| error.with_source(sql))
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

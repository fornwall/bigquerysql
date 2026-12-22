use super::Arguments;
use crate::analyzer::Analyzer;
use crate::ast;
use crate::catalog::{Column, TableValuedFunctionArgument as Argument};
use crate::error::{Error, Result};
use crate::types::Type;

pub(super) fn declared() -> Vec<Argument> {
    vec![
        Argument::positional(Type::String),
        Argument::positional(Type::String),
        Argument::positional(Type::String).optional(None),
    ]
}

/// Checks the connection's name, where analysis knows it, before any argument is resolved.
pub(super) fn check_connection(analyzer: &Analyzer<'_>, tvf: &ast::Tvf) -> Result<()> {
    match analyzer.constant_string_argument(tvf)? {
        Some(connection) => crate::analyzer::connection::check_name(&connection),
        None => Ok(()),
    }
}

pub(super) fn resolve(analyzer: &Analyzer<'_>, call: Arguments<'_>) -> Result<Vec<Column>> {
    let (Some(connection), Some(query)) = (call.expr(0), call.expr(1)) else {
        unreachable!("the signature requires two strings")
    };
    crate::analyzer::catalog_hit(
        analyzer
            .catalog
            .resolve_external_query(connection, query, call.expr(2)),
        None,
    )?
    .ok_or_else(|| {
        Error::unsupported(
            "EXTERNAL_QUERY result schema is unavailable from the catalog's external query \
             provider",
        )
    })
}

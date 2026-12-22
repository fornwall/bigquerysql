use super::Arguments;
use crate::analyzer::Analyzer;
use crate::ast;
use crate::catalog::{
    Column, TableValuedFunctionArgument as Argument, TableValuedFunctionResult,
    TableValuedFunctionSignature,
};
use crate::error::{AnalysisKind, Error, Result};
use crate::types::Type;

pub(super) fn signature() -> TableValuedFunctionSignature {
    TableValuedFunctionSignature {
        arguments: vec![
            Argument::positional(Type::String),
            Argument::positional(Type::String),
            Argument::positional(Type::String).optional(None),
        ],
        result: TableValuedFunctionResult::AnyRelation,
    }
}

/// Checks the connection's name, where analysis knows it, before any argument is resolved.
pub(super) fn check_connection(analyzer: &Analyzer<'_>, tvf: &ast::Tvf) -> Result<()> {
    let message = match analyzer.constant_string_argument(tvf)? {
        Some(connection) if connection.is_empty() => "Connection name cannot be missing or empty.",
        Some(connection) if !connection_name_has_supported_form(&connection) => {
            "Connection name should conform to the pattern: \
             projects/{project_id=*}/locations/{location_id=*}/connections/{connection_id=*}"
        }
        _ => return Ok(()),
    };
    Err(Error::analysis(AnalysisKind::InvalidValue, message))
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

fn connection_name_has_supported_form(name: &str) -> bool {
    if !name.contains('/') {
        return name.contains('.');
    }
    let parts: Vec<_> = name.split('/').collect();
    matches!(
        parts.as_slice(),
        ["projects", _, "locations", _, "connections", _]
    )
}

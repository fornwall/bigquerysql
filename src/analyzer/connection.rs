use super::Analyzer;
use crate::ast;
use crate::error::{AnalysisKind, Error, Result};
use crate::resolved as r;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum DefaultConnection {
    Allowed,
    Rejected,
}

pub(super) fn connection_name(clause: &ast::ConnectionClause) -> Result<&ast::Expr> {
    clause.name().ok_or_else(|| {
        invalid!(
            clause.span,
            "Multiple connections in CONNECTION clause is not supported"
        )
    })
}

impl Analyzer<'_> {
    pub(super) fn resolve_with_connection_clause(
        &mut self,
        clause: Option<&ast::WithConnectionClause>,
    ) -> Result<Option<r::Connection>> {
        clause
            .map(|clause| {
                let name = connection_name(&clause.connection)?;
                Ok(r::Connection {
                    connection: self.find_connection(name, DefaultConnection::Allowed)?,
                })
            })
            .transpose()
    }

    pub(super) fn find_connection(
        &self,
        name: &ast::Expr,
        default: DefaultConnection,
    ) -> Result<String> {
        let (path, span) = match name {
            ast::Expr::Path(path) => (path.name_strs(), path.span),
            _ => {
                if default == DefaultConnection::Rejected {
                    reject!(name.span(), "CONNECTION DEFAULT is not supported");
                }
                (vec![DEFAULT_CONNECTION_NAME], name.span())
            }
        };
        let missing = || {
            if path == [DEFAULT_CONNECTION_NAME] {
                "Default connection not found".to_string()
            } else {
                format!("Connection not found: {}", path.join("."))
            }
        };
        super::catalog_hit(self.catalog.find_connection(&path), Some(span))?
            .ok_or_else(|| Error::analysis_of(AnalysisKind::ConnectionNotFound, span, missing()))
    }
}

const DEFAULT_CONNECTION_NAME: &str = "$connection_default";

/// Checks the form of the connection's name in a string argument.
pub(super) fn check_name(name: &str) -> Result<()> {
    let has_supported_form = if name.contains('/') {
        let parts: Vec<_> = name.split('/').collect();
        matches!(parts[..], ["projects", _, "locations", _, "connections", _])
    } else {
        name.contains('.')
    };
    let message = match name {
        "" => "Connection name cannot be missing or empty.",
        _ if has_supported_form => return Ok(()),
        _ => {
            "Connection name should conform to the pattern: \
             projects/{project_id=*}/locations/{location_id=*}/connections/{connection_id=*}"
        }
    };
    Err(Error::analysis(AnalysisKind::InvalidValue, message))
}

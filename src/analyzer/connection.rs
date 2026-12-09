use super::Analyzer;
use crate::ast;
use crate::error::{Error, Result};
use crate::resolved as r;
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum DefaultConnection {
    Allowed,
    Rejected,
}

pub(super) fn connection_name(clause: &ast::ConnectionClause) -> Result<&ast::Expr> {
    clause.name().ok_or_else(|| {
        Error::invalid_clause(
            Some(clause.span),
            "Multiple connections in CONNECTION clause is not supported",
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
    ) -> Result<Arc<dyn crate::catalog::Connection>> {
        let (path, span) = match name {
            ast::Expr::Path(path) => (super::name_strs(path), path.span),
            _ => {
                if default == DefaultConnection::Rejected {
                    return Err(Error::feature_not_enabled(
                        Some(name.span()),
                        "CONNECTION DEFAULT is not supported",
                    ));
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
            .ok_or_else(|| Error::connection_not_found(Some(span), missing()))
    }
}

const DEFAULT_CONNECTION_NAME: &str = "$connection_default";

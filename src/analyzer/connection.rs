use super::Analyzer;
use crate::ascii::EqIgnoreCase as _;
use crate::ast;
use crate::bigquery::clauses::connection_name;
use crate::error::{AnalysisKind, Error, Result, Span};
use crate::lexer::keyword::to_path_literal;
use crate::resolved as r;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum DefaultConnection {
    Allowed,
    Rejected,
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
        self.connection_at(&path, span, || to_path_literal(&path))
    }

    /// Looks up what the `CONNECTION` argument of a table-valued function names, in the order it
    /// names them.
    pub(super) fn check_connection_argument(&self, clause: &ast::ConnectionClause) -> Result<()> {
        let properties = match &clause.value {
            ast::ConnectionClauseValue::Name(name) => {
                return self
                    .find_connection(name, DefaultConnection::Rejected)
                    .map(drop);
            }
            ast::ConnectionClauseValue::Properties(properties) => &properties.items,
        };
        for (index, property) in properties.iter().enumerate() {
            let value = property.value.unparenthesized();
            let span = value.span();
            match value {
                ast::Expr::Path(_) => {
                    self.find_connection(value, DefaultConnection::Rejected)?;
                }
                ast::Expr::StringLiteral { value, .. } => {
                    self.connection_at(&path_in_string(value, span)?, span, || value.clone())?;
                }
                _ => reject!(
                    span,
                    "Connection name must be a path expression or string literal"
                ),
            }
            let key = property.key.as_str();
            let mut before = properties[..index].iter();
            if before.any(|earlier| earlier.key.as_str().eq_ignore_case(key)) {
                reject!(property.key.span, "Duplicate connection key {key}");
            }
        }
        Ok(())
    }

    fn connection_at(
        &self,
        path: &[&str],
        span: Span,
        written: impl FnOnce() -> String,
    ) -> Result<String> {
        super::catalog_hit(self.catalog.find_connection(path), Some(span))?.ok_or_else(|| {
            let missing = if path == [DEFAULT_CONNECTION_NAME] {
                "Default connection not found".to_owned()
            } else {
                format!("Connection not found: {}", written())
            };
            Error::analysis_of(AnalysisKind::ConnectionNotFound, span, missing)
        })
    }
}

/// The parts of a path that a string holds, which are written without quotes.
fn path_in_string(path: &str, span: Span) -> Result<Vec<&str>> {
    if path.is_empty() {
        reject!(span, "Path strings cannot be empty");
    }
    let parts: Vec<&str> = path.split('.').collect();
    for part in &parts {
        if part.is_empty() {
            reject!(span, "Path string contains an empty path component");
        }
        let is_allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-');
        if let Some(invalid) = part.chars().find(|c| !is_allowed(*c)) {
            // BigQuery shows the first byte of a character.
            let shown = if invalid.is_ascii() {
                invalid
            } else {
                char::REPLACEMENT_CHARACTER
            };
            reject!(span, "Path contains an invalid character '{shown}'");
        }
    }
    Ok(parts)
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

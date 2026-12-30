use super::Analyzer;
use crate::ascii::AsciiCase as _;
use crate::ast;
use crate::bigquery::clauses::connection_name;
use crate::error::{AnalysisKind, Error, Result, Span};
use crate::lexer::keyword::to_path_literal;
use crate::resolved as r;

impl Analyzer<'_> {
    /// Finds the connection of a `WITH CONNECTION` clause, or takes the default one, which
    /// BigQuery creates where there is none.
    pub(super) fn resolve_with_connection_clause(
        &self,
        clause: Option<&ast::WithConnectionClause>,
    ) -> Result<Option<r::Connection>> {
        clause
            .map(|clause| match connection_name(&clause.connection)? {
                ast::Expr::DefaultLiteral { .. } => Ok(r::Connection {
                    connection: DEFAULT_CONNECTION_NAME.to_owned(),
                }),
                _ => self.resolve_named_connection(clause),
            })
            .transpose()
    }

    /// Finds the connection of a `WITH CONNECTION` clause that may not name the default one.
    pub(super) fn resolve_named_connection(
        &self,
        clause: &ast::WithConnectionClause,
    ) -> Result<r::Connection> {
        let connection = self.find_connection(connection_name(&clause.connection)?)?;
        Ok(r::Connection { connection })
    }

    /// Finds the connection of a clause that BigQuery reads before it analyzes the statement,
    /// where its error has no position. The analysis finds the connection again.
    pub(super) fn look_up_connection(
        &self,
        clause: Option<&ast::WithConnectionClause>,
    ) -> Result<()> {
        let Some(ast::Expr::Path(name)) = clause.and_then(|clause| clause.connection.name()) else {
            return Ok(());
        };
        let path = name.name_strs();
        if super::catalog_hit(self.catalog.find_connection(&path), None)?.is_some() {
            return Ok(());
        }
        let written = path.join(".");
        check_name(&written)?;
        let id = written.rsplit(['.', '/']).next().unwrap_or_default();
        Err(Error::analysis(
            AnalysisKind::ConnectionNotFound,
            format!("Not found: Connection {id}"),
        ))
    }

    fn find_connection(&self, name: &ast::Expr) -> Result<String> {
        let ast::Expr::Path(path) = name else {
            reject!(name.span(), "CONNECTION DEFAULT is not supported");
        };
        let names = path.name_strs();
        self.connection_at(&names, path.span, || to_path_literal(&names))
    }

    /// Looks up what the `CONNECTION` argument of a table-valued function names, in the order it
    /// names them.
    pub(super) fn check_connection_argument(&self, clause: &ast::ConnectionClause) -> Result<()> {
        let properties = match &clause.value {
            ast::ConnectionClauseValue::Name(name) => {
                return self.find_connection(name).map(drop);
            }
            ast::ConnectionClauseValue::Properties(properties) => &properties.items,
        };
        for (index, property) in properties.iter().enumerate() {
            let value = property.value.unparenthesized();
            let span = value.span();
            match value {
                ast::Expr::Path(_) => {
                    self.find_connection(value)?;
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
            let missing = format!("Connection not found: {}", written());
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

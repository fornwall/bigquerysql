use super::Parser;
use crate::ast::*;
use crate::error::{Result, Span};

impl Parser<'_> {
    pub(super) fn parse_create_database_tail(&mut self, start: Span) -> Result<Statement> {
        let name = self.parse_path_expression()?;
        let options = self.parse_optional_options_list()?;

        let span = start.to(self.prev_span());
        Ok(CreateDatabaseStatement {
            name,
            options,
            span,
        }
        .into())
    }
}

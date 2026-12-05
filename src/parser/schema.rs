use super::Parser;
use crate::ast::*;
use crate::error::{Result, Span};

impl Parser<'_> {
    pub(super) fn parse_create_schema_tail(
        &mut self,
        start: Span,
        is_or_replace: bool,
    ) -> Result<Statement> {
        let is_if_not_exists = self.parse_if_not_exists()?;
        let name = self.parse_path_expression()?;
        let collate = self.parse_default_collate_clause()?;
        let options = self.parse_optional_options_list()?;

        let span = start.to(self.prev_span());
        Ok(CreateSchemaStatement {
            name,
            collate,
            options,
            is_or_replace,
            is_if_not_exists,
            span,
        }
        .into())
    }

    pub(super) fn parse_create_external_schema_tail(
        &mut self,
        start: Span,
        scope: CreateScope,
        is_or_replace: bool,
    ) -> Result<Statement> {
        let is_if_not_exists = self.parse_if_not_exists()?;
        let name = self.parse_path_expression()?;

        let with_connection = self.parse_optional_with_connection_clause()?;

        let Some(options) = self.parse_optional_options_list()? else {
            return Err(self.expected_kw("options"));
        };

        let span = start.to(options.span);
        Ok(CreateExternalSchemaStatement {
            name,
            with_connection,
            options,
            scope,
            is_or_replace,
            is_if_not_exists,
            span,
        }
        .into())
    }
}

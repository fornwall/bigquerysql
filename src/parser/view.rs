use super::Parser;
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;

impl Parser<'_> {
    pub(super) fn parse_create_view_tail(
        &mut self,
        start: Span,
        kind: ViewKind,
        scope: CreateScope,
        is_or_replace: bool,
    ) -> Result<Statement> {
        let recursive = self.eat(kw::RECURSIVE);
        self.expect(kw::VIEW)?;

        let is_if_not_exists = self.parse_if_not_exists()?;
        let name = self.parse_maybe_dashed_path_expression()?;

        let columns = self.parse_if(
            self.at(TokenKind::LParen),
            Self::parse_column_with_options_list,
        )?;
        let sql_security = self.parse_security_clause(kw::SQL)?;

        let (partition_by, cluster_by) = if matches!(kind, ViewKind::Materialized) {
            self.parse_optional_partition_and_cluster_by()?
        } else {
            (None, None)
        };

        let options = self.parse_optional_options_list()?;

        self.expect(kw::AS)?;
        let (query, replica_source) =
            if matches!(kind, ViewKind::Materialized) && self.at(kw::REPLICA) {
                self.bump();
                self.expect(kw::OF)?;
                (None, Some(self.parse_maybe_dashed_path_expression()?))
            } else {
                (Some(self.parse_query_after_as()?), None)
            };

        let span = start.to(self.prev_span());
        Ok(CreateViewStatement {
            kind,
            name,
            columns,
            partition_by,
            cluster_by,
            options,
            query,
            replica_source,
            scope,
            is_or_replace,
            is_if_not_exists,
            recursive,
            sql_security,
            span,
        }
        .into())
    }

    fn parse_column_with_options_list(&mut self) -> Result<ColumnWithOptionsList> {
        let (columns, span) = self.comma_list_in_parens(Self::parse_column_with_options)?;
        Ok(ColumnWithOptionsList { columns, span })
    }

    fn parse_column_with_options(&mut self) -> Result<ColumnWithOptions> {
        let name = self.parse_identifier()?;
        let options = self.parse_optional_options_list()?;
        Ok(ColumnWithOptions {
            span: name.span.to_end_of(&options),
            name,
            options,
        })
    }
}

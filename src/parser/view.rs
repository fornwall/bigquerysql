use super::Parser;
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::kw;

impl Parser<'_> {
    pub(super) fn parse_create_view_tail(
        &mut self,
        start: Span,
        kind: ViewKind,
        scope: CreateScope,
        is_or_replace: bool,
    ) -> Result<Statement> {
        let recursive = self.eat_reserved(kw!("recursive"));
        self.expect_unreserved(kw!("view"))?;

        let is_if_not_exists = self.parse_if_not_exists()?;
        let name = self.parse_maybe_dashed_path_expression()?;

        let columns = self.parse_if(self.at_lparen(), Self::parse_column_with_options_list)?;
        let sql_security = self.parse_security_clause(kw!("sql"))?;

        let (partition_by, cluster_by) = if matches!(kind, ViewKind::Materialized) {
            self.parse_optional_partition_and_cluster_by()?
        } else {
            (None, None)
        };

        let options = self.parse_optional_options_list()?;

        self.expect_reserved(kw!("as"))?;
        let (query, replica_source) =
            if matches!(kind, ViewKind::Materialized) && self.at_unreserved(kw!("replica")) {
                self.bump();
                self.expect_reserved(kw!("of"))?;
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

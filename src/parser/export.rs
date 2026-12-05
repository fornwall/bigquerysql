use super::Parser;
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::kw;
use crate::parser::expected::Expectation;

impl Parser<'_> {
    pub(super) fn parse_export_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        if self.at_unreserved(kw!("data")) {
            return self.parse_export_data_statement(start);
        }
        if self.at_unreserved(kw!("model")) {
            return self.parse_export_model_statement(start);
        }
        if self.at_unreserved(kw!("table")) {
            return self.parse_export_metadata_statement(start);
        }
        Err(self.expected_one_of(&[
            Expectation::Keyword("data"),
            Expectation::Keyword("model"),
            Expectation::Keyword("table"),
        ]))
    }

    pub(super) fn parse_export_data_no_query(
        &mut self,
        start: Span,
    ) -> Result<ExportDataStatement> {
        self.bump();

        let with_connection = self.parse_optional_with_connection_clause()?;
        let options = self.parse_optional_options_list()?;

        Ok(ExportDataStatement {
            with_connection,
            options,
            query: None,
            span: start.to(self.prev_span()),
        })
    }

    fn parse_export_data_statement(&mut self, start: Span) -> Result<Statement> {
        let mut export = self.parse_export_data_no_query(start)?;

        self.expect_reserved(kw!("as"))?;
        let query = self.parse_query_after_as()?;

        export.query = Some(query);
        export.span = start.to(self.prev_span());
        Ok(export.into())
    }

    fn parse_export_model_statement(&mut self, start: Span) -> Result<Statement> {
        self.bump();
        let name = self.parse_path_expression()?;
        let with_connection = self.parse_optional_with_connection_clause()?;
        let options = self.parse_optional_options_list()?;

        let span = start.to(self.prev_span());
        Ok(ExportModelStatement {
            name,
            with_connection,
            options,
            span,
        }
        .into())
    }

    fn parse_export_metadata_statement(&mut self, start: Span) -> Result<Statement> {
        let table_kw = self.bump();

        let has_function = self.eat_unreserved(kw!("function"));
        self.expect_unreserved(kw!("metadata"))?;

        self.expect_reserved(kw!("from"))?;

        let name = self.parse_maybe_dashed_path_expression()?;
        let with_connection = self.parse_optional_with_connection_clause()?;
        let options = self.parse_optional_options_list()?;

        if has_function {
            return Err(
                self.error_unprefixed(table_kw, "EXPORT TABLE FUNCTION METADATA is not supported")
            );
        }

        let span = start.to(self.prev_span());
        Ok(ExportMetadataStatement {
            name,
            with_connection,
            options,
            span,
        }
        .into())
    }
}

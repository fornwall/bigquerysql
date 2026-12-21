use super::Parser;
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::kw;

impl Parser<'_> {
    pub(super) fn parse_export_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        match self.kind().keyword() {
            Some(kw::DATA) => {
                let mut export = self.parse_export_data_without_query(start)?;
                self.expect(kw::AS)?;
                export.query = Some(self.parse_query_after_as()?);
                export.span = start.to(self.prev_span());
                Ok(export.into())
            }
            Some(kw::MODEL) => {
                self.bump();
                Ok(ExportModelStatement {
                    name: self.parse_path_expression()?,
                    with_connection: self.parse_optional_with_connection_clause()?,
                    options: self.parse_optional_options_list()?,
                    span: start.to(self.prev_span()),
                }
                .into())
            }
            Some(kw::TABLE) => self.parse_export_table_metadata(start),
            _ => Err(self.expected([kw::DATA, kw::MODEL, kw::TABLE])),
        }
    }

    pub(super) fn parse_export_data_without_query(
        &mut self,
        start: Span,
    ) -> Result<ExportDataStatement> {
        self.expect(kw::DATA)?;
        Ok(ExportDataStatement {
            with_connection: self.parse_optional_with_connection_clause()?,
            options: self.parse_optional_options_list()?,
            query: None,
            span: start.to(self.prev_span()),
        })
    }

    fn parse_export_table_metadata(&mut self, start: Span) -> Result<Statement> {
        let table = self.bump();
        let has_function = self.eat(kw::FUNCTION);
        self.expect_all(&[kw::METADATA, kw::FROM])?;
        let statement = ExportMetadataStatement {
            name: self.parse_maybe_dashed_path_expression()?,
            with_connection: self.parse_optional_with_connection_clause()?,
            options: self.parse_optional_options_list()?,
            span: start.to(self.prev_span()),
        };
        if has_function {
            return Err(
                self.error_unprefixed(table, "EXPORT TABLE FUNCTION METADATA is not supported")
            );
        }
        Ok(statement.into())
    }
}

use super::Parser;
use crate::ast::visit::list_span;
use crate::ast::*;
use crate::error::Result;
use crate::lexer::token::TokenKind;

impl Parser<'_> {
    pub(super) fn parse_analyze_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        Ok(AnalyzeStatement {
            options: self.parse_optional_options_list()?,
            tables: self.parse_if(self.at_identifier(), |p| {
                let entries = p.comma_separated(Self::parse_table_and_column_info)?;
                let span = list_span(&entries);
                Ok(TableAndColumnInfoList {
                    items: entries,
                    span,
                })
            })?,
            span: start.to(self.prev_span()),
        }
        .into())
    }

    fn parse_table_and_column_info(&mut self) -> Result<TableAndColumnInfo> {
        let start = self.span();
        Ok(TableAndColumnInfo {
            table: self.parse_maybe_dashed_path_expression()?,
            columns: self.parse_at(TokenKind::LParen, Self::parse_column_list)?,
            span: start.to(self.prev_span()),
        })
    }
}

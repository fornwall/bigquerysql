use super::Parser;
use super::list::list_span;
use crate::ast::*;
use crate::error::Result;
use crate::lexer::token::TokenKind;

impl Parser<'_> {
    pub(super) fn parse_analyze_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        let options = self.parse_optional_options_list()?;
        let tables = if self.at_identifier() {
            let entries = self.comma_separated(Self::parse_table_and_column_info)?;
            let span = list_span(&entries, |e| e.span);
            Some(TableAndColumnInfoList { entries, span })
        } else {
            None
        };
        let span = start.to(self.prev_span());
        Ok(AnalyzeStatement {
            options,
            tables,
            span,
        }
        .into())
    }

    fn parse_table_and_column_info(&mut self) -> Result<TableAndColumnInfo> {
        let table = self.parse_maybe_dashed_path_expression()?;
        let columns = self.parse_if(self.at(TokenKind::LParen), Self::parse_column_list)?;
        let span = table.span.to(self.prev_span());
        Ok(TableAndColumnInfo {
            table,
            columns,
            span,
        })
    }
}

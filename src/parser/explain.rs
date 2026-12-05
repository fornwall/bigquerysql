use super::Parser;
use crate::ast::*;
use crate::error::Result;

impl Parser<'_> {
    pub(super) fn parse_explain_statement(&mut self) -> Result<Statement> {
        let explain_at = self.mark();
        let start = self.bump();
        if self.valid_previous_token_to_sql_statement(explain_at) {
            self.override_lookback(explain_at);
        } else {
            self.unlookbacked_stmt_head = Some(self.mark());
        }
        let statement = self.recurse(Self::parse_statement)?;
        let span = start.to(statement.span);
        Ok(ExplainStatement {
            statement: Box::new(statement),
            span,
        }
        .into())
    }
}

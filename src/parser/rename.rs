use super::Parser;
use crate::ast::*;
use crate::error::Result;
use crate::lexer::keyword::kw;

impl Parser<'_> {
    pub(super) fn parse_rename_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        Ok(RenameStatement {
            kind: self.parse_identifier()?,
            from: self.parse_path_expression()?,
            to: {
                self.expect_after_path(kw::TO)?;
                self.parse_path_expression()?
            },
            span: start.to(self.prev_span()),
        }
        .into())
    }
}

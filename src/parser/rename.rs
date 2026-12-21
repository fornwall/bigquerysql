use super::Parser;
use crate::ast::*;
use crate::error::Result;
use crate::lexer::keyword::kw;

impl Parser<'_> {
    pub(super) fn parse_rename_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        let kind = self.parse_identifier()?;
        let from = self.parse_path_expression()?;
        if !self.eat(kw::TO) {
            return Err(self.expected_one_of(&[".", "TO"]));
        }
        let to = self.parse_path_expression()?;
        let span = start.to(to.span);
        Ok(RenameStatement {
            kind,
            from,
            to,
            span,
        }
        .into())
    }
}

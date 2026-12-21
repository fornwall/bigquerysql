use super::Parser;
use crate::ast::*;
use crate::error::Result;
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;

impl Parser<'_> {
    pub(super) fn parse_define_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        if self.eat([kw::PUBLIC, kw::PRIVATE]) && !self.at(kw::MACRO) {
            return Err(self.expected(kw::MACRO));
        }
        if self.at(kw::MACRO) {
            return Err(self.error(
                start,
                "DEFINE MACRO statements are not supported because macro expansions are disabled",
            ));
        }
        if !self.eat(kw::TABLE) {
            return Err(self.expected([kw::MACRO, kw::TABLE]));
        }
        Ok(DefineTableStatement {
            name: self.parse_path_expression()?,
            options: {
                self.require_after_path(TokenKind::LParen)?;
                self.parse_options_list()?
            },
            span: start.to(self.prev_span()),
        }
        .into())
    }
}

use super::Parser;
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;

impl Parser<'_> {
    pub(super) fn parse_define_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        self.reject_define_macro(start)?;
        if !self.eat(kw::TABLE) {
            return Err(self.expected_one_of(&["MACRO", "TABLE"]));
        }
        let name = self.parse_path_expression()?;
        if !self.at(TokenKind::LParen) {
            return Err(self.expected_one_of(&[".", "("]));
        }
        let options = self.parse_options_list()?;
        let span = start.to(options.span);
        Ok(DefineTableStatement {
            name,
            options,
            span,
        }
        .into())
    }

    fn reject_define_macro(&mut self, start: Span) -> Result<()> {
        let has_visibility = self.eat(kw::PUBLIC) || self.eat(kw::PRIVATE);
        if !self.at(kw::MACRO) {
            if has_visibility {
                return Err(self.expected(kw::MACRO));
            }
            return Ok(());
        }
        Err(self.error(
            start,
            "DEFINE MACRO statements are not supported because macro expansions are disabled",
        ))
    }
}

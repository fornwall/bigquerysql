use super::Parser;
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::kw;
use crate::parser::expected::Expectation;

impl Parser<'_> {
    pub(super) fn parse_define_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        self.reject_define_macro(start)?;
        if !self.eat_unreserved(kw!("table")) {
            return Err(self
                .expected_one_of(&[Expectation::Keyword("macro"), Expectation::Keyword("table")]));
        }
        let name = self.parse_path_expression()?;
        if !self.at_lparen() {
            return Err(self.expected_dot_or(Expectation::Token("(")));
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
        let has_visibility =
            self.eat_unreserved(kw!("public")) || self.eat_unreserved(kw!("private"));
        if !self.at_unreserved(kw!("macro")) {
            if has_visibility {
                return Err(self.expected_kw("macro"));
            }
            return Ok(());
        }
        Err(self.error(
            start,
            "DEFINE MACRO statements are not supported because macro expansions are disabled",
        ))
    }
}

use super::Parser;
use crate::ast::*;
use crate::error::Result;
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;

impl Parser<'_> {
    pub(super) fn parse_import_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        Ok(ImportStatement {
            kind: self.expect_choice(&[
                (kw::MODULE, ImportKind::Module),
                (kw::PROTO, ImportKind::Proto),
            ])?,
            name: if self.at(TokenKind::StringLiteral) {
                self.parse_string_literal()?
            } else {
                Expr::Path(self.parse_path_expression()?)
            },
            alias: self.parse_at([kw::AS, kw::INTO], Self::parse_import_alias)?,
            options: self.parse_optional_options_list()?,
            span: start.to(self.prev_span()),
        }
        .into())
    }

    fn parse_import_alias(&mut self) -> Result<AsOrIntoAlias> {
        let is_as = self.at(kw::AS);
        let start = self.bump();
        let name = self.parse_identifier()?;
        Ok(if is_as {
            AsOrIntoAlias::As(Alias::after_as(start, name))
        } else {
            AsOrIntoAlias::Into(IntoAlias {
                span: start.to(name.span),
                name,
            })
        })
    }

    pub(super) fn parse_module_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        Ok(ModuleStatement {
            name: self.parse_path_expression()?,
            options: self.parse_optional_options_list()?,
            span: start.to(self.prev_span()),
        }
        .into())
    }
}

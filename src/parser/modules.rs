use super::Parser;
use super::alias::alias_after_as;
use crate::ast::*;
use crate::error::Result;
use crate::lexer::keyword::kw;
use crate::parser::expected::Expectation;

impl Parser<'_> {
    pub(super) fn parse_import_statement(&mut self) -> Result<Statement> {
        let start = self.bump();

        let kind = if self.eat_unreserved(kw!("module")) {
            ImportKind::Module
        } else if self.eat_reserved(kw!("proto")) {
            ImportKind::Proto
        } else {
            return Err(self.expected_one_of(&[
                Expectation::Keyword("module"),
                Expectation::Keyword("proto"),
            ]));
        };

        let name = self.parse_path_expression_or_string()?;

        let alias = if let Some(kw) = self.eat_reserved_span(kw!("as")) {
            let name = self.parse_identifier()?;
            Some(AsOrIntoAlias::As(alias_after_as(kw, name)))
        } else if let Some(kw) = self.eat_reserved_span(kw!("into")) {
            let name = self.parse_identifier()?;
            Some(AsOrIntoAlias::Into(IntoAlias {
                span: kw.to(name.span),
                name,
            }))
        } else {
            None
        };

        let options = self.parse_optional_options_list()?;

        let span = start.to(self.prev_span());
        Ok(ImportStatement {
            kind,
            name,
            alias,
            options,
            span,
        }
        .into())
    }

    pub(super) fn parse_module_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        let name = self.parse_path_expression()?;
        let options = self.parse_optional_options_list()?;

        let span = start.to(self.prev_span());
        Ok(ModuleStatement {
            name,
            options,
            span,
        }
        .into())
    }

    fn parse_path_expression_or_string(&mut self) -> Result<Expr> {
        if self.at_string_literal() {
            self.parse_string_literal()
        } else {
            Ok(Expr::Path(self.parse_path_expression()?))
        }
    }
}

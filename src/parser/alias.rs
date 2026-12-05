use super::Parser;
use crate::ast::{Alias, Expr, Identifier};
use crate::error::{Result, Span};
use crate::lexer::keyword::kw;

pub(super) fn alias_after_as(as_span: Span, name: Identifier) -> Alias {
    Alias {
        span: as_span.to(name.span),
        name,
    }
}

impl Parser<'_> {
    pub(super) fn parse_optional_alias(&mut self) -> Result<Option<Alias>> {
        self.parse_optional_alias_impl(false)
    }

    pub(super) fn parse_optional_alias_with_required_as(&mut self) -> Result<Option<Alias>> {
        self.parse_optional_alias_impl(true)
    }

    pub(super) fn parse_aliased_expr(
        &mut self,
        required_as: bool,
    ) -> Result<(Expr, Option<Alias>, Span)> {
        let expr = self.parse_expr(0)?;
        let alias = self.parse_optional_alias_impl(required_as)?;
        let span = expr.span().to_end_of(&alias);
        Ok((expr, alias, span))
    }

    fn parse_optional_alias_impl(&mut self, requires_as: bool) -> Result<Option<Alias>> {
        let as_span = self.eat_reserved_span(kw!("as"));
        if requires_as && as_span.is_none() {
            return Ok(None);
        }
        if !self.at_identifier() {
            return if as_span.is_some() {
                Err(self.unexpected())
            } else {
                Ok(None)
            };
        }
        let name = self.parse_identifier()?;
        Ok(Some(Alias {
            span: as_span.unwrap_or(name.span).to(name.span),
            name,
        }))
    }
}

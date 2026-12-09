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
    /// An optional `[AS] alias`.
    pub(super) fn parse_optional_alias(&mut self) -> Result<Option<Alias>> {
        let as_span = self.eat_keyword_span(kw!("as"));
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

    /// An optional `AS alias`, where a name without `AS` is not an alias.
    pub(super) fn parse_optional_alias_with_required_as(&mut self) -> Result<Option<Alias>> {
        if self.at_keyword(kw!("as")) {
            self.parse_optional_alias()
        } else {
            Ok(None)
        }
    }

    pub(super) fn parse_aliased_expr(
        &mut self,
        requires_as: bool,
    ) -> Result<(Expr, Option<Alias>, Span)> {
        let expr = self.parse_expr(0)?;
        let alias = if requires_as {
            self.parse_optional_alias_with_required_as()?
        } else {
            self.parse_optional_alias()?
        };
        let span = expr.span().to_end_of(&alias);
        Ok((expr, alias, span))
    }
}

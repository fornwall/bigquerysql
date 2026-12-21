use super::Parser;
use crate::ast::{Alias, Expr, Identifier};
use crate::error::{Result, Span};
use crate::lexer::keyword::kw;

impl Alias {
    /// The alias `AS name`, whose `AS` is at `as_span`.
    pub(super) fn after_as(as_span: Span, name: Identifier) -> Self {
        Alias {
            span: as_span.to(name.span),
            name,
        }
    }

    /// An alias whose span leaves out an `AS`.
    pub(super) fn without_as(name: Identifier) -> Self {
        Alias {
            span: name.span,
            name,
        }
    }
}

impl Parser<'_> {
    /// An optional `[AS] alias`.
    pub(super) fn parse_optional_alias(&mut self) -> Result<Option<Alias>> {
        if self.at(kw::AS) {
            return self.parse_optional_alias_with_required_as();
        }
        let name = self.parse_if(self.at_identifier(), Self::parse_identifier)?;
        Ok(name.map(Alias::without_as))
    }

    /// An optional `AS alias`, where a name without `AS` is not an alias.
    pub(super) fn parse_optional_alias_with_required_as(&mut self) -> Result<Option<Alias>> {
        self.parse_at(kw::AS, |p| {
            let as_span = p.bump();
            Ok(Alias::after_as(as_span, p.parse_identifier()?))
        })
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
        let span = expr.span_with_parentheses().to_end_of(&alias);
        Ok((expr, alias, span))
    }
}

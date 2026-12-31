use super::*;

impl NamedExpr {
    /// The expression `expr` that is called `name`, with the `AS` between them at `as_span`.
    pub(super) fn new(expr: Expr, as_span: Span, name: Identifier) -> Self {
        NamedExpr {
            span: expr.span_with_parentheses().to(name.span),
            alias: Alias::after_as(as_span, name),
            expr,
        }
    }
}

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
    pub(super) fn parse_optional_alias(&mut self) -> Option<Alias> {
        if self.at(kw::AS) {
            return self.parse_optional_alias_with_required_as();
        }
        let name = self.at_identifier().then(|| self.parse_identifier());
        name.map(Alias::without_as)
    }

    /// An optional `AS alias`, where a name without `AS` is not an alias.
    pub(super) fn parse_optional_alias_with_required_as(&mut self) -> Option<Alias> {
        self.eat_span(kw::AS)
            .map(|as_span| Alias::after_as(as_span, self.parse_identifier()))
    }

    /// Parses the node that GoogleSQL calls `name`.
    pub(super) fn parse_aliased_expr(
        &mut self,
        name: &'static str,
        requires_as: bool,
    ) -> AliasedExpr {
        let expr = self.parse_expr(0);
        let alias = if requires_as {
            self.parse_optional_alias_with_required_as()
        } else {
            self.parse_optional_alias()
        };
        AliasedExpr {
            name,
            span: expr.span_with_parentheses().to_end_of(&alias),
            expr,
            alias,
        }
    }

    /// The clause that GoogleSQL calls `name`, from `start` to the token before.
    pub(super) fn expr_clause(&self, name: &'static str, start: Span, expr: Expr) -> ExprClause {
        ExprClause {
            name,
            expr,
            span: start.to(self.prev_span()),
        }
    }
}

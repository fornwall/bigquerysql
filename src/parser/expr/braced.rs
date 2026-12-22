use super::ExprContext;
use crate::ascii::EqIgnoreCase as _;
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;
use crate::parser::Parser;

impl Parser<'_> {
    /// Parses the `{...}` that ends the constructor from `start` on, GoogleSQL's `name`.
    pub(super) fn parse_braced_constructor(
        &mut self,
        name: &'static str,
        start: Span,
    ) -> Result<Expr> {
        let (values, braces) = self.parse_braced_fields()?;
        Ok(Expr::BracedConstructor {
            name,
            values,
            span: start.to(braces),
        })
    }

    fn parse_bare_braced_constructor(&mut self) -> Result<Expr> {
        self.parse_braced_constructor("BracedConstructor", self.span())
    }

    /// Parses `{field: value, ...}` to the expressions in it and its span.
    fn parse_braced_fields(&mut self) -> Result<(Vec<Expr>, Span)> {
        let open = self.expect(TokenKind::LBrace)?;
        let mut values = Vec::new();
        let mut may_start_field = true;
        while !self.at(TokenKind::RBrace) {
            if may_start_field {
                self.parse_braced_field(&mut values)?;
            } else {
                self.parse_braced_field_after_omitted_comma(&mut values)?;
            }
            may_start_field = self.eat(TokenKind::Comma);
        }
        Ok((values, open.to(self.bump())))
    }

    fn parse_braced_field_after_omitted_comma(&mut self, values: &mut Vec<Expr>) -> Result<()> {
        values.push(self.parse_generalized_path_expression()?);
        values.push(if self.eat_braced_field_colon()? {
            self.parse_expr(0)?
        } else if self.at(TokenKind::LBrace) {
            self.recurse(Self::parse_bare_braced_constructor)?
        } else {
            return Err(self.unexpected());
        });
        Ok(())
    }

    fn parse_braced_field(&mut self, values: &mut Vec<Expr>) -> Result<()> {
        let field = self.parse_expr_in(ExprContext::BracedFieldStart, 0)?;
        if self.eat_braced_field_colon()? {
            values.push(field);
            values.push(self.parse_expr(0)?);
            return Ok(());
        }
        let Expr::BracedConstructorExtendedExpr { expr, ctor, .. } = field.unparenthesized() else {
            return Err(self.error(
                self.span(),
                "Invalid braced constructor element, expected ':' followed by an expression \
                 that computes the value",
            ));
        };
        if !matches!(
            expr.unparenthesized(),
            Expr::Path(_)
                | Expr::ArrayElement { .. }
                | Expr::DotGeneralizedField { .. }
                | Expr::DotIdentifier { .. }
        ) {
            return Err(self.error(
                ctor.span(),
                "Unexpected braced constructor. Did you mean to use a ':' before the '{'?",
            ));
        }
        values.push(field);
        Ok(())
    }

    /// Skips the `:`, `*:` or `?:` between a field and its value.
    fn eat_braced_field_colon(&mut self) -> Result<bool> {
        if self.at(TokenKind::UpdateManyStar)
            || self.at_pair(TokenKind::PositionalParameter, TokenKind::Colon)
        {
            self.bump();
            self.expect(TokenKind::Colon)?;
            return Ok(true);
        }
        Ok(self.eat(TokenKind::Colon))
    }

    pub(super) fn parse_new_constructor(&mut self, start: Span) -> Result<Expr> {
        self.bump();
        if self.at_pair(kw::MAP, TokenKind::Lt) {
            let ty = Box::new(self.parse_type_without_suffixes()?);
            let (values, braces) = self.parse_braced_fields()?;
            let span = start.to(braces);
            return Ok(Expr::TypedBracedConstructor { ty, values, span });
        }
        let ty = Box::new(self.parse_type_name()?);
        if self.at(TokenKind::LBrace) {
            return self.parse_braced_constructor("BracedNewConstructor", start);
        }
        if !self.eat(TokenKind::LParen) {
            return Err(self.expected_one_of(&["(", "{"]));
        }
        let args =
            self.comma_separated_until(TokenKind::RParen, Self::parse_new_constructor_arg)?;
        let close = self.expect_list_close(TokenKind::RParen)?;
        Ok(Expr::NewConstructor {
            ty,
            args,
            span: start.to(close),
        })
    }

    fn parse_new_constructor_arg(&mut self) -> Result<Expr> {
        let expr = self.parse_expr(0)?;
        if self.eat(kw::AS) {
            if self.eat(TokenKind::LParen) {
                self.parse_path_expression()?;
                self.expect_after_path(TokenKind::RParen)?;
            } else {
                self.parse_identifier()?;
            }
        }
        Ok(expr)
    }

    pub(super) fn parse_braced_constructor_suffix(&mut self, expr: Expr) -> Result<Expr> {
        let is_update_call = match &expr {
            Expr::FunctionCall { name, .. } => matches!(
                name.names.as_slice(),
                [only] if only.name.eq_ignore_case("update")
                    && !self.text(only.span).starts_with('`')
            ),
            _ => false,
        };
        let ctor = self.parse_bare_braced_constructor()?;
        let span = expr.span_with_parentheses().to(ctor.span());
        if is_update_call {
            return Ok(Expr::BracedConstructor {
                name: "UpdateConstructor",
                values: vec![expr, ctor],
                span,
            });
        }
        Ok(Expr::BracedConstructorExtendedExpr {
            expr: Spine::new(expr),
            ctor: Box::new(ctor),
            span,
        })
    }

    pub(super) fn value_opens_graph_subquery(&self, context: ExprContext) -> bool {
        self.at_hint_at(1)
            || (self.at_nth(1, TokenKind::LBrace)
                && (context != ExprContext::BracedFieldStart
                    || self.graph_operation_block_starts_at(2)))
    }

    pub(super) fn parse_value_graph_subquery(&mut self) -> Result<Expr> {
        let start = self.bump();
        let hint = self.parse_optional_hint()?.map(Box::new);
        let query = self.parse_braced_graph_subquery()?;
        let span = start.to(query.span);
        Ok(Expr::ExpressionSubquery {
            modifier: SubqueryModifier::Value,
            hint,
            query,
            span,
        })
    }
}

use super::ExprContext;
use crate::ascii::EqIgnoreCase as _;
use crate::ast::*;
use crate::error::Span;
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;
use crate::parser::Parser;

impl Parser<'_> {
    /// Parses the `{...}` that ends the constructor from `start` on, GoogleSQL's `name`.
    pub(super) fn parse_braced_constructor(&mut self, name: &'static str, start: Span) -> Expr {
        let (values, braces) = self.parse_braced_fields();
        Expr::BracedConstructor {
            name,
            values,
            span: start.to(braces),
        }
    }

    fn parse_bare_braced_constructor(&mut self) -> Expr {
        self.parse_braced_constructor("BracedConstructor", self.span())
    }

    /// Parses `{field: value, ...}` to the expressions in it and its span.
    fn parse_braced_fields(&mut self) -> (Vec<Expr>, Span) {
        let open = self.expect(TokenKind::LBrace);
        let mut values = Vec::new();
        let mut may_start_field = true;
        while !self.at(TokenKind::RBrace) && (may_start_field || self.at_identifier()) {
            if may_start_field {
                self.parse_braced_field(&mut values);
            } else {
                self.parse_braced_field_after_omitted_comma(&mut values);
            }
            may_start_field = self.eat(TokenKind::Comma);
        }
        if !self.at(TokenKind::RBrace) {
            self.fail_unexpected();
        }
        (values, open.to(self.bump()))
    }

    fn parse_braced_field_after_omitted_comma(&mut self, values: &mut Vec<Expr>) {
        values.push(self.parse_generalized_path_expression());
        values.push(if self.eat_braced_field_colon() {
            self.parse_expr(0)
        } else if self.at(TokenKind::LBrace) {
            self.recurse(Self::parse_bare_braced_constructor)
        } else {
            self.fail_unexpected();
            self.no_expr()
        });
    }

    fn parse_braced_field(&mut self, values: &mut Vec<Expr>) {
        let field = self.parse_expr_in(ExprContext::BracedFieldStart, 0);
        if self.eat_braced_field_colon() {
            values.push(field);
            values.push(self.parse_expr(0));
            return;
        }
        let Expr::BracedConstructorExtendedExpr { expr, ctor, .. } = field.unparenthesized() else {
            self.fail(
                self.span(),
                "Invalid braced constructor element, expected ':' followed by an expression \
                 that computes the value",
            );
            return;
        };
        if !matches!(
            expr.unparenthesized(),
            Expr::Path(_)
                | Expr::ArrayElement { .. }
                | Expr::DotGeneralizedField { .. }
                | Expr::DotIdentifier { .. }
        ) {
            self.fail(
                ctor.span(),
                "Unexpected braced constructor. Did you mean to use a ':' before the '{'?",
            );
        }
        values.push(field);
    }

    /// Skips the `:`, `*:` or `?:` between a field and its value.
    fn eat_braced_field_colon(&mut self) -> bool {
        if self.at(TokenKind::UpdateManyStar)
            || self.at_pair(TokenKind::PositionalParameter, TokenKind::Colon)
        {
            self.bump();
            self.expect(TokenKind::Colon);
            return true;
        }
        self.eat(TokenKind::Colon)
    }

    pub(super) fn parse_new_constructor(&mut self, start: Span) -> Expr {
        self.bump();
        if self.at_pair(kw::MAP, TokenKind::Lt) {
            let ty = Box::new(self.parse_type_without_suffixes());
            let (values, braces) = self.parse_braced_fields();
            let span = start.to(braces);
            return Expr::TypedBracedConstructor { ty, values, span };
        }
        let ty = Box::new(self.parse_type_name());
        if self.at(TokenKind::LBrace) {
            return self.parse_braced_constructor("BracedNewConstructor", start);
        }
        if !self.eat(TokenKind::LParen) {
            self.fail_expected_one_of(&["(", "{"]);
        }
        let args = self.comma_separated_until(TokenKind::RParen, Self::parse_new_constructor_arg);
        let close = self.expect_list_close(TokenKind::RParen);
        Expr::NewConstructor {
            ty,
            args,
            span: start.to(close),
        }
    }

    fn parse_new_constructor_arg(&mut self) -> Expr {
        let expr = self.parse_expr(0);
        if self.eat(kw::AS) {
            if self.eat(TokenKind::LParen) {
                self.parse_path_expression();
                self.expect_after_path(TokenKind::RParen);
            } else {
                self.parse_identifier();
            }
        }
        expr
    }

    pub(super) fn parse_braced_constructor_suffix(&mut self, expr: Expr) -> Expr {
        let is_update_call = match &expr {
            Expr::FunctionCall { name, .. } => matches!(
                name.names.as_slice(),
                [only] if only.name.eq_ignore_case("update")
                    && !self.text(only.span).starts_with('`')
            ),
            _ => false,
        };
        let ctor = self.parse_bare_braced_constructor();
        let span = expr.span_with_parentheses().to(ctor.span());
        if is_update_call {
            return Expr::BracedConstructor {
                name: "UpdateConstructor",
                values: vec![expr, ctor],
                span,
            };
        }
        Expr::BracedConstructorExtendedExpr {
            expr: Spine::new(expr),
            ctor: Box::new(ctor),
            span,
        }
    }

    pub(super) fn value_opens_graph_subquery(&self, context: ExprContext) -> bool {
        self.at_hint_at(1)
            || (self.at_nth(1, TokenKind::LBrace)
                && (context != ExprContext::BracedFieldStart
                    || self.graph_operation_block_starts_at(2)))
    }

    pub(super) fn parse_value_graph_subquery(&mut self) -> Expr {
        let start = self.bump();
        let hint = self.parse_optional_hint().map(Box::new);
        let query = Box::new(self.parse_braced_graph_subquery());
        let span = start.to(query.span);
        Expr::ExpressionSubquery {
            modifier: SubqueryModifier::Value,
            hint,
            query,
            span,
        }
    }
}

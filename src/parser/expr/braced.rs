use super::ExprEntry;
use crate::ascii::EqIgnoreCase as _;
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;
use crate::parser::Parser;
use crate::parser::expected::Expectation;
use crate::parser::list::ListCloser;

impl Parser<'_> {
    pub(in crate::parser) fn parse_braced_constructor(&mut self) -> Result<BracedConstructor> {
        let open = self.expect_token(&TokenKind::LBrace)?;
        let mut fields = Vec::new();
        let mut comma_separated = false;
        while !self.at_token(&TokenKind::RBrace) {
            let field = if fields.is_empty() || comma_separated {
                self.parse_braced_constructor_field(comma_separated)
            } else {
                self.parse_braced_constructor_field_after_omitted_comma()
            }?;
            fields.push(field);
            comma_separated = self.eat_token(&TokenKind::Comma);
        }
        let close = self.expect_token(&TokenKind::RBrace)?;
        Ok(BracedConstructor {
            fields,
            span: open.to(close),
        })
    }

    fn parse_braced_constructor_field_after_omitted_comma(
        &mut self,
    ) -> Result<BracedConstructorField> {
        let start = self.span();
        let key = self.parse_generalized_path_expression()?;
        let key_span = key.span();
        let (operation, value) = match self.braced_field_operation() {
            Some(operation) => (operation, self.parse_braced_field_colon_value(operation)?),
            None if self.at_token(&TokenKind::LBrace) => (
                FieldUpdateOperation::UpdateSingle,
                braced_constructor_value(self.recurse(Self::parse_braced_constructor)?),
            ),
            None => return Err(self.unexpected()),
        };
        let span = start.to(value.span);
        Ok(BracedConstructorField {
            lhs: BracedConstructorLhs {
                key,
                operation,
                span: key_span,
            },
            value,
            comma_separated: false,
            span,
        })
    }

    fn parse_braced_constructor_field(
        &mut self,
        comma_separated: bool,
    ) -> Result<BracedConstructorField> {
        let start = self.span();
        let mut key = self.parse_expr_entering(ExprEntry::BracedFieldStart, 0)?;
        if let Some(operation) = self.braced_field_operation() {
            let value = self.parse_braced_field_colon_value(operation)?;
            let span = start.to(value.span);
            return Ok(BracedConstructorField {
                lhs: BracedConstructorLhs {
                    span: key.span(),
                    key,
                    operation,
                },
                value,
                comma_separated,
                span,
            });
        }
        let field_end = key.span();
        let Expr::BracedConstructorExtendedExpr { expr, ctor, .. } = key.unparenthesized_mut()
        else {
            return Err(self.error(
                self.span(),
                "Invalid braced constructor element, expected ':' followed by an expression \
                 that computes the value",
            ));
        };
        let key_span = expr.unparenthesized().span();
        if !matches!(
            expr.unparenthesized(),
            Expr::Path(_)
                | Expr::ArrayElement { .. }
                | Expr::DotGeneralizedField { .. }
                | Expr::DotIdentifier { .. }
        ) {
            return Err(self.error(
                ctor.span,
                "Unexpected braced constructor. Did you mean to use a ':' before the '{'?",
            ));
        }
        let value_span = ctor.span;
        let ctor = std::mem::replace(
            ctor,
            BracedConstructor {
                fields: Vec::new(),
                span: value_span,
            },
        );
        let key = std::mem::replace(&mut **expr, Expr::NullLiteral { span: value_span });
        let span = start.to(field_end);
        Ok(BracedConstructorField {
            lhs: BracedConstructorLhs {
                key,
                operation: FieldUpdateOperation::UpdateSingle,
                span: key_span,
            },
            value: braced_constructor_value(ctor),
            comma_separated,
            span,
        })
    }

    fn braced_field_operation(&self) -> Option<FieldUpdateOperation> {
        match self.kind() {
            TokenKind::Colon => Some(FieldUpdateOperation::UpdateSingle),
            TokenKind::UpdateManyStar if self.peek_token(1, &TokenKind::Colon) => {
                Some(FieldUpdateOperation::UpdateMany)
            }
            TokenKind::PositionalParameter if self.peek_token(1, &TokenKind::Colon) => {
                Some(FieldUpdateOperation::UpdateSingleNoCreation)
            }
            _ => None,
        }
    }

    fn parse_braced_field_colon_value(
        &mut self,
        operation: FieldUpdateOperation,
    ) -> Result<BracedConstructorFieldValue> {
        if !matches!(operation, FieldUpdateOperation::UpdateSingle) {
            self.bump();
        }
        self.expect_token(&TokenKind::Colon)?;
        let expr = self.parse_expr(0)?;
        let span = expr.span();
        Ok(BracedConstructorFieldValue {
            expr,
            colon_prefixed: true,
            span,
        })
    }

    pub(super) fn parse_new_constructor(&mut self, start: Span) -> Result<Expr> {
        self.bump();
        if self.at_keyword(kw!("map")) && self.peek_token(1, &TokenKind::Lt) {
            let ty = Box::new(self.parse_type_without_suffixes()?);
            let ctor = self.parse_braced_constructor()?;
            let span = start.to(ctor.span);
            return Ok(Expr::TypedBracedConstructor { ty, ctor, span });
        }
        let ty = Box::new(self.parse_type_name()?);
        match self.kind() {
            TokenKind::LBrace => {
                let ctor = self.parse_braced_constructor()?;
                let span = start.to(ctor.span);
                Ok(Expr::BracedNewConstructor { ty, ctor, span })
            }
            TokenKind::LParen => {
                self.bump();
                let args = self
                    .comma_separated_until(&TokenKind::RParen, Self::parse_new_constructor_arg)?;
                let close = self.expect_list_close(ListCloser::Paren)?;
                Ok(Expr::NewConstructor {
                    ty,
                    args,
                    span: start.to(close),
                })
            }
            _ => Err(self.expected_one_of(&[Expectation::Token("("), Expectation::Token("{")])),
        }
    }

    fn parse_new_constructor_arg(&mut self) -> Result<NewConstructorArg> {
        let expr = self.parse_expr(0)?;
        if !self.eat_keyword(kw!("as")) {
            let span = expr.span();
            return Ok(NewConstructorArg {
                expr,
                name: None,
                span,
            });
        }
        let (name, end) = if self.at_lparen() {
            self.bump();
            let path = self.parse_path_expression()?;
            let close = self.expect_end_of_extension_path()?;
            (NewConstructorArgName::Path(path), close)
        } else {
            let id = self.parse_identifier()?;
            let span = id.span;
            (NewConstructorArgName::Identifier(id), span)
        };
        let span = expr.span().to(end);
        Ok(NewConstructorArg {
            expr,
            name: Some(name),
            span,
        })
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
        let ctor = self.parse_braced_constructor()?;
        let span = expr.span().to(ctor.span);
        if is_update_call {
            return Ok(Expr::UpdateConstructor {
                function: Box::new(expr),
                ctor,
                span,
            });
        }
        Ok(Expr::BracedConstructorExtendedExpr {
            expr: Spine::new(expr),
            ctor,
            span,
        })
    }

    pub(super) fn value_opens_graph_subquery(&self, braced_field_start: bool) -> bool {
        if self.at_hint_at(1) {
            return true;
        }
        self.peek_token(1, &TokenKind::LBrace)
            && !(braced_field_start && !self.graph_operation_block_first_token_at(2))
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

fn braced_constructor_value(ctor: BracedConstructor) -> BracedConstructorFieldValue {
    let span = ctor.span;
    BracedConstructorFieldValue {
        expr: Expr::BracedConstructor(ctor),
        colon_prefixed: false,
        span,
    }
}

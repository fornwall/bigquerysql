use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;
use crate::parser::Parser;
use crate::parser::list::ListCloser;
use crate::parser::lookahead::ParenLookback;

impl Parser<'_> {
    pub(super) fn parse_array_constructor(
        &mut self,
        open_start: Span,
        ty: Option<Box<Type>>,
    ) -> Result<Expr> {
        self.expect(TokenKind::LBracket)?;
        let elements = self.comma_separated_until(TokenKind::RBracket, |p| p.parse_expr(0))?;
        let close = self.expect(TokenKind::RBracket)?;
        let span = open_start.to(close);
        Ok(Expr::ArrayConstructor { ty, elements, span })
    }

    pub(super) fn parse_parenthesized(&mut self, open: Span) -> Result<Expr> {
        if self.paren_opens_query(0) {
            let (query, rparen) = self.parse_parenthesized_query()?;
            return Ok(Expr::ExpressionSubquery {
                modifier: SubqueryModifier::Scalar,
                hint: None,
                query,
                span: open.to(rparen),
            });
        }
        self.expect(TokenKind::LParen)?;
        let mut first = self.parse_expr(0)?;
        if !self.at(TokenKind::Comma) {
            let close = self.expect_paren_after_single_expression()?;
            let span = open.to(close);
            if let Expr::ExpressionSubquery {
                modifier: SubqueryModifier::Scalar,
                span: subquery_span,
                ..
            } = &mut first
            {
                *subquery_span = span;
                return Ok(first);
            }
            return Ok(Expr::Parenthesized {
                inner: Box::new(first),
                span,
            });
        }
        let mut fields = vec![first];
        while self.eat(TokenKind::Comma) {
            fields.push(self.parse_expr(0)?);
        }
        let close = self.expect_list_close(ListCloser::Paren)?;
        Ok(Expr::StructConstructorWithParens {
            fields,
            span: open.to(close),
        })
    }

    pub(super) fn parse_keyword_subquery(
        &mut self,
        modifier: SubqueryModifier,
        start: Span,
    ) -> Result<Expr> {
        self.bump();

        let hint = match modifier {
            SubqueryModifier::Exists => self.parse_optional_hint()?.map(Box::new),
            _ => None,
        };
        if self.at(TokenKind::LBrace) {
            debug_assert!(
                matches!(modifier, SubqueryModifier::Exists),
                "only the EXISTS caller reaches this helper with a `{{` in front of it",
            );
            return self.parse_exists_graph_subquery(start, hint);
        }
        if matches!(modifier, SubqueryModifier::Exists) && !self.at(TokenKind::LParen) {
            return Err(if hint.is_some() {
                self.expected_one_of(&["(", "{"])
            } else {
                self.expected_one_of(&["@ for hint", "(", "{"])
            });
        }
        self.reject_plain_table_behind_parens(ParenLookback::Lookahead)?;
        let (query, rparen) = self.parse_parenthesized_query()?;
        Ok(Expr::ExpressionSubquery {
            modifier,
            hint,
            query,
            span: start.to(rparen),
        })
    }

    pub(super) fn parse_struct_keyword(&mut self, start: Span) -> Result<Expr> {
        let ty = if self.at_nth(1, TokenKind::Lt) {
            Some(Box::new(self.parse_type_without_suffixes()?))
        } else {
            self.expect(kw::STRUCT)?;
            None
        };
        if self.at(TokenKind::LBrace) {
            let ctor = self.parse_braced_constructor()?;
            let span = start.to(ctor.span);
            return Ok(Expr::StructBracedConstructor { ty, ctor, span });
        }
        if !self.at(TokenKind::LParen) {
            return Err(self.expected_one_of(if ty.is_some() {
                &["(", "{"][..]
            } else {
                &["(", "<", "{"][..]
            }));
        }
        self.bump();
        let args =
            self.comma_separated_until(TokenKind::RParen, Self::parse_struct_constructor_arg)?;
        let close = self.expect_list_close(ListCloser::Paren)?;
        Ok(Expr::StructConstructorWithKeyword {
            ty,
            args,
            span: start.to(close),
        })
    }

    fn parse_struct_constructor_arg(&mut self) -> Result<StructConstructorArg> {
        let (expr, alias, span) = self.parse_aliased_expr(true)?;
        Ok(StructConstructorArg { expr, alias, span })
    }
}

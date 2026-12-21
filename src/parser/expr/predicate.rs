use super::{InfixOperator, NonassocLeft, PredicateState, binary, binding_power};
use crate::ast::*;
use crate::error::{Error, Result, Span};
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;
use crate::parser::{Parser, deferred_survives, raise_deferred};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum InfixPredicate {
    Is,
    Between,
    In,
    Like,
    Comparison(BinaryOp, Option<AnySomeAll>),
}

impl InfixPredicate {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Is => "IS",
            Self::Between => "BETWEEN",
            Self::In => "IN",
            Self::Like => "LIKE",
            Self::Comparison(_, Some(_)) => "the comparison operator",
            Self::Comparison(_, None) => "comparison",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PredicateKind {
    In,
    Quantified,
}

fn is_allowed_in_comparison(expr: &Expr) -> bool {
    match expr {
        Expr::Parenthesized { .. } => true,
        Expr::And { .. }
        | Expr::Or { .. }
        | Expr::In { .. }
        | Expr::Between { .. }
        | Expr::Quantified { .. }
        | Expr::Unary {
            op: UnaryOp::Not, ..
        } => false,
        Expr::Binary { op, .. } => !matches!(
            op,
            BinaryOp::Like
                | BinaryOp::NotLike
                | BinaryOp::Is
                | BinaryOp::IsNot
                | BinaryOp::Eq
                | BinaryOp::NotEq
                | BinaryOp::NotEqAngle
                | BinaryOp::Gt
                | BinaryOp::Lt
                | BinaryOp::GtEq
                | BinaryOp::LtEq
        ),
        _ => true,
    }
}

impl Parser<'_> {
    pub(super) fn peek_infix_predicate(&self) -> Option<InfixPredicate> {
        let negated = self.at(kw::NOT);
        Some(match self.peek_kind(usize::from(negated)) {
            TokenKind::Keyword(kw::BETWEEN) => InfixPredicate::Between,
            TokenKind::Keyword(kw::IN) => InfixPredicate::In,
            TokenKind::Keyword(kw::LIKE) => InfixPredicate::Like,
            TokenKind::Keyword(kw::IS) if !negated => InfixPredicate::Is,
            _ => match self.peek_infix()? {
                (InfixOperator::Binary(op), binding_power::COMPARISON) => {
                    InfixPredicate::Comparison(op, self.peek_quantifier(1))
                }
                _ => return None,
            },
        })
    }

    pub(super) fn parse_infix_predicate(
        &mut self,
        left: Expr,
        predicate: InfixPredicate,
        deferred: Option<Error>,
        state: &mut PredicateState,
    ) -> Result<Expr> {
        match predicate {
            InfixPredicate::Is => self.parse_is_predicate(left, deferred, &mut state.left),
            InfixPredicate::Between => self.parse_between(left, deferred, state),
            InfixPredicate::In => {
                state.left = NonassocLeft::Closed;
                self.parse_in(left, deferred)
            }
            InfixPredicate::Like => self.parse_like(left, deferred, state),
            InfixPredicate::Comparison(op, Some(quantifier)) => {
                let op_loc = self.bump();
                state.left = NonassocLeft::Closed;
                let op = QuantifiedOp::Compare(op);
                self.parse_quantified(left, op, op_loc, quantifier, deferred)
            }
            InfixPredicate::Comparison(op, None) => {
                self.bump();
                self.parse_right_operand(left, op, deferred, state)
            }
        }
    }

    fn parse_right_operand(
        &mut self,
        left: Expr,
        op: BinaryOp,
        mut deferred: Option<Error>,
        state: &mut PredicateState,
    ) -> Result<Expr> {
        let right = deferred_survives(
            &mut deferred,
            self.parse_expr(binding_power::COMPARISON + 1),
        )?;
        self.reject_unparenthesized_not(&right)?;
        state.pending_reduction = deferred;
        state.left = NonassocLeft::Open;
        Ok(binary(op, left, right))
    }

    #[inline(never)]
    fn parse_is_predicate(
        &mut self,
        left: Expr,
        deferred: Option<Error>,
        class: &mut NonassocLeft,
    ) -> Result<Expr> {
        self.expect(kw::IS)?;
        let negated = self.eat(kw::NOT);

        // Each pair is an operator and its negation.
        let operators = if self.eat(kw::DISTINCT) {
            self.expect(kw::FROM)?;
            Some([BinaryOp::IsDistinctFrom, BinaryOp::IsNotDistinctFrom])
        } else {
            let operators = self.eat_choice(&[
                (kw::SOURCE, [BinaryOp::IsSourceOf, BinaryOp::IsNotSourceOf]),
                (
                    kw::DESTINATION,
                    [BinaryOp::IsDestinationOf, BinaryOp::IsNotDestinationOf],
                ),
            ]);
            if operators.is_some() {
                self.eat(kw::OF);
            }
            operators
        };
        if let Some(operators) = operators {
            let right = self.parse_expr(binding_power::COMPARISON + 1)?;
            *class = NonassocLeft::Open;
            return Ok(binary(operators[usize::from(negated)], left, right));
        }
        if self.eat(kw::LABELED) {
            let label = self.parse_graph_label_expr(0)?;
            *class = NonassocLeft::Reduced;
            return Ok(Expr::GraphIsLabeled {
                span: left.span_with_parentheses().to(self.prev_span()),
                expr: Spine::new(left),
                is_not: negated,
                label,
            });
        }

        let span = self.span();
        let right = match self.kind().keyword() {
            Some(kw::NULL) => Expr::NullLiteral { span },
            Some(kw::TRUE) => Expr::BoolLiteral { value: true, span },
            Some(kw::FALSE) => Expr::BoolLiteral { value: false, span },
            Some(kw::UNKNOWN) => {
                self.bump();
                raise_deferred(deferred)?;
                *class = NonassocLeft::Reduced;
                return Ok(Expr::Unary {
                    op: if negated {
                        UnaryOp::IsNotUnknown
                    } else {
                        UnaryOp::IsUnknown
                    },
                    span: left.span_with_parentheses().to(span),
                    operand: Spine::new(left),
                });
            }
            _ => return Err(self.expected_one_of(&["FALSE", "NULL", "TRUE", "UNKNOWN"])),
        };
        self.bump();
        raise_deferred(deferred)?;
        *class = NonassocLeft::Closed;
        let op = if negated {
            BinaryOp::IsNot
        } else {
            BinaryOp::Is
        };
        Ok(binary(op, left, right))
    }

    #[inline(never)]
    fn parse_between(
        &mut self,
        left: Expr,
        mut deferred: Option<Error>,
        state: &mut PredicateState,
    ) -> Result<Expr> {
        let negated = self.eat(kw::NOT);
        let between_loc = self.expect(kw::BETWEEN)?;
        let low = deferred_survives(&mut deferred, self.parse_expr(binding_power::COMPARISON))?;
        if self.at(kw::OR) {
            return Err(self.error(
                low.span_with_parentheses(),
                "Expression in BETWEEN must be parenthesized",
            ));
        }
        if !self.eat(kw::AND) {
            return Err(self.unexpected());
        }
        let high = deferred_survives(
            &mut deferred,
            self.parse_expr(binding_power::COMPARISON + 1),
        )?;
        let reduction = deferred.or_else(|| {
            (!is_allowed_in_comparison(&low)).then(|| {
                self.error(
                    low.span_with_parentheses(),
                    "Expression in BETWEEN must be parenthesized",
                )
            })
        });
        if let Err(unparenthesized_not) = self.reject_unparenthesized_not(&high) {
            raise_deferred(reduction)?;
            return Err(unparenthesized_not);
        }

        state.pending_reduction = reduction;
        state.left = NonassocLeft::Open;
        Ok(Expr::Between {
            span: left
                .span_with_parentheses()
                .to(high.span_with_parentheses()),
            operand: Box::new(left),
            low: Box::new(low),
            high: Box::new(high),
            negated,
            between_loc,
        })
    }

    #[inline(never)]
    fn parse_in(&mut self, left: Expr, mut deferred: Option<Error>) -> Result<Expr> {
        let negated = self.eat(kw::NOT);
        let in_loc = self.expect(kw::IN)?;
        let hint = self.parse_optional_hint()?;
        let rhs = deferred_survives(
            &mut deferred,
            self.parse_predicate_rhs(PredicateKind::In, hint.is_some()),
        )?;
        let hint = self.check_predicate_hint(hint, &rhs, "IN clause");
        if hint.is_ok() || !matches!(rhs, PredicateRhs::Unnest(_)) {
            raise_deferred(deferred)?;
        }
        Ok(Expr::In {
            span: left.span_with_parentheses().to(self.prev_span()),
            operand: Box::new(left),
            hint: hint?,
            rhs,
            negated,
            in_loc,
        })
    }

    fn check_predicate_hint(
        &self,
        hint: Option<Hint>,
        rhs: &PredicateRhs,
        clause: &str,
    ) -> Result<Option<Box<Hint>>> {
        let Some(hint) = hint else {
            return Ok(None);
        };
        let operand = match rhs {
            PredicateRhs::Subquery(_) => return Ok(Some(Box::new(hint))),
            PredicateRhs::Unnest(_) => "UNNEST",
            PredicateRhs::List(_) => "value list",
        };
        Err(self.error(
            hint.span,
            format!("HINTs cannot be specified on {clause} with {operand}"),
        ))
    }

    fn parse_predicate_rhs(&mut self, kind: PredicateKind, hinted: bool) -> Result<PredicateRhs> {
        if self.at(kw::UNNEST) {
            return Ok(PredicateRhs::Unnest(Box::new(
                self.parse_unnest_expression()?,
            )));
        }
        let is_unhinted_in = kind == PredicateKind::In && !hinted;
        if is_unhinted_in && self.at(TokenKind::LBrace) {
            return self
                .parse_braced_graph_subquery()
                .map(PredicateRhs::Subquery);
        }
        if !self.at(TokenKind::LParen) {
            return Err(if is_unhinted_in {
                self.unexpected()
            } else if hinted {
                self.expected_one_of(&["(", "UNNEST"])
            } else {
                self.expected_one_of(&["(", "UNNEST", "@ for hint"])
            });
        }
        let is_query =
            (!is_unhinted_in || self.peek_query_head(1) || self.at_nth(1, TokenKind::LParen))
                && self.paren_opens_query(0);
        if is_query {
            let is_scalar_subquery = kind == PredicateKind::Quantified
                && self.at_nth(1, TokenKind::LParen)
                && self.paren_opens_query(1)
                && self.at_nth(self.past_matching_rparen(1), TokenKind::RParen);
            let (query, span) = self.parenthesized(Self::parse_query)?;
            return Ok(if is_scalar_subquery {
                PredicateRhs::List(vec![Expr::ExpressionSubquery {
                    modifier: SubqueryModifier::Scalar,
                    hint: None,
                    query,
                    span,
                }])
            } else {
                PredicateRhs::Subquery(query)
            });
        }
        self.bump();
        let list = self.comma_separated(|p| p.parse_expr(0))?;
        if list.len() == 1 {
            self.expect_paren_after_single_expression()?;
        } else {
            self.expect_list_close(TokenKind::RParen)?;
        }
        Ok(PredicateRhs::List(list))
    }

    #[inline(never)]
    fn parse_like(
        &mut self,
        left: Expr,
        deferred: Option<Error>,
        state: &mut PredicateState,
    ) -> Result<Expr> {
        let negated = self.eat(kw::NOT);
        let like_loc = self.expect(kw::LIKE)?;

        if let Some(quantifier) = self.peek_quantifier(0) {
            let op = QuantifiedOp::Like { negated };
            state.left = NonassocLeft::Closed;
            state.pending_reduction = None;
            return self.parse_quantified(left, op, like_loc, quantifier, deferred);
        }
        let op = if negated {
            BinaryOp::NotLike
        } else {
            BinaryOp::Like
        };
        self.parse_right_operand(left, op, deferred, state)
    }

    fn peek_quantifier(&self, offset: usize) -> Option<AnySomeAll> {
        match self.peek_kind(offset) {
            TokenKind::Keyword(kw::ANY) => Some(AnySomeAll::Any),
            TokenKind::Keyword(kw::SOME) => Some(AnySomeAll::Some),
            TokenKind::Keyword(kw::ALL) => Some(AnySomeAll::All),
            _ => None,
        }
    }

    #[inline(never)]
    fn parse_quantified(
        &mut self,
        left: Expr,
        op: QuantifiedOp,
        op_loc: Span,
        quantifier: AnySomeAll,
        mut deferred: Option<Error>,
    ) -> Result<Expr> {
        let quantifier_span = self.bump();

        let hint = self.parse_optional_hint()?;
        let rhs = deferred_survives(
            &mut deferred,
            self.parse_predicate_rhs(PredicateKind::Quantified, hint.is_some()),
        )?;
        raise_deferred(deferred)?;
        let clause = match op {
            QuantifiedOp::Compare(_) => "ANY/SOME/ALL clause",
            QuantifiedOp::Like { .. } => "LIKE clause",
        };
        Ok(Expr::Quantified {
            span: left.span_with_parentheses().to(self.prev_span()),
            left: Box::new(left),
            op,
            op_loc,
            quantifier,
            quantifier_span,
            hint: self.check_predicate_hint(hint, &rhs, clause)?,
            rhs,
        })
    }

    pub(in crate::parser) fn parse_unnest_expression(&mut self) -> Result<UnnestExpression> {
        let start = self.expect(kw::UNNEST)?;
        self.expect(TokenKind::LParen)?;
        self.reject_unparenthesized_query("The argument to UNNEST")?;
        let mut args = vec![self.parse_expression_with_opt_alias()?];
        let mut array_zip_mode = None;
        while self.eat(TokenKind::Comma) {
            if self.at_named_argument() {
                array_zip_mode = Some(Box::new(self.parse_named_argument()?));
                break;
            }
            args.push(self.parse_expression_with_opt_alias()?);
        }
        let close = if array_zip_mode.is_some() {
            self.expect(TokenKind::RParen)?
        } else {
            self.expect_list_close(TokenKind::RParen)?
        };
        Ok(UnnestExpression {
            args,
            array_zip_mode,
            span: start.to(close),
        })
    }

    fn parse_expression_with_opt_alias(&mut self) -> Result<ExpressionWithOptAlias> {
        let (expr, alias, span) = self.parse_aliased_expr(true)?;
        Ok(ExpressionWithOptAlias { expr, alias, span })
    }
}

#[cfg(test)]
mod tests {
    use crate::dialect::ErrorExt as _;

    #[test]
    fn a_predicate_after_is_distinct_from_is_unexpected() {
        for (predicate, unexpected) in [
            ("= 3", "\"=\""),
            ("LIKE 3", "keyword LIKE"),
            ("IN (3)", "keyword IN"),
            ("NOT IN (3)", "keyword NOT"),
            ("BETWEEN 3 AND 4", "keyword BETWEEN"),
            ("IS NULL", "keyword IS"),
        ] {
            let sql = format!("SELECT 1 IS DISTINCT FROM 2 {predicate}");
            assert_eq!(
                crate::parser::parse(&sql).unwrap_err().upstream_string(),
                format!("ERROR: Syntax error: Unexpected {unexpected} [at 1:29]"),
                "for `{sql}`"
            );
        }
    }
}

use super::{AWAITING_BETWEEN_AND, NonassocLeft, PredicateState, binary, binding_power};
use crate::ast::*;
use crate::error::{Error, Result, Span};
use crate::lexer::keyword::{KeywordId, id, kw};
use crate::lexer::token::TokenKind;
use crate::parser::Parser;
use crate::parser::expected::Expectation;
use crate::parser::list::ListCloser;
use crate::parser::{deferred_survives, raise_deferred};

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

fn predicate_query_rhs(query: Box<Query>, span: Span, extra_parenthesized: bool) -> PredicateRhs {
    if extra_parenthesized {
        PredicateRhs::List(vec![Expr::ExpressionSubquery {
            modifier: SubqueryModifier::Scalar,
            hint: None,
            query,
            span,
        }])
    } else {
        PredicateRhs::Subquery(query)
    }
}

impl Parser<'_> {
    pub(super) fn peek_infix_predicate(&self) -> Option<InfixPredicate> {
        if self.at_keyword(kw!("is")) {
            Some(InfixPredicate::Is)
        } else if self.at_predicate_start(kw!("between")) {
            Some(InfixPredicate::Between)
        } else if self.at_predicate_start(kw!("in")) {
            Some(InfixPredicate::In)
        } else if self.at_predicate_start(kw!("like")) {
            Some(InfixPredicate::Like)
        } else if let Some((op, binding_power::COMPARISON)) = self.peek_infix() {
            Some(InfixPredicate::Comparison(op, self.peek_quantifier(1)))
        } else {
            None
        }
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
                self.parse_quantified(
                    left,
                    QuantifiedOp::Compare(op),
                    op_loc,
                    quantifier,
                    deferred,
                )
            }
            InfixPredicate::Comparison(op, None) => {
                self.parse_comparison(left, op, deferred, state)
            }
        }
    }

    fn parse_comparison(
        &mut self,
        left: Expr,
        op: BinaryOp,
        mut deferred: Option<Error>,
        state: &mut PredicateState,
    ) -> Result<Expr> {
        self.bump();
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
        self.expect_keyword(kw!("is"))?;
        let negated = self.eat_keyword(kw!("not"));

        if self.eat_keyword(kw!("distinct")) {
            self.expect_keyword(kw!("from"))?;
            let right = self.parse_expr(binding_power::COMPARISON + 1)?;
            let op = if negated {
                BinaryOp::IsNotDistinctFrom
            } else {
                BinaryOp::IsDistinctFrom
            };
            *class = NonassocLeft::Open;
            return Ok(binary(op, left, right));
        }

        let rhs_span = self.span();
        let right = if self.eat_keyword(kw!("null")) {
            Expr::NullLiteral { span: rhs_span }
        } else if self.eat_keyword(kw!("true")) {
            Expr::BoolLiteral {
                value: true,
                span: rhs_span,
            }
        } else if self.eat_keyword(kw!("false")) {
            Expr::BoolLiteral {
                value: false,
                span: rhs_span,
            }
        } else if let Some(unknown) = self.eat_keyword_span(kw!("unknown")) {
            raise_deferred(deferred)?;
            let op = if negated {
                UnaryOp::IsNotUnknown
            } else {
                UnaryOp::IsUnknown
            };
            let span = left.span().to(unknown);
            *class = NonassocLeft::Reduced;
            return Ok(Expr::Unary {
                op,
                operand: Spine::new(left),
                span,
            });
        } else if self.at_keyword(kw!("source")) || self.at_keyword(kw!("destination")) {
            let source = self.at_keyword(kw!("source"));
            self.bump();
            self.eat_keyword(kw!("of"));
            let right = self.parse_expr(binding_power::COMPARISON + 1)?;
            let op = match (source, negated) {
                (true, false) => BinaryOp::IsSourceOf,
                (true, true) => BinaryOp::IsNotSourceOf,
                (false, false) => BinaryOp::IsDestinationOf,
                (false, true) => BinaryOp::IsNotDestinationOf,
            };
            *class = NonassocLeft::Open;
            return Ok(binary(op, left, right));
        } else if self.eat_keyword(kw!("labeled")) {
            let (label, tokens) = self.parse_graph_label_expr(0)?;
            let span = left.span().to(tokens);
            *class = NonassocLeft::Reduced;
            return Ok(Expr::GraphIsLabeled {
                expr: Spine::new(left),
                is_not: negated,
                label,
                span,
            });
        } else {
            return Err(self.expected_one_of(&[
                Expectation::Keyword("false"),
                Expectation::Keyword("null"),
                Expectation::Keyword("true"),
                Expectation::Keyword("unknown"),
            ]));
        };

        raise_deferred(deferred)?;
        let op = if negated {
            BinaryOp::IsNot
        } else {
            BinaryOp::Is
        };
        *class = NonassocLeft::Closed;
        Ok(binary(op, left, right))
    }

    pub(super) fn at_predicate_start(&self, kw: KeywordId) -> bool {
        self.at_keyword(kw) || self.at_negated(kw)
    }

    /// Whether the cursor is at `NOT` followed by the keyword `kw`, as in `NOT IN`.
    pub(super) fn at_negated(&self, kw: KeywordId) -> bool {
        self.at_keyword(kw!("not")) && self.peek_keyword(1, kw)
    }

    pub(super) fn at_negated_predicate(&self) -> bool {
        self.at_negated(kw!("between"))
            || self.at_negated(kw!("in"))
            || self.at_negated(kw!("like"))
            || self.at_negated(kw!("distinct"))
    }

    #[inline(never)]
    fn parse_between(
        &mut self,
        left: Expr,
        mut deferred: Option<Error>,
        state: &mut PredicateState,
    ) -> Result<Expr> {
        let negated = self.eat_keyword(kw!("not"));
        let between_loc = self.span();
        self.expect_keyword(kw!("between"))?;
        let low = deferred_survives(&mut deferred, self.parse_expr(binding_power::COMPARISON))?;
        if self.at_keyword(kw!("or")) {
            return Err(self.error(low.span(), "Expression in BETWEEN must be parenthesized"));
        }
        if !self.eat_keyword(kw!("and")) {
            return Err(self.expected_one_of(AWAITING_BETWEEN_AND));
        }
        let high = deferred_survives(
            &mut deferred,
            self.parse_expr(binding_power::COMPARISON + 1),
        )?;
        let reduction = deferred.or_else(|| {
            (!is_allowed_in_comparison(&low))
                .then(|| self.error(low.span(), "Expression in BETWEEN must be parenthesized"))
        });
        if let Err(unparenthesized_not) = self.reject_unparenthesized_not(&high) {
            raise_deferred(reduction)?;
            return Err(unparenthesized_not);
        }

        let span = left.span().to(high.span());
        state.pending_reduction = reduction;
        state.left = NonassocLeft::Open;
        Ok(Expr::Between {
            operand: Box::new(left),
            low: Box::new(low),
            high: Box::new(high),
            negated,
            between_loc,
            span,
        })
    }

    #[inline(never)]
    fn parse_in(&mut self, left: Expr, mut deferred: Option<Error>) -> Result<Expr> {
        let negated = self.eat_keyword(kw!("not"));
        let in_loc = self.span();
        self.expect_keyword(kw!("in"))?;

        let hint = self.parse_optional_hint()?;
        let rhs = deferred_survives(
            &mut deferred,
            self.parse_predicate_rhs(PredicateKind::In, hint.is_some()),
        )?;
        self.finish_in_predicate(left, hint, rhs, negated, in_loc, deferred)
    }

    fn finish_in_predicate(
        &self,
        left: Expr,
        hint: Option<Hint>,
        (rhs, rhs_span): (PredicateRhs, Span),
        negated: bool,
        in_loc: Span,
        deferred: Option<Error>,
    ) -> Result<Expr> {
        let hint = if matches!(rhs, PredicateRhs::Unnest(_)) {
            let hint = self.keep_predicate_hint(hint, &rhs, "IN clause")?;
            raise_deferred(deferred)?;
            hint
        } else {
            raise_deferred(deferred)?;
            self.keep_predicate_hint(hint, &rhs, "IN clause")?
        };
        let span = left.span().to(rhs_span);
        Ok(Expr::In {
            operand: Box::new(left),
            hint,
            rhs,
            negated,
            in_loc,
            span,
        })
    }

    fn keep_predicate_hint(
        &self,
        hint: Option<Hint>,
        rhs: &PredicateRhs,
        clause: &str,
    ) -> Result<Option<Box<Hint>>> {
        let Some(hint) = hint else {
            return Ok(None);
        };
        let rejected = match rhs {
            PredicateRhs::Subquery(_) => return Ok(Some(Box::new(hint))),
            PredicateRhs::Unnest(_) => "UNNEST",
            PredicateRhs::List(_) => "value list",
        };
        Err(self.error(
            hint.span,
            format!("HINTs cannot be specified on {clause} with {rejected}"),
        ))
    }

    fn parse_predicate_rhs(
        &mut self,
        kind: PredicateKind,
        hinted: bool,
    ) -> Result<(PredicateRhs, Span)> {
        if self.at_keyword(kw!("unnest")) {
            return self.parse_predicate_unnest();
        }
        if matches!(kind, PredicateKind::In) && !hinted && self.at_token(&TokenKind::LBrace) {
            return self.parse_predicate_graph();
        }
        if !self.at_lparen() {
            let mut expected = vec![Expectation::Token("("), Expectation::Keyword("unnest")];
            if !hinted {
                expected.push(Expectation::Hint);
                if matches!(kind, PredicateKind::In) {
                    expected.push(Expectation::Token("{"));
                }
            }
            return Err(self.expected_one_of(&expected));
        }
        let query_rhs = self.at_predicate_rhs_query(kind, hinted);
        let lparen = self.bump();

        if let Some(extra_parenthesized) = query_rhs {
            let query = self.parse_query()?;
            let rparen = self.expect_token(&TokenKind::RParen)?;
            let span = lparen.to(rparen);
            return Ok((predicate_query_rhs(query, span, extra_parenthesized), span));
        }
        let list = self.comma_separated(|p| p.parse_expr(0))?;
        let rparen = if list.len() == 1 {
            self.expect_paren_after_single_expression()?
        } else {
            self.expect_list_close(ListCloser::Paren)?
        };
        Ok((PredicateRhs::List(list), lparen.to(rparen)))
    }

    fn parse_predicate_unnest(&mut self) -> Result<(PredicateRhs, Span)> {
        let unnest = self.parse_unnest_expression()?;
        let span = unnest.span;
        Ok((PredicateRhs::Unnest(Box::new(unnest)), span))
    }

    fn parse_predicate_graph(&mut self) -> Result<(PredicateRhs, Span)> {
        let query = self.parse_braced_graph_subquery()?;
        let span = query.span;
        Ok((PredicateRhs::Subquery(query), span))
    }

    fn at_predicate_rhs_query(&self, kind: PredicateKind, hinted: bool) -> Option<bool> {
        if matches!(kind, PredicateKind::In)
            && !hinted
            && !self.peek_query_head(1)
            && !self.peek_token(1, &TokenKind::LParen)
        {
            return None;
        }
        self.paren_opens_query(0).then(|| {
            matches!(kind, PredicateKind::Quantified) && self.at_extra_parenthesized_query(1)
        })
    }

    fn at_extra_parenthesized_query(&self, offset: usize) -> bool {
        self.peek_token(offset, &TokenKind::LParen)
            && self.paren_opens_query(offset)
            && matches!(
                self.peek_kind(self.past_matching_rparen(offset)),
                Some(TokenKind::RParen)
            )
    }

    #[inline(never)]
    fn parse_like(
        &mut self,
        left: Expr,
        mut deferred: Option<Error>,
        state: &mut PredicateState,
    ) -> Result<Expr> {
        let negated = self.eat_keyword(kw!("not"));
        let like_loc = self.span();
        self.expect_keyword(kw!("like"))?;

        if let Some(quantifier) = self.peek_quantifier(0) {
            let op = QuantifiedOp::Like { negated };
            state.left = NonassocLeft::Closed;
            state.pending_reduction = None;
            return self.parse_quantified(left, op, like_loc, quantifier, deferred);
        }
        let right = deferred_survives(
            &mut deferred,
            self.parse_expr(binding_power::COMPARISON + 1),
        )?;
        self.reject_unparenthesized_not(&right)?;

        let op = if negated {
            BinaryOp::NotLike
        } else {
            BinaryOp::Like
        };
        state.left = NonassocLeft::Open;
        state.pending_reduction = deferred;
        Ok(binary(op, left, right))
    }

    pub(super) fn peek_quantifier(&self, offset: usize) -> Option<AnySomeAll> {
        match self.peek_kind(offset) {
            Some(TokenKind::Keyword(id::ANY)) => Some(AnySomeAll::Any),
            Some(TokenKind::Keyword(id::SOME)) => Some(AnySomeAll::Some),
            Some(TokenKind::Keyword(id::ALL)) => Some(AnySomeAll::All),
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
        let (rhs, rhs_span) = deferred_survives(
            &mut deferred,
            self.parse_predicate_rhs(PredicateKind::Quantified, hint.is_some()),
        )?;
        raise_deferred(deferred)?;
        let clause = match op {
            QuantifiedOp::Compare(_) => "ANY/SOME/ALL clause",
            QuantifiedOp::Like { .. } => "LIKE clause",
        };
        let hint = self.keep_predicate_hint(hint, &rhs, clause)?;
        let span = left.span().to(rhs_span);
        Ok(Expr::Quantified {
            left: Box::new(left),
            op,
            op_loc,
            quantifier,
            quantifier_span,
            hint,
            rhs,
            span,
        })
    }

    pub(in crate::parser) fn parse_unnest_expression(&mut self) -> Result<UnnestExpression> {
        let start = self.expect_keyword(kw!("unnest"))?;
        self.expect_token(&TokenKind::LParen)?;
        if self.at_keyword(kw!("select")) {
            return Err(self.error_unprefixed(
                self.span(),
                "The argument to UNNEST is an expression, not a query; to use a query as an \
                 expression, the query must be wrapped with additional parentheses to make it a \
                 scalar subquery expression",
            ));
        }
        let mut args = vec![self.parse_expression_with_opt_alias()?];
        let mut array_zip_mode = None;
        while self.eat_token(&TokenKind::Comma) {
            if self.at_named_argument() {
                array_zip_mode = Some(Box::new(self.parse_named_argument()?));
                break;
            }
            args.push(self.parse_expression_with_opt_alias()?);
        }
        let close = if array_zip_mode.is_some() {
            self.expect_token(&TokenKind::RParen)?
        } else {
            self.expect_list_close(ListCloser::Paren)?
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
    #[rustfmt::skip]
    const CHAINS: &[(&str, &str)] = &[
        ("= 3", "\"=\""),
        ("LIKE 3", "keyword LIKE"),
        ("IN (3)", "keyword IN"),
        ("NOT IN (3)", "keyword NOT"),
        ("BETWEEN 3 AND 4", "keyword BETWEEN"),
        ("IS NULL", "keyword IS"),
    ];

    #[test]
    fn a_nonassoc_lookahead_rejects_a_chain_headed_by_is_distinct_from() {
        for (tail, unexpected) in CHAINS {
            let sql = format!("SELECT 1 IS DISTINCT FROM 2 {tail}");
            let err = crate::parser::parse(&sql).expect_err("the tier rejects");
            assert_eq!(
                err.upstream_string(),
                format!("ERROR: Syntax error: Unexpected {unexpected} [at 1:29]"),
                "for `{sql}`"
            );
        }
    }
}

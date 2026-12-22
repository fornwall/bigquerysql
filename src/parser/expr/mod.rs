mod braced;
mod call;
mod constructor;
mod literal;
mod predicate;
mod primary;

use super::Parser;
use crate::ast::*;
use crate::error::{Error, Result, Span};
use crate::lexer::keyword::{Keyword, kw};
use crate::lexer::token::TokenKind;
use predicate::Predicate;

/// How tightly each operator holds its operands: an operand extends over every operator
/// of higher binding power. `IS`, `BETWEEN`, `IN`, `LIKE` and their `NOT` forms bind like
/// the comparisons.
pub(in crate::parser) mod binding_power {
    pub(in crate::parser) const OR: u8 = 10;
    pub(in crate::parser) const AND: u8 = 20;
    pub(in crate::parser) const NOT: u8 = 30;
    pub(in crate::parser) const COMPARISON: u8 = 40;
    pub(in crate::parser) const BIT_OR: u8 = 42;
    pub(in crate::parser) const BIT_XOR: u8 = 44;
    pub(in crate::parser) const BIT_AND: u8 = 46;
    pub(in crate::parser) const SHIFT: u8 = 48;
    pub(in crate::parser) const ADDITIVE: u8 = 50;
    pub(in crate::parser) const CONCAT: u8 = 54;
    pub(in crate::parser) const MULTIPLICATIVE: u8 = 60;
    pub(in crate::parser) const UNARY: u8 = 70;
}

/// Where an expression is, for the few places that change what it may contain.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum ExprContext {
    /// Anywhere else.
    #[default]
    Plain,
    /// A `PIVOT` input column, which ends before a top-level `IN (`.
    SuppressTopLevelIn,
    /// A select-list item, which may end in `.*`.
    DotStarAllowed,
    /// The key of a braced constructor field.
    BracedFieldStart,
}

/// What the left operand of a comparison-level predicate allows, as GoogleSQL's grammar
/// makes these predicates nonassociative.
#[derive(Clone, Copy, PartialEq, Eq)]
enum NonassocLeft {
    /// The left operand is no predicate.
    None,
    /// A predicate ending in an operand, such as `a = b`: another predicate is unexpected.
    Open,
    /// A predicate ending in a keyword or parentheses, such as `a IS NULL` or `a IN (...)`:
    /// another predicate needs it parenthesized, and a postfix operator may follow it.
    Closed,
    /// A predicate GoogleSQL has already reduced to an expression, such as `a IS UNKNOWN`.
    Reduced,
}

struct PredicateState {
    left: NonassocLeft,
    pending_reduction: Option<Error>,
}

/// Reports an error held back until the rest of a construct had parsed, so that a syntax error
/// in it comes first.
fn raise_deferred(deferred: Option<Error>) -> Result<()> {
    deferred.map_or(Ok(()), Err)
}

/// An operator whose node the next operand of the same operator joins rather than nesting it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum VariadicOp {
    Concat,
    And,
    Or,
}

#[derive(Clone, Copy)]
enum InfixOperator {
    Binary(BinaryOp),
    Variadic(VariadicOp),
    Predicate(Predicate),
    /// `NOT DISTINCT`, which starts no predicate.
    NotDistinct,
}

fn binary(op: BinaryOp, left: Expr, right: Expr) -> Expr {
    Expr::Binary {
        span: left
            .span_with_parentheses()
            .to(right.span_with_parentheses()),
        op,
        left: Spine::new(left),
        right: Box::new(right),
    }
}

/// Applies `op` to `left` and `right`, or adds `right` to the operands of `left` if that is
/// an unparenthesized `op`.
fn variadic(op: VariadicOp, mut left: Expr, right: Expr, left_is_op: bool) -> Expr {
    let joined = left
        .span_with_parentheses()
        .to(right.span_with_parentheses());
    if left_is_op
        && let Expr::Concat { operands, span }
        | Expr::And {
            conjuncts: operands,
            span,
        }
        | Expr::Or {
            disjuncts: operands,
            span,
        } = &mut left
    {
        operands.push(right);
        *span = joined;
        return left;
    }
    let operands = vec![left, right];
    match op {
        VariadicOp::Concat => Expr::Concat {
            operands,
            span: joined,
        },
        VariadicOp::And => Expr::And {
            conjuncts: operands,
            span: joined,
        },
        VariadicOp::Or => Expr::Or {
            disjuncts: operands,
            span: joined,
        },
    }
}

impl Parser<'_> {
    /// Parses an expression in parentheses, and returns the span with them.
    pub(in crate::parser) fn parse_expr_in_parens(&mut self) -> Result<(Expr, Span)> {
        self.parenthesized(|p| p.parse_expr(0))
    }

    pub(super) fn parse_expr(&mut self, min_bp: u8) -> Result<Expr> {
        self.parse_expr_in(ExprContext::Plain, min_bp)
    }

    pub(super) fn parse_expr_in(&mut self, context: ExprContext, min_bp: u8) -> Result<Expr> {
        self.recurse(|p| {
            let left = p.parse_prefix(context)?;
            p.parse_infix_operators(left, context, min_bp)
        })
    }

    #[inline(never)]
    fn parse_infix_operators(
        &mut self,
        mut left: Expr,
        context: ExprContext,
        min_bp: u8,
    ) -> Result<Expr> {
        let mut state = PredicateState {
            left: NonassocLeft::None,
            pending_reduction: None,
        };
        let mut left_variadic = None;

        loop {
            let infix = self
                .peek_infix()
                .filter(|&(_, binding_power)| binding_power >= min_bp);
            if state.pending_reduction.is_some()
                && !matches!(
                    infix,
                    Some((InfixOperator::Predicate(_) | InfixOperator::NotDistinct, _))
                )
            {
                raise_deferred(state.pending_reduction.take())?;
            }
            let Some((operator, binding_power)) = infix else {
                return Ok(left);
            };
            match operator {
                InfixOperator::Predicate(predicate) => {
                    let deferred = self.nonassoc_left_error(state.left, predicate.name())?;
                    if predicate == Predicate::In
                        && context == ExprContext::SuppressTopLevelIn
                        && self.at_pair(kw::IN, TokenKind::LParen)
                    {
                        return Ok(left);
                    }
                    left = self.parse_predicate(left, predicate, deferred, &mut state)?;
                    left = self.suffix_closed_predicate(left, &mut state.left, context)?;
                    left_variadic = None;
                }
                InfixOperator::NotDistinct => {
                    if state.left == NonassocLeft::Open {
                        return Err(self.unexpected());
                    }
                    self.bump();
                    return Err(self.expected([kw::BETWEEN, kw::IN, kw::LIKE]));
                }
                InfixOperator::Binary(op) => {
                    let shift_loc = self.bump();
                    let right = self.parse_expr(binding_power + 1)?;
                    self.reject_unparenthesized_not(&right)?;
                    left = if matches!(op, BinaryOp::Shl | BinaryOp::Shr) {
                        Expr::BitwiseShift {
                            span: left
                                .span_with_parentheses()
                                .to(right.span_with_parentheses()),
                            op,
                            left: Spine::new(left),
                            right: Box::new(right),
                            shift_loc: Location { span: shift_loc },
                        }
                    } else {
                        binary(op, left, right)
                    };
                    state.left = NonassocLeft::None;
                    left_variadic = None;
                }
                InfixOperator::Variadic(op) => {
                    self.bump();
                    let right = self.parse_expr(binding_power + 1)?;
                    if op == VariadicOp::Concat {
                        self.reject_unparenthesized_not(&right)?;
                    }
                    left = variadic(op, left, right, left_variadic == Some(op));
                    state.left = NonassocLeft::None;
                    left_variadic = Some(op);
                }
            }
        }
    }

    fn suffix_closed_predicate(
        &mut self,
        expr: Expr,
        class: &mut NonassocLeft,
        context: ExprContext,
    ) -> Result<Expr> {
        if !matches!(class, NonassocLeft::Closed | NonassocLeft::Reduced) {
            return Ok(expr);
        }
        let before = self.mark();
        let expr = self.parse_postfix(expr, context)?;
        if self.mark() != before {
            *class = NonassocLeft::None;
        }
        Ok(expr)
    }

    fn nonassoc_left_error(
        &self,
        left_nonassoc: NonassocLeft,
        op_name: &str,
    ) -> Result<Option<Error>> {
        match left_nonassoc {
            NonassocLeft::None | NonassocLeft::Reduced => Ok(None),
            NonassocLeft::Open => Err(self.unexpected()),
            NonassocLeft::Closed => {
                let at = if self.at(kw::NOT) {
                    self.peek_span(1)
                } else {
                    self.span()
                };
                Ok(Some(self.error(
                    at,
                    format!("Expression to the left of {op_name} must be parenthesized"),
                )))
            }
        }
    }

    pub(super) fn reject_unparenthesized_not(&self, expr: &Expr) -> Result<()> {
        if matches!(
            expr,
            Expr::Unary {
                op: UnaryOp::Not,
                ..
            }
        ) {
            return Err(self.error(expr.span_with_parentheses(), "Unexpected keyword NOT"));
        }
        Ok(())
    }

    fn peek_infix(&self) -> Option<(InfixOperator, u8)> {
        let comparison = |op| {
            let predicate = Predicate::Comparison(op, self.peek_quantifier(1));
            (
                InfixOperator::Predicate(predicate),
                binding_power::COMPARISON,
            )
        };
        let binary = |op, binding_power| (InfixOperator::Binary(op), binding_power);
        let variadic = |op, binding_power| (InfixOperator::Variadic(op), binding_power);
        Some(match self.kind() {
            TokenKind::Keyword(keyword) => return self.peek_infix_keyword(keyword),
            TokenKind::Eq => comparison(BinaryOp::Eq),
            TokenKind::NotEq => comparison(BinaryOp::NotEq),
            TokenKind::NotEqAngle => comparison(BinaryOp::NotEqAngle),
            TokenKind::Lt => comparison(BinaryOp::Lt),
            TokenKind::LtEq => comparison(BinaryOp::LtEq),
            TokenKind::Gt => comparison(BinaryOp::Gt),
            TokenKind::GtEq => comparison(BinaryOp::GtEq),
            TokenKind::Pipe => binary(BinaryOp::BitOr, binding_power::BIT_OR),
            TokenKind::Caret => binary(BinaryOp::BitXor, binding_power::BIT_XOR),
            TokenKind::Amp => binary(BinaryOp::BitAnd, binding_power::BIT_AND),
            TokenKind::Shl => binary(BinaryOp::Shl, binding_power::SHIFT),
            TokenKind::Shr => binary(BinaryOp::Shr, binding_power::SHIFT),
            TokenKind::Plus => binary(BinaryOp::Add, binding_power::ADDITIVE),
            TokenKind::Minus => binary(BinaryOp::Sub, binding_power::ADDITIVE),
            TokenKind::Star => binary(BinaryOp::Mul, binding_power::MULTIPLICATIVE),
            TokenKind::Slash => binary(BinaryOp::Div, binding_power::MULTIPLICATIVE),
            TokenKind::ConcatOp => variadic(VariadicOp::Concat, binding_power::CONCAT),
            _ => return None,
        })
    }

    fn peek_infix_keyword(&self, keyword: Keyword) -> Option<(InfixOperator, u8)> {
        let predicate = match keyword {
            kw::AND => {
                return Some((InfixOperator::Variadic(VariadicOp::And), binding_power::AND));
            }
            kw::OR => return Some((InfixOperator::Variadic(VariadicOp::Or), binding_power::OR)),
            kw::IS => InfixOperator::Predicate(Predicate::Is),
            kw::NOT if self.at_nth(1, kw::DISTINCT) => InfixOperator::NotDistinct,
            _ => InfixOperator::Predicate(match (keyword, self.peek_kind(1)) {
                (kw::BETWEEN, _) | (kw::NOT, TokenKind::Keyword(kw::BETWEEN)) => Predicate::Between,
                (kw::IN, _) | (kw::NOT, TokenKind::Keyword(kw::IN)) => Predicate::In,
                (kw::LIKE, _) | (kw::NOT, TokenKind::Keyword(kw::LIKE)) => Predicate::Like,
                _ => return None,
            }),
        };
        Some((predicate, binding_power::COMPARISON))
    }

    /// Fails at an unparenthesized query where an expression belongs, which `subject` is.
    pub(super) fn reject_unparenthesized_query(&self, subject: &str) -> Result<()> {
        if !self.at(kw::SELECT) {
            return Ok(());
        }
        Err(self.error_unprefixed(
            self.span(),
            format!(
                "{subject} is an expression, not a query; to use a query as an expression, the \
                 query must be wrapped with additional parentheses to make it a scalar subquery \
                 expression"
            ),
        ))
    }
}

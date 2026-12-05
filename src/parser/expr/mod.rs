mod braced;
mod call;
mod constructor;
mod literal;
mod predicate;
mod primary;

pub(in crate::parser) use literal::IntLiteralContext;

use super::expected::Expectation;
use super::{Parser, raise_deferred};
use crate::ast::*;
use crate::error::{Error, Result, Span};
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;
use predicate::InfixPredicate;

pub(super) const COMPARISON_BINDING_POWER: u8 = 40;

const IS_BINDING_POWER: u8 = COMPARISON_BINDING_POWER;
const BETWEEN_BINDING_POWER: u8 = IS_BINDING_POWER;
const LIKE_BINDING_POWER: u8 = IS_BINDING_POWER;
const NOT_SPECIAL_BINDING_POWER: u8 = IS_BINDING_POWER;

const UNARY_PRECEDENCE: u8 = 70;

const UNARY_NOT_PRECEDENCE: u8 = 30;

const CONCAT_BINDING_POWER: u8 = 54;

const AND_BINDING_POWER: u8 = 20;

const OR_BINDING_POWER: u8 = 10;

pub(super) const AWAITING_BETWEEN_AND: &[Expectation] = &[
    Expectation::Keyword("and"),
    Expectation::Token("="),
    Expectation::Token("<>"),
    Expectation::Token(">"),
    Expectation::Token("<"),
    Expectation::Token(">="),
    Expectation::Token("<="),
    Expectation::Token("!="),
    Expectation::Keyword("like"),
    Expectation::Keyword("in"),
    Expectation::Keyword("between"),
    Expectation::Keyword("is"),
    Expectation::Keyword("not"),
    Expectation::Token("|"),
    Expectation::Token("^"),
    Expectation::Token("&"),
    Expectation::Token("<<"),
    Expectation::Token(">>"),
    Expectation::Token("+"),
    Expectation::Token("-"),
    Expectation::Token("||"),
    Expectation::Token("*"),
    Expectation::Token("/"),
];

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum ExprEntry {
    #[default]
    Plain,
    SuppressTopLevelIn,
    DotStarAllowed,
    BracedFieldStart,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum NonassocLeft {
    None,
    Open,
    Closed,
    Reduced,
}

struct PredicateState {
    left: NonassocLeft,
    pending_reduction: Option<Error>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OpenChain {
    None,
    Concat,
    And,
    Or,
}

#[derive(Clone, Copy)]
enum InfixOperator {
    Binary(BinaryOp),
    Chain(OpenChain),
}

impl InfixOperator {
    fn finish(self, left: Expr, right: Expr, op_loc: Span, previous: OpenChain) -> Expr {
        match self {
            Self::Binary(op) => binary_at(op, left, right, op_loc),
            Self::Chain(chain) => extend_chain(left, right, chain, previous),
        }
    }
}

fn binary(op: BinaryOp, left: Expr, right: Expr) -> Expr {
    Expr::Binary {
        span: left.span().to(right.span()),
        op,
        left: Spine::new(left),
        right: Box::new(right),
    }
}

fn binary_at(op: BinaryOp, left: Expr, right: Expr, op_loc: Span) -> Expr {
    if matches!(op, BinaryOp::Shl | BinaryOp::Shr) {
        Expr::BitwiseShift {
            span: left.span().to(right.span()),
            op,
            left: Spine::new(left),
            right: Box::new(right),
            shift_loc: op_loc,
        }
    } else {
        binary(op, left, right)
    }
}

fn extend_chain(mut left: Expr, right: Expr, chain: OpenChain, previous: OpenChain) -> Expr {
    let span = left.span().to(right.span());
    if previous == chain {
        let ((
            Expr::Concat {
                operands,
                span: node_span,
            },
            OpenChain::Concat,
        )
        | (
            Expr::And {
                conjuncts: operands,
                span: node_span,
            },
            OpenChain::And,
        )
        | (
            Expr::Or {
                disjuncts: operands,
                span: node_span,
            },
            OpenChain::Or,
        )) = (&mut left, chain)
        else {
            unreachable!("an open chain matches its expression");
        };
        operands.push(right);
        *node_span = span;
        left
    } else {
        let operands = vec![left, right];
        match chain {
            OpenChain::Concat => Expr::Concat { operands, span },
            OpenChain::And => Expr::And {
                conjuncts: operands,
                span,
            },
            OpenChain::Or => Expr::Or {
                disjuncts: operands,
                span,
            },
            OpenChain::None => unreachable!("only variadic operators extend a chain"),
        }
    }
}

impl Parser<'_> {
    pub(in crate::parser) fn parse_expr_in_parens(&mut self) -> Result<(Expr, Span)> {
        self.expect_token(&TokenKind::LParen)?;
        let expr = self.parse_expr(0)?;
        let close = self.expect_token(&TokenKind::RParen)?;
        Ok((expr, close))
    }

    pub(super) fn parse_expr(&mut self, min_bp: u8) -> Result<Expr> {
        self.parse_expr_entering(ExprEntry::Plain, min_bp)
    }

    pub(super) fn parse_expr_entering(&mut self, entry: ExprEntry, min_bp: u8) -> Result<Expr> {
        self.recurse(|p| p.parse_expr_at(entry, min_bp))
    }

    fn parse_expr_at(&mut self, entry: ExprEntry, min_bp: u8) -> Result<Expr> {
        let left = self.parse_prefix(entry)?;
        self.parse_infix_tail(left, entry, min_bp)
    }

    #[inline(never)]
    fn parse_infix_tail(&mut self, mut left: Expr, entry: ExprEntry, min_bp: u8) -> Result<Expr> {
        let allow_dot_star = entry == ExprEntry::DotStarAllowed;
        let mut predicate_state = PredicateState {
            left: NonassocLeft::None,
            pending_reduction: None,
        };
        let mut open_chain = OpenChain::None;

        loop {
            if predicate_state.pending_reduction.is_some()
                && !self.nonassoc_lookahead_preempts(min_bp)
            {
                raise_deferred(predicate_state.pending_reduction.take())?;
            }
            if let Some(predicate) = self.peek_infix_predicate() {
                if COMPARISON_BINDING_POWER < min_bp {
                    break;
                }
                let deferred = self.nonassoc_left_error(predicate_state.left, predicate.name())?;
                if predicate == InfixPredicate::In
                    && entry == ExprEntry::SuppressTopLevelIn
                    && self.at_reserved(kw!("in"))
                    && self.peek_token(1, &TokenKind::LParen)
                {
                    break;
                }
                left =
                    self.parse_infix_predicate(left, predicate, deferred, &mut predicate_state)?;
                left =
                    self.suffix_closed_predicate(left, &mut predicate_state.left, allow_dot_star)?;
                open_chain = OpenChain::None;
                continue;
            }
            if self.at_not_special(kw!("distinct")) {
                if NOT_SPECIAL_BINDING_POWER < min_bp {
                    break;
                }
                if predicate_state.left == NonassocLeft::Open {
                    return Err(self.unexpected());
                }
                self.bump();
                return Err(self.expected_one_of(&[
                    Expectation::Keyword("between"),
                    Expectation::Keyword("in"),
                    Expectation::Keyword("like"),
                ]));
            }
            let Some((op, bp)) = self.peek_associative_infix() else {
                break;
            };
            if bp < min_bp {
                break;
            }
            let op_loc = self.bump();
            let right = self.parse_expr(bp + 1)?;
            if !matches!(op, InfixOperator::Chain(OpenChain::And | OpenChain::Or)) {
                self.reject_unparenthesized_not(&right)?;
            }
            left = op.finish(left, right, op_loc, open_chain);
            predicate_state.left = NonassocLeft::None;
            open_chain = match op {
                InfixOperator::Binary(_) => {
                    predicate_state.pending_reduction = None;
                    OpenChain::None
                }
                InfixOperator::Chain(chain) => chain,
            };
        }

        Ok(left)
    }

    fn peek_associative_infix(&self) -> Option<(InfixOperator, u8)> {
        let (chain, bp) = if self.at_token(&TokenKind::ConcatOp) {
            (OpenChain::Concat, CONCAT_BINDING_POWER)
        } else if self.at_reserved(kw!("and")) {
            (OpenChain::And, AND_BINDING_POWER)
        } else if self.at_reserved(kw!("or")) {
            (OpenChain::Or, OR_BINDING_POWER)
        } else {
            return self
                .peek_infix()
                .map(|(op, bp)| (InfixOperator::Binary(op), bp));
        };
        Some((InfixOperator::Chain(chain), bp))
    }

    fn suffix_closed_predicate(
        &mut self,
        expr: Expr,
        class: &mut NonassocLeft,
        allow_dot_star: bool,
    ) -> Result<Expr> {
        if !matches!(class, NonassocLeft::Closed | NonassocLeft::Reduced) {
            return Ok(expr);
        }
        let before = self.mark();
        let expr = self.parse_postfix(expr, allow_dot_star)?;
        if self.consumed_since(before) {
            *class = NonassocLeft::None;
        }
        Ok(expr)
    }

    fn nonassoc_lookahead_preempts(&self, min_bp: u8) -> bool {
        COMPARISON_BINDING_POWER >= min_bp
            && (self.at_reserved(kw!("is"))
                || self.at_predicate_start(kw!("between"))
                || self.at_predicate_start(kw!("in"))
                || self.at_predicate_start(kw!("like"))
                || self.at_not_special(kw!("distinct"))
                || matches!(self.peek_infix(), Some((_, COMPARISON_BINDING_POWER))))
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
                let at = if self.at_reserved(kw!("not")) {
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
            return Err(self.error(expr.span(), "Unexpected keyword NOT"));
        }
        Ok(())
    }

    fn peek_infix(&self) -> Option<(BinaryOp, u8)> {
        Some(match self.kind() {
            TokenKind::Eq => (BinaryOp::Eq, COMPARISON_BINDING_POWER),
            TokenKind::NotEq => (BinaryOp::NotEq, COMPARISON_BINDING_POWER),
            TokenKind::NotEqAngle => (BinaryOp::NotEqAngle, COMPARISON_BINDING_POWER),
            TokenKind::Lt => (BinaryOp::Lt, COMPARISON_BINDING_POWER),
            TokenKind::LtEq => (BinaryOp::LtEq, COMPARISON_BINDING_POWER),
            TokenKind::Gt => (BinaryOp::Gt, COMPARISON_BINDING_POWER),
            TokenKind::GtEq => (BinaryOp::GtEq, COMPARISON_BINDING_POWER),
            TokenKind::Pipe => (BinaryOp::BitOr, 42),
            TokenKind::Caret => (BinaryOp::BitXor, 44),
            TokenKind::Amp => (BinaryOp::BitAnd, 46),
            TokenKind::Shl => (BinaryOp::Shl, 48),
            TokenKind::Shr => (BinaryOp::Shr, 48),
            TokenKind::Plus => (BinaryOp::Add, 50),
            TokenKind::Minus => (BinaryOp::Sub, 50),
            TokenKind::Star => (BinaryOp::Mul, 60),
            TokenKind::Slash => (BinaryOp::Div, 60),
            _ => return None,
        })
    }
}

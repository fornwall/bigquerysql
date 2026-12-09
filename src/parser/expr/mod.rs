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

/// Where an expression starts, for the few places that change what it may contain.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum ExprEntry {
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

/// The variadic operator, `||`, `AND` or `OR`, whose node the next operand of the same
/// operator joins rather than nesting it.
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
                if binding_power::COMPARISON < min_bp {
                    break;
                }
                let deferred = self.nonassoc_left_error(predicate_state.left, predicate.name())?;
                if predicate == InfixPredicate::In
                    && entry == ExprEntry::SuppressTopLevelIn
                    && self.at_keyword(kw!("in"))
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
                if binding_power::COMPARISON < min_bp {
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
            (OpenChain::Concat, binding_power::CONCAT)
        } else if self.at_keyword(kw!("and")) {
            (OpenChain::And, binding_power::AND)
        } else if self.at_keyword(kw!("or")) {
            (OpenChain::Or, binding_power::OR)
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
        binding_power::COMPARISON >= min_bp
            && (self.at_keyword(kw!("is"))
                || self.at_predicate_start(kw!("between"))
                || self.at_predicate_start(kw!("in"))
                || self.at_predicate_start(kw!("like"))
                || self.at_not_special(kw!("distinct"))
                || matches!(self.peek_infix(), Some((_, binding_power::COMPARISON))))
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
                let at = if self.at_keyword(kw!("not")) {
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
            TokenKind::Eq => (BinaryOp::Eq, binding_power::COMPARISON),
            TokenKind::NotEq => (BinaryOp::NotEq, binding_power::COMPARISON),
            TokenKind::NotEqAngle => (BinaryOp::NotEqAngle, binding_power::COMPARISON),
            TokenKind::Lt => (BinaryOp::Lt, binding_power::COMPARISON),
            TokenKind::LtEq => (BinaryOp::LtEq, binding_power::COMPARISON),
            TokenKind::Gt => (BinaryOp::Gt, binding_power::COMPARISON),
            TokenKind::GtEq => (BinaryOp::GtEq, binding_power::COMPARISON),
            TokenKind::Pipe => (BinaryOp::BitOr, binding_power::BIT_OR),
            TokenKind::Caret => (BinaryOp::BitXor, binding_power::BIT_XOR),
            TokenKind::Amp => (BinaryOp::BitAnd, binding_power::BIT_AND),
            TokenKind::Shl => (BinaryOp::Shl, binding_power::SHIFT),
            TokenKind::Shr => (BinaryOp::Shr, binding_power::SHIFT),
            TokenKind::Plus => (BinaryOp::Add, binding_power::ADDITIVE),
            TokenKind::Minus => (BinaryOp::Sub, binding_power::ADDITIVE),
            TokenKind::Star => (BinaryOp::Mul, binding_power::MULTIPLICATIVE),
            TokenKind::Slash => (BinaryOp::Div, binding_power::MULTIPLICATIVE),
            _ => return None,
        })
    }
}

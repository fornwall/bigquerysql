use super::cast::cast_operators_are_not_supported;
use super::literal::negated_literal;
use super::written_span;
use crate::analyzer::functions;
use crate::analyzer::types::{CoercionMode, coerce_null, explicit_lit, is_untyped_null};
use crate::analyzer::{Analyzer, Scope};
use crate::ast;
use crate::error::{AnalysisKind, Error, Result};
use crate::function::{BuiltinFunction, Function};
use crate::resolved as r;
use crate::types::Type;

impl Analyzer<'_> {
    pub(super) fn resolve_unary_expr(
        &mut self,
        op: ast::UnaryOp,
        operand: &ast::Expr,
        span: crate::Span,
        scope: &Scope,
    ) -> Result<r::Expr> {
        if matches!(op, ast::UnaryOp::Minus)
            && let ast::Expr::CastOperator {
                operand: cast_operand,
                ..
            } = operand
            && matches!(
                **cast_operand,
                ast::Expr::IntLiteral { .. } | ast::Expr::FloatLiteral { .. }
            )
        {
            return Err(cast_operators_are_not_supported(span));
        }
        if matches!(op, ast::UnaryOp::Minus)
            && let Some(mut folded) = negated_literal(operand, span)?
        {
            if let (
                r::Expr::Literal {
                    value: r::Value::Float64(_),
                    float_literal_id,
                    ..
                },
                ast::Expr::FloatLiteral { text, span },
            ) = (&mut folded, operand)
            {
                *float_literal_id = self.record_float_literal_image(*span, true, text);
            }
            return Ok(folded);
        }
        let inner = self.resolve_expr(operand, scope)?;
        self.resolve_unary(op, inner, written_span(operand), span)
    }

    fn resolve_unary(
        &mut self,
        op: ast::UnaryOp,
        inner: r::Expr,
        operand_span: crate::Span,
        span: crate::Span,
    ) -> Result<r::Expr> {
        let null_operand = reject_null_operands(op.symbol(), [(&inner, operand_span)]);
        let ty = inner.ty().clone();
        match op {
            ast::UnaryOp::Plus => {
                null_operand?;
                if ty.is_numeric() {
                    Ok(inner)
                } else {
                    Err(Error::type_mismatch(
                        Some(operand_span),
                        format!(
                            "Operands of + must be numeric type but was {}",
                            ty.short_type_name()
                        ),
                    ))
                }
            }
            ast::UnaryOp::IsUnknown | ast::UnaryOp::IsNotUnknown => {
                let inner = self.coerce_expr_to_type(
                    inner,
                    &Type::Bool,
                    CoercionMode::ImplicitCoercion,
                    Some(operand_span),
                    AnalysisKind::TypeMismatch,
                    &|_, found| {
                        format!(
                            "Operand of {} must be coercible to BOOL, but has type {found}",
                            op.symbol()
                        )
                    },
                )?;
                let inner = match inner {
                    r::Expr::Literal { value, ty, .. } => explicit_lit(value, ty),
                    other => other,
                };
                let call = self.resolve_operator(
                    BuiltinFunction::InternalIsNull,
                    vec![inner],
                    &|_| Some(operand_span),
                    span,
                )?;
                self.negate_if(matches!(op, ast::UnaryOp::IsNotUnknown), call, span)
            }
            ast::UnaryOp::Minus | ast::UnaryOp::Not | ast::UnaryOp::BitNot => {
                let name = match op {
                    ast::UnaryOp::Minus => BuiltinFunction::InternalUnaryMinus,
                    ast::UnaryOp::Not => BuiltinFunction::InternalNot,
                    _ => BuiltinFunction::InternalBitwiseNot,
                };
                let call =
                    self.resolve_operator(name, vec![inner], &|_| Some(operand_span), span)?;
                null_operand?;
                Ok(call)
            }
        }
    }

    pub(super) fn resolve_binary_expr(
        &mut self,
        op: ast::BinaryOp,
        left: &ast::Expr,
        right: &ast::Expr,
        span: crate::Span,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let lhs = self.resolve_expr(left, scope)?;
        let rhs = self.resolve_expr(right, scope)?;
        let spans = OperandSpans {
            left: written_span(left),
            right: written_span(right),
        };
        self.resolve_binary(op, lhs, rhs, spans, span)
    }

    pub(super) fn resolve_logical_expr(
        &mut self,
        op: ast::BinaryOp,
        operands: &[ast::Expr],
        scope: &Scope,
    ) -> Result<r::Expr> {
        let written: Vec<r::Expr> = operands
            .iter()
            .map(|o| self.resolve_expr(o, scope))
            .collect::<Result<_>>()?;
        let env = self.fold_env();
        let resolved: Vec<r::Expr> = written
            .into_iter()
            .map(|o| coerce_null(o, &Type::Bool, env))
            .collect();
        let span = operands[0].span().to(operands[operands.len() - 1].span());
        let name = if matches!(op, ast::BinaryOp::And) {
            BuiltinFunction::InternalAnd
        } else {
            BuiltinFunction::InternalOr
        };
        self.resolve_operator(
            name,
            resolved,
            &|index| operands.get(index).map(written_span),
            span,
        )
    }

    pub(super) fn resolve_shift_expr(
        &mut self,
        op: ast::BinaryOp,
        left: &ast::Expr,
        right: &ast::Expr,
        shift_loc: crate::Span,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let value = self.resolve_expr(left, scope)?;
        let amount = self.resolve_expr(right, scope)?;
        let env = self.fold_env();
        let value = coerce_null(value, &Type::Int64, env);
        let amount = coerce_null(amount, &Type::Int64, env);
        functions::check_shift_first_argument(op.symbol(), &value, shift_loc)?;
        let name = if matches!(op, ast::BinaryOp::Shl) {
            BuiltinFunction::InternalBitwiseLeftShift
        } else {
            BuiltinFunction::InternalBitwiseRightShift
        };
        let spans = OperandSpans {
            left: written_span(left),
            right: written_span(right),
        };
        self.resolve_operator(
            name,
            vec![value, amount],
            &|index| spans.at(index),
            shift_loc,
        )
    }

    fn resolve_binary_operator_over_non_null_operands(
        &mut self,
        name: BuiltinFunction,
        op_sql: &str,
        lhs: r::Expr,
        rhs: r::Expr,
        spans: OperandSpans,
        span: crate::Span,
    ) -> Result<r::Expr> {
        let null_operands = reject_null_operands(op_sql, [(&lhs, spans.left), (&rhs, spans.right)]);
        let call = self.resolve_operator(name, vec![lhs, rhs], &|index| spans.at(index), span)?;
        null_operands?;
        Ok(call)
    }

    fn resolve_binary(
        &mut self,
        op: ast::BinaryOp,
        lhs: r::Expr,
        rhs: r::Expr,
        spans: OperandSpans,
        span: crate::Span,
    ) -> Result<r::Expr> {
        use ast::BinaryOp::*;
        match op {
            Add | Sub | Mul | Div | Eq | NotEq | NotEqAngle | Lt | LtEq | Gt | GtEq => self
                .resolve_binary_operator_over_non_null_operands(
                    binary_operator_function(op)
                        .expect("the arm admits only arithmetic and comparison operators"),
                    op.symbol(),
                    lhs,
                    rhs,
                    spans,
                    span,
                ),
            And | Or => unreachable!("AND/OR are resolved via resolve_logical_expr"),
            Is | IsNot => {
                let name = match &rhs {
                    r::Expr::Literal {
                        value: r::Value::Null,
                        ..
                    } => BuiltinFunction::InternalIsNull,
                    r::Expr::Literal {
                        value: r::Value::Bool(true),
                        ..
                    } => BuiltinFunction::InternalIsTrue,
                    r::Expr::Literal {
                        value: r::Value::Bool(false),
                        ..
                    } => BuiltinFunction::InternalIsFalse,
                    _ => unreachable!("the parser admits only NULL / TRUE / FALSE after IS"),
                };
                let inner = self.resolve_operator(name, vec![lhs], &|_| Some(spans.left), span)?;
                self.negate_if(matches!(op, IsNot), inner, span)
            }
            IsSourceOf | IsNotSourceOf | IsDestinationOf | IsNotDestinationOf => {
                Err(Error::unsupported(format!(
                    "`{}` resolution (property-graph catalog not ported)",
                    op.symbol()
                )))
            }
            IsDistinctFrom | IsNotDistinctFrom => {
                let name = if matches!(op, IsNotDistinctFrom) {
                    BuiltinFunction::InternalIsNotDistinctFrom
                } else {
                    BuiltinFunction::InternalIsDistinctFrom
                };
                self.resolve_operator(name, vec![lhs, rhs], &|index| spans.at(index), span)
            }
            Like | NotLike => {
                let inner = self.resolve_binary_operator_over_non_null_operands(
                    BuiltinFunction::InternalLike,
                    op.symbol(),
                    lhs,
                    rhs,
                    spans,
                    span,
                )?;
                self.negate_if(matches!(op, NotLike), inner, span)
            }
            BitAnd => self.resolve_bitwise_operator(
                BuiltinFunction::InternalBitwiseAnd,
                op,
                lhs,
                rhs,
                spans,
                span,
            ),
            BitOr => self.resolve_bitwise_operator(
                BuiltinFunction::InternalBitwiseOr,
                op,
                lhs,
                rhs,
                spans,
                span,
            ),
            BitXor => self.resolve_bitwise_operator(
                BuiltinFunction::InternalBitwiseXor,
                op,
                lhs,
                rhs,
                spans,
                span,
            ),
            Shl | Shr => unreachable!("shift operators are resolved via BitwiseShift"),
        }
    }

    fn resolve_bitwise_operator(
        &mut self,
        name: BuiltinFunction,
        op: ast::BinaryOp,
        lhs: r::Expr,
        rhs: r::Expr,
        spans: OperandSpans,
        span: crate::Span,
    ) -> Result<r::Expr> {
        functions::check_bitwise_same_type(op.symbol(), &lhs, &rhs, span)?;
        self.resolve_binary_operator_over_non_null_operands(
            name,
            op.symbol(),
            lhs,
            rhs,
            spans,
            span,
        )
    }

    pub(super) fn resolve_concat_expr(
        &mut self,
        operands: &[ast::Expr],
        span: crate::Span,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let resolved: Vec<r::Expr> = operands
            .iter()
            .map(|o| self.resolve_expr(o, scope))
            .collect::<Result<_>>()?;
        let null_operands =
            reject_null_operands("||", resolved.iter().zip(operands.iter().map(written_span)));
        let mut call = self.resolve_operator(
            BuiltinFunction::InternalConcatOp,
            resolved,
            &|index| operands.get(index).map(written_span),
            span,
        )?;
        null_operands?;
        let r::Expr::FunctionCall { function, ty, .. } = &mut call else {
            unreachable!("`resolve_operator` builds a FunctionCall");
        };
        *function = Function::Builtin(if matches!(ty, Type::Array(_)) {
            BuiltinFunction::ArrayConcat
        } else {
            BuiltinFunction::Concat
        });
        Ok(call)
    }
}

#[derive(Clone, Copy)]
struct OperandSpans {
    left: crate::Span,
    right: crate::Span,
}

impl OperandSpans {
    fn at(self, index: usize) -> Option<crate::Span> {
        match index {
            0 => Some(self.left),
            1 => Some(self.right),
            _ => None,
        }
    }
}

fn reject_null_operands<'e>(
    op_sql: &str,
    operands: impl IntoIterator<Item = (&'e r::Expr, crate::Span)>,
) -> Result<()> {
    for (operand, span) in operands {
        if is_untyped_null(operand) {
            return Err(Error::type_mismatch(
                Some(span),
                format!("Operands of {op_sql} cannot be literal NULL"),
            ));
        }
    }
    Ok(())
}

pub(in crate::analyzer) fn binary_operator_function(op: ast::BinaryOp) -> Option<BuiltinFunction> {
    Some(match op {
        ast::BinaryOp::Add => BuiltinFunction::InternalAdd,
        ast::BinaryOp::Sub => BuiltinFunction::InternalSubtract,
        ast::BinaryOp::Mul => BuiltinFunction::InternalMultiply,
        ast::BinaryOp::Div => BuiltinFunction::InternalDivide,
        ast::BinaryOp::Eq => BuiltinFunction::InternalEqual,
        ast::BinaryOp::NotEq | ast::BinaryOp::NotEqAngle => BuiltinFunction::InternalNotEqual,
        ast::BinaryOp::Lt => BuiltinFunction::InternalLess,
        ast::BinaryOp::LtEq => BuiltinFunction::InternalLessOrEqual,
        ast::BinaryOp::Gt => BuiltinFunction::InternalGreater,
        ast::BinaryOp::GtEq => BuiltinFunction::InternalGreaterOrEqual,
        _ => return None,
    })
}

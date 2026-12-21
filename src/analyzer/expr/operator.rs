use super::cast::cast_operators_are_not_supported;
use crate::analyzer::functions;
use crate::analyzer::types::{CoercionMode, coerce_null, explicit_lit, is_untyped_null};
use crate::analyzer::{Analyzer, Scope};
use crate::ast::{self, BinaryOp, UnaryOp};
use crate::error::{AnalysisKind, Error, Result, Span};
use crate::function::{BuiltinFunction, Function};
use crate::resolved as r;
use crate::types::Type;

impl Analyzer<'_> {
    pub(super) fn resolve_unary_expr(
        &mut self,
        op: UnaryOp,
        operand: &ast::Expr,
        span: Span,
        scope: &Scope,
    ) -> Result<r::Expr> {
        if matches!(op, UnaryOp::Minus) {
            if let ast::Expr::CastOperator { operand, .. } = operand
                && matches!(
                    **operand,
                    ast::Expr::IntLiteral { .. } | ast::Expr::FloatLiteral { .. }
                )
            {
                return Err(cast_operators_are_not_supported(span));
            }
            if let Some(literal) = self.resolve_number_literal(operand, true, span)? {
                return Ok(literal);
            }
        }
        let inner = self.resolve_expr(operand, scope)?;
        self.resolve_unary(op, inner, operand, span)
    }

    fn resolve_unary(
        &mut self,
        op: UnaryOp,
        inner: r::Expr,
        operand: &ast::Expr,
        span: Span,
    ) -> Result<r::Expr> {
        let mut null_operand = check_no_null_operand(op.symbol(), [(&inner, operand)]);
        let (function, inner) = match op {
            UnaryOp::Plus => {
                null_operand?;
                if inner.ty().is_numeric() {
                    return Ok(inner);
                }
                return Err(Error::type_mismatch(
                    Some(operand.span()),
                    format!(
                        "Operands of + must be numeric type but was {}",
                        inner.ty().short_type_name()
                    ),
                ));
            }
            UnaryOp::IsUnknown | UnaryOp::IsNotUnknown => {
                null_operand = Ok(());
                let inner = self.coerce_expr_to_type(
                    inner,
                    &Type::Bool,
                    CoercionMode::ImplicitCoercion,
                    Some(operand.span()),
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
                (BuiltinFunction::InternalIsNull, inner)
            }
            UnaryOp::Minus => (BuiltinFunction::InternalUnaryMinus, inner),
            UnaryOp::Not => (BuiltinFunction::InternalNot, inner),
            UnaryOp::BitNot => (BuiltinFunction::InternalBitwiseNot, inner),
        };
        let call = self.resolve_operator(function, vec![inner], [operand], span)?;
        null_operand?;
        self.negate_if(matches!(op, UnaryOp::IsNotUnknown), call, span)
    }

    pub(super) fn resolve_binary_expr(
        &mut self,
        op: BinaryOp,
        left: &ast::Expr,
        right: &ast::Expr,
        span: Span,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let lhs = self.resolve_expr(left, scope)?;
        let rhs = self.resolve_expr(right, scope)?;
        self.resolve_binary(op, [lhs, rhs], [left, right], span)
    }

    fn resolve_binary(
        &mut self,
        op: BinaryOp,
        args: [r::Expr; 2],
        operands: [&ast::Expr; 2],
        span: Span,
    ) -> Result<r::Expr> {
        use BinaryOp::*;
        let function = match (op, &args[1]) {
            (IsSourceOf | IsNotSourceOf | IsDestinationOf | IsNotDestinationOf, _) => {
                return Err(Error::unsupported(format!(
                    "`{}` resolution (property-graph catalog not ported)",
                    op.symbol()
                )));
            }
            (Is | IsNot, r::Expr::Literal { value, .. }) => match value {
                r::Value::Bool(true) => BuiltinFunction::InternalIsTrue,
                r::Value::Bool(false) => BuiltinFunction::InternalIsFalse,
                _ => BuiltinFunction::InternalIsNull,
            },
            _ => binary_operator_function(op).expect("only NULL, TRUE or FALSE follows IS"),
        };
        if matches!(op, BitAnd | BitOr | BitXor) {
            functions::check_bitwise_same_type(op.symbol(), &args[0], &args[1], span)?;
        }
        let null_operands = match op {
            Is | IsNot | IsDistinctFrom | IsNotDistinctFrom => Ok(()),
            _ => check_no_null_operand(op.symbol(), args.iter().zip(operands)),
        };
        let mut args = Vec::from(args);
        if matches!(op, Is | IsNot) {
            args.pop();
        }
        let call = self.resolve_operator(function, args, operands, span)?;
        null_operands?;
        self.negate_if(matches!(op, IsNot | NotLike), call, span)
    }

    pub(super) fn resolve_logical_expr(
        &mut self,
        op: BinaryOp,
        operands: &[ast::Expr],
        scope: &Scope,
    ) -> Result<r::Expr> {
        let args = self.resolve_exprs(operands, scope)?;
        let env = self.fold_env();
        let args = args
            .into_iter()
            .map(|arg| coerce_null(arg, &Type::Bool, env))
            .collect();
        let span = operands[0]
            .span_with_parentheses()
            .to(operands[operands.len() - 1].span_with_parentheses());
        let function = binary_operator_function(op).expect("AND and OR are operators");
        self.resolve_operator(function, args, operands, span)
    }

    pub(super) fn resolve_shift_expr(
        &mut self,
        op: BinaryOp,
        left: &ast::Expr,
        right: &ast::Expr,
        shift_loc: Span,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let value = self.resolve_expr(left, scope)?;
        let amount = self.resolve_expr(right, scope)?;
        let args = [value, amount].map(|arg| coerce_null(arg, &Type::Int64, self.fold_env()));
        functions::check_shift_first_argument(op.symbol(), &args[0], shift_loc)?;
        let function = binary_operator_function(op).expect("`<<` and `>>` are operators");
        self.resolve_operator(function, args.into(), [left, right], shift_loc)
    }

    pub(super) fn resolve_concat_expr(
        &mut self,
        operands: &[ast::Expr],
        span: Span,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let args = self.resolve_exprs(operands, scope)?;
        let null_operands = check_no_null_operand("||", args.iter().zip(operands));
        let mut call =
            self.resolve_operator(BuiltinFunction::InternalConcatOp, args, operands, span)?;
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

fn check_no_null_operand<'e>(
    op_sql: &str,
    operands: impl IntoIterator<Item = (&'e r::Expr, &'e ast::Expr)>,
) -> Result<()> {
    match operands.into_iter().find(|(arg, _)| is_untyped_null(arg)) {
        Some((_, operand)) => Err(Error::type_mismatch(
            Some(operand.span()),
            format!("Operands of {op_sql} cannot be literal NULL"),
        )),
        None => Ok(()),
    }
}

/// The function `op` calls, or `None` for `IS`, whose right operand decides it, and for the
/// graph operators.
pub(in crate::analyzer) fn binary_operator_function(op: BinaryOp) -> Option<BuiltinFunction> {
    Some(match op {
        BinaryOp::Add => BuiltinFunction::InternalAdd,
        BinaryOp::Sub => BuiltinFunction::InternalSubtract,
        BinaryOp::Mul => BuiltinFunction::InternalMultiply,
        BinaryOp::Div => BuiltinFunction::InternalDivide,
        BinaryOp::Eq => BuiltinFunction::InternalEqual,
        BinaryOp::NotEq | BinaryOp::NotEqAngle => BuiltinFunction::InternalNotEqual,
        BinaryOp::Lt => BuiltinFunction::InternalLess,
        BinaryOp::LtEq => BuiltinFunction::InternalLessOrEqual,
        BinaryOp::Gt => BuiltinFunction::InternalGreater,
        BinaryOp::GtEq => BuiltinFunction::InternalGreaterOrEqual,
        BinaryOp::And => BuiltinFunction::InternalAnd,
        BinaryOp::Or => BuiltinFunction::InternalOr,
        BinaryOp::Like | BinaryOp::NotLike => BuiltinFunction::InternalLike,
        BinaryOp::IsDistinctFrom => BuiltinFunction::InternalIsDistinctFrom,
        BinaryOp::IsNotDistinctFrom => BuiltinFunction::InternalIsNotDistinctFrom,
        BinaryOp::BitAnd => BuiltinFunction::InternalBitwiseAnd,
        BinaryOp::BitOr => BuiltinFunction::InternalBitwiseOr,
        BinaryOp::BitXor => BuiltinFunction::InternalBitwiseXor,
        BinaryOp::Shl => BuiltinFunction::InternalBitwiseLeftShift,
        BinaryOp::Shr => BuiltinFunction::InternalBitwiseRightShift,
        BinaryOp::Is
        | BinaryOp::IsNot
        | BinaryOp::IsSourceOf
        | BinaryOp::IsNotSourceOf
        | BinaryOp::IsDestinationOf
        | BinaryOp::IsNotDestinationOf => return None,
    })
}

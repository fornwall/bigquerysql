use super::cast::cast_operators_are_not_supported;
use crate::analyzer::expr::CallArguments;
use crate::analyzer::functions;
use crate::analyzer::types::{coerce_null, is_untyped_null};
use crate::analyzer::{Analyzer, Scope};
use crate::ast::{self, BinaryOp, UnaryOp};
use crate::error::{Error, Result, Span};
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
        let is_unknown = matches!(op, UnaryOp::IsUnknown | UnaryOp::IsNotUnknown);
        let operands = CallArguments::new(Some(operand), &[]);
        let null_operand = if is_unknown {
            Ok(())
        } else {
            check_no_null_operand(op.symbol(), std::slice::from_ref(&inner), operands)
        };
        let Some(function) = unary_operator_function(op) else {
            null_operand?;
            if inner.ty().is_numeric() {
                return Ok(inner);
            }
            return Err(Error::type_mismatch(
                operand.span(),
                format!(
                    "Operands of + must be numeric type but was {}",
                    inner.ty().short_type_name()
                ),
            ));
        };
        let inner = if is_unknown {
            let inner =
                self.coerce_expr_to_type(inner, &Type::Bool, Some(operand.span()), &|_, found| {
                    format!(
                        "Operand of {} must be coercible to BOOL, but has type {found}",
                        op.symbol()
                    )
                })?;
            match inner {
                r::Expr::Literal { value, ty, .. } => r::Expr::typed_literal(value, ty),
                other => other,
            }
        } else {
            inner
        };
        let call = self.resolve_operator(function, vec![inner], operands.into(), span)?;
        null_operand?;
        self.negate_if(matches!(op, UnaryOp::IsNotUnknown), call, span)
    }

    /// Resolves a binary operator and those its left operand nests, as in `a + b + c`, in a loop.
    pub(super) fn resolve_binary_expr(
        &mut self,
        mut operator: (BinaryOp, [&ast::Expr; 2], Span),
        scope: &Scope,
    ) -> Result<r::Expr> {
        let mut enclosing = Vec::new();
        while let ast::Expr::Binary {
            op,
            left,
            right,
            span,
        } = operator.1[0]
        {
            enclosing.push(operator);
            operator = (*op, [left, right], *span);
        }
        let mut result = self.resolve_operand_below(enclosing.len(), operator.1[0], scope)?;
        loop {
            let (op, operands, span) = operator;
            let right = self.resolve_operand_below(enclosing.len(), operands[1], scope)?;
            result = self.resolve_binary(op, [result, right], operands, span)?;
            match enclosing.pop() {
                Some(next) => operator = next,
                None => return Ok(result),
            }
        }
    }

    fn resolve_operand_below(
        &mut self,
        operators: usize,
        operand: &ast::Expr,
        scope: &Scope,
    ) -> Result<r::Expr> {
        self.recursion.expr_depth += operators;
        let resolved = self.resolve_expr(operand, scope);
        self.recursion.expr_depth -= operators;
        resolved
    }

    fn resolve_binary(
        &mut self,
        op: BinaryOp,
        args: [r::Expr; 2],
        operands: [&ast::Expr; 2],
        span: Span,
    ) -> Result<r::Expr> {
        use BinaryOp::*;
        let function = binary_operator_function(op, operands[1]);
        let operands = CallArguments::pair(operands[0], operands[1]);
        if matches!(op, BitAnd | BitOr | BitXor) {
            functions::check_bitwise_same_type(op.symbol(), &args[0], &args[1], span)?;
        }
        let null_operands = match op {
            Is | IsNot | IsDistinctFrom | IsNotDistinctFrom => Ok(()),
            _ => check_no_null_operand(op.symbol(), &args, operands),
        };
        let mut args = Vec::from(args);
        if matches!(op, Is | IsNot) {
            args.pop();
        }
        let call = self.resolve_operator(function, args, operands.into(), span)?;
        null_operands?;
        let negated = matches!(op, IsNot | NotLike | IsNotSourceOf | IsNotDestinationOf);
        self.negate_if(negated, call, span)
    }

    pub(super) fn resolve_logical_expr(
        &mut self,
        op: BinaryOp,
        operands: &[ast::Expr],
        scope: &Scope,
    ) -> Result<r::Expr> {
        let arguments = CallArguments::new(None, operands);
        let args = self.resolve_arguments(arguments, scope)?;
        let env = self.fold_env();
        let args = args
            .into_iter()
            .map(|arg| coerce_null(arg, &Type::Bool, env))
            .collect();
        let last = &operands[operands.len() - 1];
        let function = binary_operator_function(op, last);
        let span = operands[0]
            .span_with_parentheses()
            .to(last.span_with_parentheses());
        self.resolve_operator(function, args, arguments.into(), span)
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
        let function = binary_operator_function(op, right);
        let operands = CallArguments::pair(left, right);
        self.resolve_operator(function, args.into(), operands.into(), shift_loc)
    }

    pub(super) fn resolve_concat_expr(
        &mut self,
        operands: &[ast::Expr],
        span: Span,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let operands = CallArguments::new(None, operands);
        let args = self.resolve_arguments(operands, scope)?;
        let null_operands = check_no_null_operand("||", &args, operands);
        let mut call = self.resolve_operator(
            BuiltinFunction::InternalConcatOp,
            args,
            operands.into(),
            span,
        )?;
        null_operands?;
        let r::Expr::FunctionCall { function, ty, .. } = &mut call else {
            unreachable!("`resolve_operator` builds a FunctionCall");
        };
        *function = Function::Builtin(match ty {
            Type::Array(_) => BuiltinFunction::ArrayConcat,
            Type::GraphPath(_) => BuiltinFunction::InternalPathConcat,
            _ => BuiltinFunction::Concat,
        });
        Ok(call)
    }
}

fn check_no_null_operand(
    op_sql: &str,
    args: &[r::Expr],
    operands: CallArguments<'_>,
) -> Result<()> {
    let null = args.iter().position(is_untyped_null);
    match null.and_then(|index| operands.get(index)) {
        Some(operand) => Err(Error::type_mismatch(
            operand.span(),
            format!("Operands of {op_sql} cannot be literal NULL"),
        )),
        None => Ok(()),
    }
}

/// The function `op` calls, or `None` for a unary plus.
pub(crate) fn unary_operator_function(op: UnaryOp) -> Option<BuiltinFunction> {
    match op {
        UnaryOp::Plus => None,
        UnaryOp::Minus => Some(BuiltinFunction::InternalUnaryMinus),
        UnaryOp::Not => Some(BuiltinFunction::InternalNot),
        UnaryOp::BitNot => Some(BuiltinFunction::InternalBitwiseNot),
        UnaryOp::IsUnknown | UnaryOp::IsNotUnknown => Some(BuiltinFunction::InternalIsNull),
    }
}

/// The function `op` calls.
pub(crate) fn binary_operator_function(op: BinaryOp, right: &ast::Expr) -> BuiltinFunction {
    match op {
        BinaryOp::Is | BinaryOp::IsNot => match right {
            ast::Expr::BoolLiteral { value: true, .. } => BuiltinFunction::InternalIsTrue,
            ast::Expr::BoolLiteral { value: false, .. } => BuiltinFunction::InternalIsFalse,
            _ => BuiltinFunction::InternalIsNull,
        },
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
        BinaryOp::IsSourceOf | BinaryOp::IsNotSourceOf => BuiltinFunction::InternalIsSourceNode,
        BinaryOp::IsDestinationOf | BinaryOp::IsNotDestinationOf => {
            BuiltinFunction::InternalIsDestNode
        }
    }
}

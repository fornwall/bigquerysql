use super::{written_span, written_spans};
use crate::analyzer::functions;
use crate::analyzer::types::{
    add_cast_or_convert_literal, coerce_null, is_untyped_argument, is_untyped_parameter, lit,
    supports_equality, unify_operands,
};
use crate::analyzer::{Analyzer, Scope};
use crate::ast;
use crate::error::{Error, Result};
use crate::function::BuiltinFunction;
use crate::resolved as r;
use crate::types::Type;

struct CaseOperands {
    operand: Option<r::Expr>,
    whens: Vec<r::Expr>,
    thens: Vec<r::Expr>,
    otherwise: r::Expr,
}

impl Analyzer<'_> {
    pub(super) fn resolve_between_expr(
        &mut self,
        operand: &ast::Expr,
        low: &ast::Expr,
        high: &ast::Expr,
        negated: bool,
        between_loc: crate::Span,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let args = vec![
            self.resolve_expr(operand, scope)?,
            self.resolve_expr(low, scope)?,
            self.resolve_expr(high, scope)?,
        ];
        let spans = written_spans([operand, low, high]);
        let inner = self.resolve_operator(
            BuiltinFunction::InternalBetween,
            args,
            &|index| spans.get(index).copied(),
            between_loc,
        )?;
        self.negate_if(negated, inner, between_loc)
    }

    pub(super) fn resolve_in_expr(
        &mut self,
        operand: &ast::Expr,
        rhs: &ast::PredicateRhs,
        negated: bool,
        in_loc: crate::Span,
        scope: &Scope,
        hint: Option<&ast::Hint>,
    ) -> Result<r::Expr> {
        let list = match rhs {
            ast::PredicateRhs::List(list) => list,
            ast::PredicateRhs::Subquery(query) => {
                return self.resolve_in_subquery(operand, query, hint, negated, in_loc, scope);
            }
            ast::PredicateRhs::Unnest(unnest) => {
                return self.resolve_in_unnest(operand, unnest, negated, in_loc, scope);
            }
        };
        let mut args: Vec<r::Expr> = vec![self.resolve_expr(operand, scope)?];
        for elem in list {
            args.push(self.resolve_expr(elem, scope)?);
        }
        let spans = written_spans(std::iter::once(operand).chain(list));
        let inner = self.resolve_operator(
            BuiltinFunction::InternalIn,
            args,
            &|index| spans.get(index).copied(),
            in_loc,
        )?;
        self.negate_if(negated, inner, in_loc)
    }

    fn resolve_in_unnest(
        &mut self,
        operand: &ast::Expr,
        unnest: &ast::UnnestExpression,
        negated: bool,
        in_loc: crate::Span,
        scope: &Scope,
    ) -> Result<r::Expr> {
        self.validate_unnest_single_expression(unnest, "IN operator")?;
        let args = vec![
            self.resolve_expr(operand, scope)?,
            self.resolve_expr(&unnest.args[0].expr, scope)?,
        ];
        let element = match args[1].ty() {
            _ if is_untyped_parameter(&args[1]) => None,
            Type::Array(element) => Some(element),
            _ => {
                return Err(Error::type_mismatch(
                    Some(in_loc),
                    format!(
                        "Second argument of IN UNNEST must be an array but was {}",
                        functions::argument_user_facing_name(&args[1])
                    ),
                ));
            }
        };
        if !supports_equality(args[0].ty()) {
            return Err(Error::no_matching_signature(
                Some(in_loc),
                format!(
                    "First argument to IN UNNEST of type {} does not support equality comparison",
                    functions::argument_debug_string(&args[0])
                ),
            ));
        }
        if element.is_some_and(|element| !supports_equality(element)) {
            return Err(Error::no_matching_signature(
                Some(in_loc),
                format!(
                    "Second argument to IN UNNEST of type {} is not supported because array \
                     element type is not equality comparable",
                    functions::argument_debug_string(&args[1])
                ),
            ));
        }
        let spans = written_spans([operand, &unnest.args[0].expr]);
        let inner = self.resolve_operator(
            BuiltinFunction::InternalInArray,
            args,
            &|index| spans.get(index).copied(),
            in_loc,
        )?;
        self.negate_if(negated, inner, in_loc)
    }

    pub(super) fn resolve_case(
        &mut self,
        operand: Option<&ast::Expr>,
        when_thens: &[(ast::Expr, ast::Expr)],
        else_result: Option<&ast::Expr>,
        span: crate::Span,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let operand_resolved = operand.map(|o| self.resolve_expr(o, scope)).transpose()?;
        let mut whens: Vec<r::Expr> = Vec::with_capacity(when_thens.len());
        let mut thens: Vec<r::Expr> = Vec::with_capacity(when_thens.len());
        for (when, then) in when_thens {
            whens.push(self.resolve_expr(when, scope)?);
            thens.push(self.resolve_expr(then, scope)?);
        }
        let else_resolved = match else_result {
            Some(e) => self.resolve_expr(e, scope)?,
            None => lit(r::Value::Null, Type::Int64),
        };
        self.finish_case(
            operand,
            when_thens,
            else_result,
            span,
            CaseOperands {
                operand: operand_resolved,
                whens,
                thens,
                otherwise: else_resolved,
            },
        )
    }

    fn finish_case(
        &self,
        operand: Option<&ast::Expr>,
        when_thens: &[(ast::Expr, ast::Expr)],
        else_result: Option<&ast::Expr>,
        span: crate::Span,
        operands: CaseOperands,
    ) -> Result<r::Expr> {
        let CaseOperands {
            operand: operand_resolved,
            whens,
            thens,
            otherwise: else_resolved,
        } = operands;
        let reject = |operand: Option<&r::Expr>| {
            functions::no_matching_signature_for_case(operand, &whens, &thens, &else_resolved, span)
        };

        let result_ty = {
            let mut arms: Vec<&r::Expr> = thens.iter().collect();
            arms.push(&else_resolved);
            let Some(ty) = unify_operands(&arms)? else {
                return Err(reject(operand_resolved.as_ref()));
            };
            ty
        };

        let operand_target = operand_resolved
            .as_ref()
            .map(|o| -> Result<Type> {
                let mut refs: Vec<&r::Expr> = vec![o];
                refs.extend(whens.iter());
                let Some(target) = unify_operands(&refs)? else {
                    return Err(reject(Some(o)));
                };
                reject_case_operand_without_equality(
                    &target,
                    operand
                        .expect("an operand resolved only where one was written")
                        .span(),
                )?;
                Ok(target)
            })
            .transpose()?;

        if operand_target.is_none()
            && whens
                .iter()
                .any(|w| *w.ty() != Type::Bool && !is_untyped_argument(w))
        {
            return Err(reject(operand_resolved.as_ref()));
        }

        let mut args = Vec::new();
        if let Some(o) = operand_resolved {
            let target = operand_target.as_ref().expect("operand present");
            let at = operand.map(written_span);
            args.push(add_cast_or_convert_literal(o, target, self.fold_env(), at)?);
        }
        for ((w, t), (written_when, written_then)) in whens.into_iter().zip(thens).zip(when_thens) {
            match &operand_target {
                None => args.push(coerce_null(w, &Type::Bool, self.fold_env())),
                Some(target) => args.push(add_cast_or_convert_literal(
                    w,
                    target,
                    self.fold_env(),
                    Some(written_span(written_when)),
                )?),
            }
            args.push(add_cast_or_convert_literal(
                t,
                &result_ty,
                self.fold_env(),
                Some(written_span(written_then)),
            )?);
        }
        args.push(add_cast_or_convert_literal(
            else_resolved,
            &result_ty,
            self.fold_env(),
            else_result.map(written_span),
        )?);

        let arms = when_thens.len();
        let (name, signature) = match operand_target {
            Some(operand) => (
                BuiltinFunction::InternalCaseWithValue,
                vec![
                    r::SignatureArgument::required(operand.clone()),
                    r::SignatureArgument::repeated(operand, arms),
                    r::SignatureArgument::repeated(result_ty.clone(), arms),
                    r::SignatureArgument::required(result_ty.clone()),
                ],
            ),
            None => (
                BuiltinFunction::InternalCaseNoValue,
                vec![
                    r::SignatureArgument::repeated(Type::Bool, arms),
                    r::SignatureArgument::repeated(result_ty.clone(), arms),
                    r::SignatureArgument::required(result_ty.clone()),
                ],
            ),
        };
        functions::resolve_synthetic_call(name, args, result_ty, "CASE", span, Some(signature))
    }
}

fn reject_case_operand_without_equality(ty: &Type, at: crate::Span) -> Result<()> {
    if supports_equality(ty) {
        return Ok(());
    }
    Err(Error::type_mismatch(
        Some(at),
        format!(
            "Argument 1 to CASE must support equality; Type {} does not",
            ty.short_type_name()
        ),
    ))
}

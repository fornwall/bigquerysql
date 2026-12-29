use crate::analyzer::expr::CallArguments;
use crate::analyzer::functions::{self, ArgumentSpans};
use crate::analyzer::types::{
    Arg, add_cast_or_convert_literal, is_untyped_argument, is_untyped_parameter, supports_equality,
    unify_args,
};
use crate::analyzer::{Analyzer, Scope};
use crate::ast;
use crate::error::{Error, Result};
use crate::function::BuiltinFunction;
use crate::resolved as r;
use crate::types::Type;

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
        let operands = [operand, low, high];
        let mut args = Vec::with_capacity(operands.len());
        for operand in operands {
            args.push(self.resolve_expr(operand, scope)?);
        }
        let inner = self.resolve_operator(
            BuiltinFunction::InternalBetween,
            args,
            ArgumentSpans::Each(operands.map(|operand| Some(operand.span())).into()),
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
        let operands = CallArguments::new(Some(operand), list);
        let args = self.resolve_arguments(operands, scope)?;
        let inner =
            self.resolve_operator(BuiltinFunction::InternalIn, args, operands.into(), in_loc)?;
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
        let array = &unnest.args[0].expr;
        let args = self.resolve_operand_and_array(operand, array, scope)?;
        let element = match args[1].ty() {
            _ if is_untyped_parameter(&args[1]) => None,
            Type::Array(element) => Some(element),
            _ => {
                return Err(Error::type_mismatch(
                    in_loc,
                    format!(
                        "Second argument of IN UNNEST must be an array but was {}",
                        functions::argument_user_facing_name(&args[1])
                    ),
                ));
            }
        };
        if !supports_equality(args[0].ty()) {
            reject!(
                in_loc,
                "First argument to IN UNNEST of type {} does not support equality comparison",
                functions::argument_debug_string(&args[0])
            );
        }
        if element.is_some_and(|element| !supports_equality(element)) {
            reject!(
                in_loc,
                "Second argument to IN UNNEST of type {} is not supported because array element \
                 type is not equality comparable",
                functions::argument_debug_string(&args[1])
            );
        }
        let operands = CallArguments::pair(operand, array).into();
        let inner =
            self.resolve_operator(BuiltinFunction::InternalInArray, args, operands, in_loc)?;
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
        let mut args = Vec::with_capacity(2 * when_thens.len() + 2);
        if let Some(operand) = operand {
            args.push(self.resolve_expr(operand, scope)?);
        }
        for (when, then) in when_thens {
            args.push(self.resolve_expr(when, scope)?);
            args.push(self.resolve_expr(then, scope)?);
        }
        args.push(match else_result {
            Some(result) => self.resolve_expr(result, scope)?,
            None => r::Expr::literal(r::Value::Null, Type::Int64),
        });
        self.finish_case(operand, when_thens, else_result, args, span)
    }

    /// Resolves the call for a `CASE` whose `args` are its operand, if it has one, each `WHEN`
    /// and `THEN` in turn, and its `ELSE`.
    fn finish_case(
        &self,
        operand: Option<&ast::Expr>,
        when_thens: &[(ast::Expr, ast::Expr)],
        else_result: Option<&ast::Expr>,
        args: Vec<r::Expr>,
        span: crate::Span,
    ) -> Result<r::Expr> {
        let no_match = || functions::no_matching_signature_for_case(operand.is_some(), &args, span);
        let arms = &args[usize::from(operand.is_some())..args.len() - 1];
        let whens = arms.iter().step_by(2);
        let results = arms.iter().skip(1).step_by(2).chain(args.last());

        let result_ty = unify_args(results.map(Arg::of).collect()).ok_or_else(no_match)?;
        let when_ty = match operand {
            Some(operand) => {
                let compared = args.first().into_iter().chain(whens);
                let ty = unify_args(compared.map(Arg::of).collect()).ok_or_else(no_match)?;
                if !supports_equality(&ty) {
                    return Err(Error::type_mismatch(
                        operand.span(),
                        format!(
                            "Argument 1 to CASE must support equality; Type {} does not",
                            ty.short_type_name()
                        ),
                    ));
                }
                ty
            }
            None => {
                if !whens
                    .clone()
                    .all(|w| *w.ty() == Type::Bool || is_untyped_argument(w))
                {
                    return Err(no_match());
                }
                Type::Bool
            }
        };

        let mut unconverted = args.into_iter();
        let mut convert = |ty: &Type, source: Option<&ast::Expr>| {
            let arg = unconverted
                .next()
                .expect("`args` holds every part of the CASE");
            add_cast_or_convert_literal(arg, ty, self.fold_env(), source.map(ast::Expr::span))
        };
        let mut args = Vec::with_capacity(2 * when_thens.len() + 2);
        if operand.is_some() {
            args.push(convert(&when_ty, operand)?);
        }
        for (when, then) in when_thens {
            args.push(convert(&when_ty, Some(when))?);
            args.push(convert(&result_ty, Some(then))?);
        }
        args.push(convert(&result_ty, else_result)?);

        let mut signature = vec![
            r::SignatureArgument::repeated(when_ty.clone(), when_thens.len()),
            r::SignatureArgument::repeated(result_ty.clone(), when_thens.len()),
            r::SignatureArgument::required(result_ty.clone()),
        ];
        let function = if operand.is_some() {
            signature.insert(0, r::SignatureArgument::required(when_ty));
            BuiltinFunction::InternalCaseWithValue
        } else {
            BuiltinFunction::InternalCaseNoValue
        };
        functions::resolve_synthetic_call(function, args, result_ty, "CASE", span, Some(signature))
    }
}

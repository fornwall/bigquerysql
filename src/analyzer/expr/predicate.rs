use super::quantified::validate_unnest_single_expression;
use crate::analyzer::expr::CallArguments;
use crate::analyzer::functions::{self, ArgumentSpans};
use crate::analyzer::types::{is_untyped_parameter, supports_equality};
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
        validate_unnest_single_expression(unnest, "IN operator")?;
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
        let arms = when_thens.iter().flat_map(|(when, then)| [when, then]);
        let mut args = Vec::with_capacity(2 * when_thens.len() + 2);
        let mut spans = Vec::with_capacity(args.capacity());
        for part in operand.into_iter().chain(arms).chain(else_result) {
            args.push(self.resolve_expr(part, scope)?);
            spans.push(Some(part.span()));
        }
        if else_result.is_none() {
            args.push(r::Expr::literal(r::Value::Null, Type::Int64));
        }
        let function = match operand {
            Some(_) => BuiltinFunction::InternalCaseWithValue,
            None => BuiltinFunction::InternalCaseNoValue,
        };
        self.resolve_operator(function, args, ArgumentSpans::Each(spans), span)
    }
}

use super::quantified::validate_unnest_single_expression;
use super::*;
use crate::analyzer::types::{is_untyped_parameter, supports_equality};

impl Analyzer<'_> {
    pub(super) fn resolve_between_expr(
        &mut self,
        between: &ast::BetweenExpression,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let operands = [&between.operand, &between.low, &between.high];
        let mut args = Vec::with_capacity(operands.len());
        for operand in operands {
            args.push(self.resolve_expr(operand, scope)?);
        }
        let (function, at) = (BuiltinFunction::InternalBetween, between.between_loc.span);
        let spans = ArgumentSpans::Each(operands.map(|operand| Some(operand.span())).into());
        let inner = self.resolve_operator(function, args, spans, at)?;
        self.negate_if(between.negated, inner, at)
    }

    pub(super) fn resolve_in_expr(
        &mut self,
        membership: &ast::InExpression,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let (operand, in_loc) = (&membership.operand, membership.in_loc.span);
        let inner = match &membership.rhs {
            ast::PredicateRhs::List(list) => {
                let operands = CallArguments::new(Some(operand), list);
                let args = self.resolve_arguments(operands, scope)?;
                self.resolve_operator(BuiltinFunction::InternalIn, args, operands.into(), in_loc)?
            }
            ast::PredicateRhs::Subquery(query) => {
                self.resolve_in_subquery(operand, query, membership.hint.as_ref(), scope)?
            }
            ast::PredicateRhs::Unnest(unnest) => {
                self.resolve_in_unnest(operand, unnest, in_loc, scope)?
            }
        };
        self.negate_if(membership.negated, inner, in_loc)
    }

    fn resolve_in_unnest(
        &mut self,
        operand: &ast::Expr,
        unnest: &ast::UnnestExpression,
        in_loc: Span,
        scope: &Scope,
    ) -> Result<r::Expr> {
        validate_unnest_single_expression(unnest, "IN operator")?;
        let array = &unnest.args[0].expr;
        let args = self.resolve_operand_and_array(operand, array, scope)?;
        let element = match args[1].ty() {
            _ if is_untyped_parameter(&args[1]) => None,
            Type::Array(element) => Some(element),
            _ => {
                let ty = functions::argument_user_facing_name(&args[1]);
                let message = format!("Second argument of IN UNNEST must be an array but was {ty}");
                return Err(mismatch!(in_loc, "{message}"));
            }
        };
        if !supports_equality(args[0].ty()) {
            let ty = functions::argument_debug_string(&args[0]);
            reject!(
                in_loc,
                "First argument to IN UNNEST of type {ty} does not support equality comparison"
            );
        }
        if element.is_some_and(|element| !supports_equality(element)) {
            let ty = functions::argument_debug_string(&args[1]);
            reject!(
                in_loc,
                "Second argument to IN UNNEST of type {ty} is not supported because array element \
                 type is not equality comparable"
            );
        }
        let operands = CallArguments::pair(operand, array).into();
        self.resolve_operator(BuiltinFunction::InternalInArray, args, operands, in_loc)
    }

    pub(super) fn resolve_case(
        &mut self,
        case: &ast::CaseExpression,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let arms = case.when_thens.iter().flat_map(|(when, then)| [when, then]);
        let mut args = Vec::with_capacity(2 * case.when_thens.len() + 2);
        let mut spans = Vec::with_capacity(args.capacity());
        for part in case.operand.iter().chain(arms).chain(&case.else_result) {
            args.push(self.resolve_expr(part, scope)?);
            spans.push(Some(part.span()));
        }
        if case.else_result.is_none() {
            args.push(r::Expr::literal(r::Value::Null, Type::Int64));
        }
        let function = match case.operand {
            Some(_) => BuiltinFunction::InternalCaseWithValue,
            None => BuiltinFunction::InternalCaseNoValue,
        };
        self.resolve_operator(function, args, ArgumentSpans::Each(spans), case.span)
    }
}

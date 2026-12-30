use crate::analyzer::expr::CallArguments;
use crate::analyzer::{Analyzer, Scope, functions};
use crate::ast;
use crate::error::{Error, Result, Span};
use crate::function::BuiltinFunction;
use crate::resolved as r;
use crate::types::Type;

impl Analyzer<'_> {
    pub(super) fn resolve_quantified(
        &mut self,
        left: &ast::Expr,
        op: ast::QuantifiedOp,
        op_loc: Span,
        quantifier: ast::AnySomeAll,
        rhs: &ast::PredicateRhs,
        scope: &Scope,
    ) -> Result<r::Expr> {
        match op {
            ast::QuantifiedOp::Compare(cmp) => Err(invalid!(
                op_loc,
                "Quantified comparisons ({} {}) are not supported",
                cmp.symbol(),
                quantifier.keyword()
            )),
            ast::QuantifiedOp::Like { negated } => {
                self.resolve_like_quantified(left, negated, quantifier, op_loc, rhs, scope)
            }
        }
    }

    fn resolve_like_quantified(
        &mut self,
        left: &ast::Expr,
        negated: bool,
        quantifier: ast::AnySomeAll,
        like_loc: Span,
        rhs: &ast::PredicateRhs,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let op_type = quantifier.keyword();
        match rhs {
            ast::PredicateRhs::List(list) => {
                let operands = CallArguments::new(Some(left), list);
                let args = self.resolve_arguments(operands, scope)?;
                let function = quantified_like_function(quantifier, negated, false);
                self.resolve_operator(function, args, operands.into(), like_loc)
            }
            ast::PredicateRhs::Subquery(query) => Err(invalid!(
                query.span,
                "The LIKE ANY|SOME|ALL operator does not support subquery expression as patterns. \
                 Patterns must be string or bytes; did you mean LIKE {op_type} (pattern1, \
                 pattern2, ...)?"
            )),
            ast::PredicateRhs::Unnest(unnest) => {
                self.validate_unnest_single_expression(unnest, &format!("LIKE {op_type}"))?;
                let array = &unnest.args[0].expr;
                let args = self.resolve_operand_and_array(left, array, scope)?;
                if !matches!(args[1].ty(), Type::Array(_))
                    && !crate::analyzer::types::is_untyped_parameter(&args[1])
                {
                    return Err(Error::type_mismatch(
                        like_loc,
                        format!(
                            "Second argument of LIKE ANY|SOME|ALL UNNEST must be an array but was \
                             {}",
                            functions::argument_debug_string(&args[1])
                        ),
                    ));
                }
                let function = quantified_like_function(quantifier, negated, true);
                let operands = CallArguments::pair(left, array);
                self.resolve_operator(function, args, operands.into(), like_loc)
            }
        }
    }

    pub(super) fn validate_unnest_single_expression(
        &self,
        unnest: &ast::UnnestExpression,
        expression_type: &str,
    ) -> Result<()> {
        let reject = |span, what: &str| {
            Err(invalid!(
                span,
                "UNNEST expression used with {expression_type} does not allow {what}"
            ))
        };
        if let Some(second) = unnest.args.get(1) {
            return reject(second.span, "multiple arguments");
        }
        if let Some(mode) = &unnest.array_zip_mode {
            return reject(mode.span(), "named arguments");
        }
        if let Some(alias) = &unnest.args[0].alias {
            return reject(alias.span, "argument aliases inside UNNEST");
        }
        Ok(())
    }
}

pub(crate) fn quantified_like_function(
    quantifier: ast::AnySomeAll,
    negated: bool,
    array: bool,
) -> BuiltinFunction {
    let any = !matches!(quantifier, ast::AnySomeAll::All);
    match (any, negated, array) {
        (true, false, false) => BuiltinFunction::InternalLikeAny,
        (true, true, false) => BuiltinFunction::InternalNotLikeAny,
        (true, false, true) => BuiltinFunction::InternalLikeAnyArray,
        (true, true, true) => BuiltinFunction::InternalNotLikeAnyArray,
        (false, false, false) => BuiltinFunction::InternalLikeAll,
        (false, true, false) => BuiltinFunction::InternalNotLikeAll,
        (false, false, true) => BuiltinFunction::InternalLikeAllArray,
        (false, true, true) => BuiltinFunction::InternalNotLikeAllArray,
    }
}

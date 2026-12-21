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
            ast::QuantifiedOp::Compare(cmp) => Err(Error::feature_not_enabled(
                Some(op_loc),
                format!(
                    "Quantified comparisons ({} {}) are not supported",
                    cmp.symbol(),
                    quantifier.label()
                ),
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
        let op_type = quantifier.label();
        match rhs {
            ast::PredicateRhs::List(list) => {
                let name = like_function(quantifier, negated, false);
                let mut args = vec![self.resolve_expr(left, scope)?];
                for pattern in list {
                    args.push(self.resolve_expr(pattern, scope)?);
                }
                let spans = std::iter::once(left)
                    .chain(list)
                    .map(ast::Expr::span)
                    .collect::<Vec<_>>();
                self.resolve_operator(name, args, &|index| spans.get(index).copied(), like_loc)
            }
            ast::PredicateRhs::Subquery(query) => Err(Error::feature_not_enabled(
                Some(query.span),
                format!(
                    "The LIKE ANY|SOME|ALL operator does not support subquery expression \
                     as patterns. Patterns must be string or bytes; did you mean LIKE \
                     {op_type} (pattern1, pattern2, ...)?"
                ),
            )),
            ast::PredicateRhs::Unnest(unnest) => {
                self.validate_unnest_single_expression(unnest, &format!("LIKE {op_type}"))?;
                let name = like_function(quantifier, negated, true);
                let array_arg = &unnest.args[0].expr;
                let args = vec![
                    self.resolve_expr(left, scope)?,
                    self.resolve_expr(array_arg, scope)?,
                ];
                if !matches!(args[1].ty(), Type::Array(_))
                    && !crate::analyzer::types::is_untyped_parameter(&args[1])
                {
                    return Err(Error::type_mismatch(
                        Some(like_loc),
                        format!(
                            "Second argument of LIKE ANY|SOME|ALL UNNEST must be an array but was {}",
                            functions::argument_debug_string(&args[1])
                        ),
                    ));
                }
                let spans = [left, array_arg].map(ast::Expr::span);
                self.resolve_operator(name, args, &|index| spans.get(index).copied(), like_loc)
            }
        }
    }

    pub(super) fn validate_unnest_single_expression(
        &self,
        unnest: &ast::UnnestExpression,
        expression_type: &str,
    ) -> Result<()> {
        let reject = |span, what: &str| {
            Err(Error::invalid_clause_argument(
                Some(span),
                format!("UNNEST expression used with {expression_type} does not allow {what}"),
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

fn like_function(quantifier: ast::AnySomeAll, negated: bool, array: bool) -> BuiltinFunction {
    match (quantifier, negated, array) {
        (ast::AnySomeAll::Any | ast::AnySomeAll::Some, false, false) => {
            BuiltinFunction::InternalLikeAny
        }
        (ast::AnySomeAll::Any | ast::AnySomeAll::Some, true, false) => {
            BuiltinFunction::InternalNotLikeAny
        }
        (ast::AnySomeAll::Any | ast::AnySomeAll::Some, false, true) => {
            BuiltinFunction::InternalLikeAnyArray
        }
        (ast::AnySomeAll::Any | ast::AnySomeAll::Some, true, true) => {
            BuiltinFunction::InternalNotLikeAnyArray
        }
        (ast::AnySomeAll::All, false, false) => BuiltinFunction::InternalLikeAll,
        (ast::AnySomeAll::All, true, false) => BuiltinFunction::InternalNotLikeAll,
        (ast::AnySomeAll::All, false, true) => BuiltinFunction::InternalLikeAllArray,
        (ast::AnySomeAll::All, true, true) => BuiltinFunction::InternalNotLikeAllArray,
    }
}

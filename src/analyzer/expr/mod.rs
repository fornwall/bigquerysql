use crate::ascii::EqIgnoreCase as _;
pub(in crate::analyzer) mod call;
mod cast;
mod composite;
mod extract;
pub(in crate::analyzer) mod literal;
pub(super) mod name;
mod operator;
pub(super) use operator::{binary_operator_function, unary_operator_function};
mod parameter;
mod predicate;
mod quantified;
pub(super) mod special_args;
pub(in crate::analyzer) mod subquery;
pub(super) mod suggestion;
pub(in crate::analyzer) mod with_expression;

pub(in crate::analyzer) use call::{
    CallArguments, argument_modifier_on_scalar_call, call_error_span,
};

use crate::analyzer::select::star::unpack_is_not_supported;
use crate::analyzer::types::resolve_constructor_type;
use crate::analyzer::{Analyzer, Scope, functions};
use crate::ast;
use crate::bigquery::type_name::TypeNames;
use crate::error::{Error, Result};
use crate::function::BuiltinFunction;
use crate::resolved as r;
use cast::cast_operators_are_not_supported;

impl Analyzer<'_> {
    fn negate_if(&self, negated: bool, inner: r::Expr, at: crate::Span) -> Result<r::Expr> {
        if !negated {
            return Ok(inner);
        }
        self.resolve_operator(BuiltinFunction::InternalNot, vec![inner], [], at)
    }

    /// Resolves a call of `function` with `args`, whose errors point at the `operands` they were
    /// resolved from, or at `span` where there are none.
    pub(super) fn resolve_operator<'e>(
        &self,
        function: BuiltinFunction,
        args: Vec<r::Expr>,
        operands: impl IntoIterator<Item = &'e ast::Expr, IntoIter: Clone>,
        span: crate::Span,
    ) -> Result<r::Expr> {
        let operands = operands.into_iter();
        let arg_span = |index| operands.clone().nth(index).map(ast::Expr::span);
        self.resolve_operator_at(function, args, &arg_span, span)
    }

    /// [`Self::resolve_operator`] for operands `arg_span` gives the places of.
    pub(super) fn resolve_operator_at(
        &self,
        function: BuiltinFunction,
        args: Vec<r::Expr>,
        arg_span: &dyn Fn(usize) -> Option<crate::Span>,
        span: crate::Span,
    ) -> Result<r::Expr> {
        let call = functions::Call::new(function, args, arg_span, span, self.fold_env());
        let resolved = functions::resolve_call(call, false)?;
        Ok(resolved.into_scalar(r::ErrorMode::DefaultErrorMode, Vec::new()))
    }

    pub(super) fn resolve_exprs<'e>(
        &mut self,
        exprs: impl IntoIterator<Item = &'e ast::Expr>,
        scope: &Scope,
    ) -> Result<Vec<r::Expr>> {
        let exprs = exprs.into_iter();
        exprs.map(|expr| self.resolve_expr(expr, scope)).collect()
    }

    fn reject_typed_braced_constructor(
        &self,
        ty: &ast::Type,
        span: crate::Span,
    ) -> Result<r::Expr> {
        let ty = crate::analyzer::types::resolve_signature_type(
            ty,
            self.src,
            "braced constructor",
            TypeNames::WithInt64Aliases,
        )?;
        Err(Error::feature_not_enabled(
            Some(span),
            format!(
                "Braced constructors are not supported for type {}",
                ty.short_type_name()
            ),
        ))
    }

    /// `NEW` and `expr.(path)` are for the PROTO type, which BigQuery parses but does not have.
    fn reject_new_constructor(&self, ty: &ast::Type) -> Result<r::Expr> {
        let resolved = resolve_constructor_type(ty, self.src)?;
        Err(Error::type_mismatch(
            Some(ty.span),
            format!(
                "NEW constructors are not allowed for type {}",
                resolved.short_type_name()
            ),
        ))
    }

    fn reject_generalized_field_access(
        &mut self,
        expr: &ast::Expr,
        path: &ast::PathExpression,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let base = self.resolve_expr(expr, scope)?;
        Err(Error::type_mismatch(
            Some(path.span),
            format!(
                "Generalized field access is not supported on expressions of type {}",
                base.ty().short_type_name()
            ),
        ))
    }

    fn braced_extension_error(&self, expr: &ast::Expr, span: crate::Span) -> Error {
        if let ast::Expr::Path(path) = expr.unparenthesized()
            && let [name] = path.names.as_slice()
            && name.name.eq_ignore_case("map")
            && !name.span.text(self.src).starts_with('`')
        {
            return Error::feature_not_enabled(
                Some(span),
                "MAP braced constructors are not supported",
            );
        }
        Error::invalid_clause_argument(Some(span), "Syntax error: Unexpected braced constructor")
    }

    // Out of line: inlined, the depth check and its error path took about 140 bytes at each of
    // the more than a hundred places that resolve a subexpression.
    #[inline(never)]
    pub(super) fn resolve_expr(&mut self, expr: &ast::Expr, scope: &Scope) -> Result<r::Expr> {
        self.one_level_deeper(|analyzer| analyzer.resolve_expr_at(expr, scope))
    }

    fn resolve_expr_at(&mut self, expr: &ast::Expr, scope: &Scope) -> Result<r::Expr> {
        match expr {
            ast::Expr::IntLiteral { .. }
            | ast::Expr::FloatLiteral { .. }
            | ast::Expr::StringLiteral { .. }
            | ast::Expr::BytesLiteral { .. }
            | ast::Expr::BoolLiteral { .. }
            | ast::Expr::NullLiteral { .. } => self.resolve_simple_literal(expr),

            ast::Expr::DefaultLiteral { .. } => {
                Err(Error::unsupported("resolving the DEFAULT literal"))
            }

            ast::Expr::TypedLiteral { kind, value, span } => {
                self.resolve_typed_literal(*kind, value, *span)
            }
            ast::Expr::RangeLiteral { ty, value, span } => {
                self.resolve_range_literal(ty, value, *span)
            }

            ast::Expr::Path(path) => self.resolve_path(path, scope),

            ast::Expr::Unary { op, operand, span } => {
                self.resolve_unary_expr(*op, operand, *span, scope)
            }
            ast::Expr::Parenthesized { inner, .. } => self.resolve_expr(inner, scope),
            ast::Expr::GraphIsLabeled { .. } => Err(Error::unsupported(
                "`IS [NOT] LABELED` resolution (property-graph catalog not ported)",
            )),
            ast::Expr::Binary {
                op,
                left,
                right,
                span,
            } => self.resolve_binary_expr(*op, left, right, *span, scope),
            ast::Expr::And { conjuncts: ops, .. } => {
                self.resolve_logical_expr(ast::BinaryOp::And, ops, scope)
            }
            ast::Expr::Or { disjuncts: ops, .. } => {
                self.resolve_logical_expr(ast::BinaryOp::Or, ops, scope)
            }
            ast::Expr::BitwiseShift {
                op,
                left,
                right,
                shift_loc,
                span: _,
            } => self.resolve_shift_expr(*op, left, right, shift_loc.span, scope),
            ast::Expr::Concat { operands, span } => {
                self.resolve_concat_expr(operands, *span, scope)
            }
            ast::Expr::Between {
                operand,
                low,
                high,
                negated,
                between_loc,
                ..
            } => self.resolve_between_expr(operand, low, high, *negated, between_loc.span, scope),
            ast::Expr::In {
                operand,
                rhs,
                negated,
                in_loc,
                hint,
                ..
            } => self.resolve_in_expr(operand, rhs, *negated, in_loc.span, scope, hint.as_deref()),
            ast::Expr::Case {
                operand,
                when_thens,
                else_result,
                span,
            } => self.resolve_case(
                operand.as_deref(),
                when_thens,
                else_result.as_deref(),
                *span,
                scope,
            ),
            ast::Expr::Cast {
                operand,
                type_name,
                format,
                is_safe,
                ..
            } => self.resolve_cast(operand, type_name, format.as_deref(), *is_safe, scope),
            ast::Expr::Quantified {
                left,
                op,
                op_loc,
                quantifier,
                hint,
                rhs,
                ..
            } => {
                debug_assert!(
                    hint.is_none() || matches!(rhs, ast::PredicateRhs::Subquery(_)),
                    "only a quantified subquery carries a hint",
                );
                self.resolve_quantified(left, *op, op_loc.span, quantifier.op, rhs, scope)
            }
            ast::Expr::ArrayElement {
                array,
                position,
                bracket_loc,
                span,
            } => self.resolve_array_element_expr(array, position, bracket_loc.span, *span, scope),
            ast::Expr::DotIdentifier { expr, name, .. } => {
                self.resolve_field_access_expr(expr, name, scope)
            }
            ast::Expr::DotGeneralizedField { expr, path, .. } => {
                self.reject_generalized_field_access(expr, path, scope)
            }
            ast::Expr::Extract {
                part,
                source,
                time_zone,
                span,
            } => self.resolve_extract(part, source, time_zone.as_deref(), *span, scope),
            ast::Expr::ArrayConstructor { ty, elements, span } => {
                self.resolve_array_constructor(ty.as_deref(), elements, *span, scope)
            }
            ast::Expr::IntervalExpr {
                value,
                part,
                part_to,
                span,
            } => self.resolve_interval_expr(value, part, part_to.as_ref(), *span, scope),
            ast::Expr::StructConstructorWithParens { fields, span } => {
                self.resolve_struct_constructor_with_parens(fields, *span, scope)
            }
            ast::Expr::StructConstructorWithKeyword { ty, args, span } => {
                self.resolve_struct_constructor_with_keyword(ty.as_deref(), args, *span, scope)
            }
            ast::Expr::Star { span } => Err(Error::invalid_clause_argument(
                Some(*span),
                "Argument * can only be used in COUNT(*)",
            )),
            ast::Expr::AnalyticFunctionCall {
                function,
                window,
                span,
            } => self.resolve_analytic_call(function, window, *span, scope),
            ast::Expr::EstimatorFunctionCall { span, .. } => {
                Err(Error::aggregate_or_analytic_not_allowed(
                    Some(*span),
                    format!(
                        "Estimator functions are not allowed in {}",
                        self.expr_context.error_clause()
                    ),
                ))
            }
            ast::Expr::SequenceArg { span, .. } => Err(Error::feature_not_enabled(
                Some(*span),
                "Sequence args are not supported",
            )),
            ast::Expr::ModelArg { span, .. } => Err(Error::feature_not_enabled(
                Some(*span),
                "Model args are not supported",
            )),
            ast::Expr::FunctionRefArg { span, .. } => Err(Error::feature_not_enabled(
                Some(*span),
                "Function references are not supported",
            )),
            ast::Expr::CastOperator { span, .. } => Err(cast_operators_are_not_supported(*span)),
            ast::Expr::InputTableArgument { .. } => Err(Error::unsupported(
                "`INPUT TABLE` argument (pipe `CALL` resolution not ported)",
            )),
            ast::Expr::Lambda { span, .. } => Err(Error::feature_not_enabled(
                Some(*span),
                "Lambda is not supported",
            )),
            ast::Expr::ExpressionWithAlias { .. } => Err(Error::unsupported(
                "aliased function argument (`AS` argument binding not ported)",
            )),
            ast::Expr::NamedArgument { .. } => Err(Error::unsupported(
                "named function argument (signature binding not ported)",
            )),
            ast::Expr::Unpack { span, .. } => Err(unpack_is_not_supported(*span)),
            ast::Expr::ColumnListSpec { .. } => {
                Err(Error::unsupported("`COLUMNS(...)` resolution"))
            }
            ast::Expr::NamedParameter { name, span } => {
                self.resolve_parameter(r::ParameterBinding::Name(name.name.clone()), *span)
            }
            ast::Expr::PositionalParameter { position, span } => {
                self.resolve_parameter(r::ParameterBinding::Position(*position), *span)
            }
            ast::Expr::SystemVariable { path, span } => self.resolve_system_variable(path, *span),
            ast::Expr::BracedConstructor(_)
            | ast::Expr::BracedNewConstructor { .. }
            | ast::Expr::StructBracedConstructor { .. }
            | ast::Expr::UpdateConstructor { .. } => Err(Error::feature_not_enabled(
                Some(expr.span()),
                "Braced constructors are not supported",
            )),
            ast::Expr::TypedBracedConstructor { ty, .. } => {
                self.reject_typed_braced_constructor(ty, expr.span())
            }
            ast::Expr::BracedConstructorExtendedExpr { expr, ctor, .. } => {
                Err(self.braced_extension_error(expr, ctor.span))
            }
            ast::Expr::ReplaceFields { .. } => Err(Error::feature_not_enabled(
                Some(expr.span()),
                "REPLACE_FIELDS() is not supported",
            )),
            ast::Expr::NewConstructor { ty, .. } => self.reject_new_constructor(ty),
            ast::Expr::WithExpression {
                select_list,
                expr,
                span,
                ..
            } => {
                if self.expr_context.horizontal_aggregation
                    == crate::analyzer::HorizontalAggregationContext::InAggregate
                {
                    return Err(Error::invalid_clause(
                        Some(*span),
                        "WITH expressions are not supported in horizontal aggregation.",
                    ));
                }
                self.resolve_with_expression(select_list, expr, scope)
            }
            ast::Expr::ExpressionSubquery {
                modifier,
                hint,
                query,
                span,
            } => self.resolve_expression_subquery(*modifier, hint.as_deref(), query, *span, scope),
            call @ ast::Expr::FunctionCall { .. } => self.resolve_function_call(call, scope),
        }
    }
}

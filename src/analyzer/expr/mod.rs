use crate::ascii::AsciiCase as _;
pub(crate) mod call;
mod cast;
mod composite;
mod extract;
mod flatten;
pub(crate) mod literal;
pub(super) mod name;
mod operator;
pub(super) use operator::{binary_operator_function, unary_operator_function};
mod parameter;
mod predicate;
mod quantified;
pub(super) use quantified::quantified_like_function;
pub(super) mod special_args;
pub(crate) mod subquery;
pub(super) mod suggestion;
pub(crate) mod with_expression;

pub(crate) use call::{CallArguments, call_error_span};

use crate::analyzer::functions::{ArgumentSpans, argument_value};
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
        self.resolve_operator(
            BuiltinFunction::InternalNot,
            vec![inner],
            ArgumentSpans::UNKNOWN,
            at,
        )
    }

    /// Resolves a call of `function` that the SQL writes as an operator at `span`.
    pub(super) fn resolve_operator(
        &self,
        function: BuiltinFunction,
        args: Vec<r::Expr>,
        arg_spans: ArgumentSpans<'_>,
        span: crate::Span,
    ) -> Result<r::Expr> {
        let call = functions::Call::new(function, args, arg_spans, span, self.fold_env());
        let resolved = functions::resolve_call(call, false)?;
        Ok(resolved.into_scalar(r::ErrorMode::DefaultErrorMode, Vec::new()))
    }

    pub(super) fn resolve_arguments(
        &mut self,
        args: CallArguments<'_>,
        scope: &Scope,
    ) -> Result<Vec<r::Expr>> {
        let mut resolved = Vec::with_capacity(args.len());
        for arg in args.iter() {
            resolved.push(self.resolve_expr(argument_value(arg), scope)?);
        }
        Ok(resolved)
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
        Err(invalid!(
            span,
            "Braced constructors are not supported for type {}",
            ty.short_type_name()
        ))
    }

    /// `NEW` and `expr.(path)` are for the PROTO type, which BigQuery parses but does not have.
    fn reject_new_constructor(&self, ty: &ast::Type) -> Result<r::Expr> {
        let resolved = resolve_constructor_type(ty, self.src)?;
        Err(Error::type_mismatch(
            ty.span,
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
            path.span,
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
            return invalid!(span, "MAP braced constructors are not supported");
        }
        invalid!(span, "Syntax error: Unexpected braced constructor")
    }

    // Out of line: inlined, the depth check and its error path took about 140 bytes at each of
    // the more than a hundred places that resolve a subexpression.
    #[inline(never)]
    pub(super) fn resolve_expr(&mut self, expr: &ast::Expr, scope: &Scope) -> Result<r::Expr> {
        self.one_level_deeper(|analyzer| analyzer.resolve_expr_at(expr, scope))
    }

    fn resolve_expr_at(&mut self, expr: &ast::Expr, scope: &Scope) -> Result<r::Expr> {
        use ast::Expr as E;
        match expr {
            E::IntLiteral { .. }
            | E::FloatLiteral { .. }
            | E::StringLiteral { .. }
            | E::BytesLiteral { .. }
            | E::BoolLiteral { .. }
            | E::NullLiteral { .. } => self.resolve_simple_literal(expr),

            E::TypedLiteral { kind, value, span } => {
                self.resolve_typed_literal(*kind, value, *span)
            }
            E::RangeLiteral { ty, value, span } => self.resolve_range_literal(ty, value, *span),

            E::Path(path) => self.resolve_path(path, scope, None),

            E::Unary { op, operand, span } => self.resolve_unary_expr(*op, operand, *span, scope),
            E::Parenthesized { inner, .. } => self.resolve_expr(inner, scope),
            E::GraphIsLabeled { .. } => Err(Error::unsupported(
                "`IS [NOT] LABELED` resolution (property-graph catalog not ported)",
            )),
            E::Binary {
                op,
                left,
                right,
                span,
            } => self.resolve_binary_expr((*op, [left, right], *span), scope),
            E::And { conjuncts: ops, .. } => {
                self.resolve_logical_expr(ast::BinaryOp::And, ops, scope)
            }
            E::Or { disjuncts: ops, .. } => {
                self.resolve_logical_expr(ast::BinaryOp::Or, ops, scope)
            }
            E::BitwiseShift {
                op,
                left,
                right,
                shift_loc,
                span: _,
            } => self.resolve_shift_expr(*op, left, right, shift_loc.span, scope),
            E::Concat { operands, span } => self.resolve_concat_expr(operands, *span, scope),
            E::Between {
                operand,
                low,
                high,
                negated,
                between_loc,
                ..
            } => self.resolve_between_expr(operand, low, high, *negated, between_loc.span, scope),
            E::In {
                operand,
                rhs,
                negated,
                in_loc,
                hint,
                ..
            } => self.resolve_in_expr(operand, rhs, *negated, in_loc.span, scope, hint.as_deref()),
            E::Case {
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
            E::Cast {
                operand,
                type_name,
                format,
                is_safe,
                ..
            } => self.resolve_cast(operand, type_name, format.as_deref(), *is_safe, scope),
            E::Quantified {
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
            E::ArrayElement {
                array,
                position,
                bracket_loc,
                span,
            } => self.resolve_array_element_expr(array, position, bracket_loc.span, *span, scope),
            E::DotIdentifier { expr, name, .. } => {
                self.resolve_field_access_expr(expr, name, scope)
            }
            E::DotGeneralizedField { expr, path, .. } => {
                self.reject_generalized_field_access(expr, path, scope)
            }
            E::Extract {
                part,
                source,
                time_zone,
                span,
            } => self.resolve_extract(part, source, time_zone.as_deref(), *span, scope),
            E::ArrayConstructor { ty, elements, span } => {
                self.resolve_array_constructor(ty.as_deref(), elements, *span, scope)
            }
            E::IntervalExpr {
                value,
                part,
                part_to,
                span,
            } => self.resolve_interval_expr(value, part, part_to.as_ref(), *span, scope),
            E::StructConstructorWithParens { fields, span } => {
                self.resolve_struct_constructor_with_parens(fields, *span, scope)
            }
            E::StructConstructorWithKeyword { ty, args, span } => {
                self.resolve_struct_constructor_with_keyword(ty.as_deref(), args, *span, scope)
            }
            E::Star { span } => Err(invalid!(*span, "Argument * can only be used in COUNT(*)")),
            E::AnalyticFunctionCall {
                function,
                window,
                span,
            } => self.resolve_analytic_call(function, window, *span, scope),
            E::EstimatorFunctionCall { span, .. } => Err(invalid!(
                *span,
                "Estimator functions are not allowed in {}",
                self.expr_context.error_clause()
            )),
            E::SequenceArg { span, .. } => Err(invalid!(*span, "Sequence args are not supported")),
            E::ModelArg { span, .. } => Err(invalid!(*span, "Model args are not supported")),
            E::FunctionRefArg { span, .. } => {
                Err(invalid!(*span, "Function references are not supported"))
            }
            E::CastOperator { span, .. } => Err(cast_operators_are_not_supported(*span)),
            E::Lambda { span, .. } => Err(invalid!(*span, "Lambda is not supported")),
            E::Unpack { span, .. } => Err(unpack_is_not_supported(*span)),
            // What takes one of these as an argument or a value resolves it.
            E::DefaultLiteral { .. }
            | E::InputTableArgument { .. }
            | E::ExpressionWithAlias { .. }
            | E::NamedArgument { .. }
            | E::ColumnListSpec { .. } => {
                Err(Error::unsupported("DEFAULT or an argument in this place"))
            }
            E::NamedParameter { name, span } => {
                self.resolve_parameter(r::ParameterBinding::Name(name.name.to_string()), *span)
            }
            E::PositionalParameter { position, span } => {
                self.resolve_parameter(r::ParameterBinding::Position(*position), *span)
            }
            E::SystemVariable { path, span } => self.resolve_system_variable(path, *span),
            E::BracedConstructor { span, .. } => {
                Err(invalid!(*span, "Braced constructors are not supported"))
            }
            E::TypedBracedConstructor { ty, .. } => {
                self.reject_typed_braced_constructor(ty, expr.span())
            }
            E::BracedConstructorExtendedExpr { expr, ctor, .. } => {
                Err(self.braced_extension_error(expr, ctor.span()))
            }
            E::ReplaceFields { .. } => {
                Err(invalid!(expr.span(), "REPLACE_FIELDS() is not supported"))
            }
            E::NewConstructor { ty, .. } => self.reject_new_constructor(ty),
            E::WithExpression {
                select_list,
                expr,
                span,
                ..
            } => {
                if self.expr_context.horizontal_aggregation
                    == crate::analyzer::HorizontalAggregationContext::InAggregate
                {
                    reject!(
                        *span,
                        "WITH expressions are not supported in horizontal aggregation."
                    );
                }
                self.resolve_with_expression(select_list, expr, scope)
            }
            E::ExpressionSubquery {
                modifier,
                hint,
                query,
                span,
            } => self.resolve_expression_subquery(*modifier, hint.as_deref(), query, *span, scope),
            call @ E::FunctionCall { .. } => self.resolve_function_call(call, scope),
        }
    }
}

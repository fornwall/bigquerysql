use crate::ascii::AsciiCase as _;
use std::rc::Rc;

use crate::analyzer::functions::ArgumentSpans;
use crate::ast;
use crate::error::{Result, Span};
use crate::function::BuiltinFunction;
use crate::resolved as r;
use crate::types::Type;

use super::super::super::{
    Analyzer, ExprContext, HorizontalAggregationContext, NamedColumn, Scope, shared_names,
};
use super::ELEMENT_PRODUCER;

impl Analyzer<'_> {
    pub(super) fn graph_pattern_filter_scope(
        &self,
        names: &[NamedColumn],
        working_names: &[NamedColumn],
    ) -> Scope {
        let mut scope = self.graph_scope(&shared_names(names.iter().cloned()));
        let blocked: Vec<_> = self
            .graph
            .call_captures
            .iter()
            .chain(working_names)
            .filter(|previous| {
                !names
                    .iter()
                    .any(|local| local.name.eq_ignore_case(&previous.name))
            })
            .map(|previous| {
                let name =
                    crate::encoding::literal::to_single_quoted_string_literal(&previous.name);
                (
                    previous.name.to_string(),
                    format!(
                        "Name {name}, defined in the previous statement, can only be referenced \
                         in the outermost WHERE clause of MATCH"
                    )
                    .into(),
                )
            })
            .collect();
        if !blocked.is_empty() {
            scope.name_errors = Rc::new(blocked);
        }
        scope
    }

    pub(super) fn resolve_graph_where_clause(
        &mut self,
        where_clause: Option<&ast::WhereClause>,
        scope: &Scope,
        horizontal_aggregation: HorizontalAggregationContext,
    ) -> Result<Option<r::Expr>> {
        let Some(where_clause) = where_clause else {
            return Ok(None);
        };
        let expr = &where_clause.expr;
        let context = ExprContext {
            horizontal_aggregation,
            ..ExprContext::from("WHERE clause")
        };
        let resolved = self.resolve_expr_in(context, expr, scope)?;
        self.coerce_to_bool(resolved, "WHERE clause", expr.span())
            .map(Some)
    }

    pub(super) fn merge_reversed_multiply_declared_names(
        &self,
        pattern_names: Vec<NamedColumn>,
        working_names: &[NamedColumn],
        span: Span,
    ) -> Result<(Vec<NamedColumn>, Option<r::Expr>)> {
        let mut declared = self.graph.call_captures.clone();
        declared.extend(pattern_names.into_iter().rev());
        declared.extend(working_names.iter().rev().cloned());
        let (mut names, filter) = self.resolve_multiply_declared_graph_names(
            &declared,
            Some(self.graph.call_captures.len()),
            span,
            "GraphPattern",
        )?;
        names.reverse();
        Ok((names, filter))
    }

    /// Leaves one of the columns of each name, and gives the condition that they are equal.
    /// `captured` is `None` for the names of one MATCH, and otherwise how many of `names`, the
    /// first, come from outside of a CALL.
    pub(super) fn resolve_multiply_declared_graph_names(
        &self,
        names: &[NamedColumn],
        captured: Option<usize>,
        span: Span,
        ast_node_name: &str,
    ) -> Result<(Vec<NamedColumn>, Option<r::Expr>)> {
        let mut unique = Vec::<(&NamedColumn, bool)>::new();
        let mut equalities = Vec::new();
        for (index, named) in names.iter().enumerate() {
            let is_correlated = captured.is_some_and(|captured| index < captured);
            let Some(&(first, first_is_correlated)) = unique
                .iter()
                .find(|(existing, _)| existing.name.eq_ignore_case(&named.name))
            else {
                unique.push((named, is_correlated));
                continue;
            };
            match [first, named].map(|named| is_graph_group_variable(&named.column)) {
                _ if first_is_correlated => {}
                [true, true] => reject!(
                    span,
                    "Variable name: {} is ambiguous group variable in the {ast_node_name}",
                    named.name
                ),
                [false, false] => {}
                _ if captured.is_none() => {}
                _ => reject!(
                    span,
                    "Variable name: {} cannot be used in both quantified and unquantified patterns",
                    named.name
                ),
            }
            let (Type::GraphElement(first_type), Type::GraphElement(next_type)) =
                (&first.column.ty, &named.column.ty)
            else {
                reject!(
                    span,
                    "`{}` is not a graph element column and cannot be redeclared",
                    named.name
                );
            };
            if captured.is_some() && first_type.kind != next_type.kind {
                reject!(
                    span,
                    "Cannot multiply declare an element as both a node and an edge pattern: `{}`",
                    named.name
                );
            }
            equalities.push(self.resolve_operator(
                BuiltinFunction::InternalEqual,
                vec![
                    r::Expr::ColumnRef {
                        column: first.column.clone(),
                        is_correlated: first_is_correlated,
                    },
                    r::Expr::ColumnRef {
                        column: named.column.clone(),
                        is_correlated,
                    },
                ],
                ArgumentSpans::UNKNOWN,
                span,
            )?);
        }
        let filter = self.conjunction(equalities, span)?;
        let names = unique
            .into_iter()
            .filter(|(_, is_correlated)| !is_correlated)
            .map(|(named, _)| named.clone())
            .collect();
        Ok((names, filter))
    }
}

/// Whether `column` holds the elements that a variable of a quantified pattern stands for. The column
/// that a RETURN, WITH or LET makes of it is an array like any other.
pub(super) fn is_graph_group_variable(column: &r::ResolvedColumn) -> bool {
    *column.table_name == *ELEMENT_PRODUCER
        && matches!(column.ty.array_element(), Some(Type::GraphElement(_)))
}

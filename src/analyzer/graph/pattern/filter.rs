use crate::ascii::EqIgnoreCase as _;
use std::rc::Rc;

use crate::ast;
use crate::error::{Error, Result, Span};
use crate::function::BuiltinFunction;
use crate::resolved as r;
use crate::types::Type;

use super::super::super::{Analyzer, NamedColumn, Scope, functions};

impl Analyzer<'_> {
    pub(super) fn graph_pattern_filter_scope(
        &self,
        names: &[NamedColumn],
        working_names: &[NamedColumn],
    ) -> Scope {
        let mut scope = self.graph_scope(names);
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
            scope.alias_errors = Rc::new(blocked);
        }
        scope
    }

    pub(super) fn resolve_graph_where_clause(
        &mut self,
        where_clause: Option<&ast::WhereClause>,
        scope: &Scope,
        allows_horizontal_aggregation: bool,
    ) -> Result<Option<r::Expr>> {
        let Some(where_clause) = where_clause else {
            return Ok(None);
        };
        let resolved = if allows_horizontal_aggregation {
            self.resolve_graph_scalar_expr(&where_clause.expr, scope, "WHERE clause")?
        } else {
            self.in_context(
                crate::analyzer::ExprContext::clause("WHERE clause"),
                |analyzer| analyzer.resolve_expr(&where_clause.expr, scope),
            )?
        };
        Ok(Some(self.coerce_to_bool(
            resolved,
            "WHERE clause",
            where_clause.expr.span(),
        )?))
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
            self.graph.call_captures.len(),
            span,
            "GraphPattern",
        )?;
        names.reverse();
        Ok((names, filter))
    }

    pub(super) fn resolve_multiply_declared_graph_names(
        &self,
        names: &[NamedColumn],
        correlated: usize,
        span: Span,
        ast_node_name: &str,
    ) -> Result<(Vec<NamedColumn>, Option<r::Expr>)> {
        let mut unique = Vec::<(&NamedColumn, bool)>::new();
        let mut equalities = Vec::new();
        for (index, named) in names.iter().enumerate() {
            let is_correlated = index < correlated;
            let Some(&(first, first_is_correlated)) = unique
                .iter()
                .find(|(existing, _)| existing.name.eq_ignore_case(&named.name))
            else {
                unique.push((named, is_correlated));
                continue;
            };
            if is_graph_group_variable(&first.column.ty)
                && is_graph_group_variable(&named.column.ty)
            {
                return Err(Error::invalid_clause(
                    Some(span),
                    format!(
                        "Variable name: {} is ambiguous group variable in the {ast_node_name}",
                        named.name
                    ),
                ));
            }
            let (Type::GraphElement(first_type), Type::GraphElement(next_type)) =
                (&first.column.ty, &named.column.ty)
            else {
                return Err(Error::invalid_clause(
                    Some(span),
                    format!(
                        "`{}` is not a graph element column and cannot be redeclared",
                        named.name
                    ),
                ));
            };
            if first_type.element_kind() != next_type.element_kind() {
                return Err(Error::invalid_clause(
                    Some(span),
                    format!(
                        "Cannot multiply declare an element as both a node and an edge pattern: \
                         `{}`",
                        named.name
                    ),
                ));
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
                &functions::no_operand_spans,
                span,
            )?);
        }
        let filter = self.combine_graph_filter_exprs(equalities, span)?;
        let names = unique
            .into_iter()
            .filter(|(_, is_correlated)| !is_correlated)
            .map(|(named, _)| named.clone())
            .collect();
        Ok((names, filter))
    }

    pub(in crate::analyzer::graph) fn combine_graph_filters(
        &self,
        filters: impl IntoIterator<Item = Option<r::Expr>>,
        span: Span,
    ) -> Result<Option<r::Expr>> {
        self.combine_graph_filter_exprs(filters.into_iter().flatten().collect(), span)
    }

    pub(in crate::analyzer::graph) fn combine_graph_filter_exprs(
        &self,
        mut filters: Vec<r::Expr>,
        span: Span,
    ) -> Result<Option<r::Expr>> {
        match filters.len() {
            0 => Ok(None),
            1 => Ok(filters.pop()),
            _ => Ok(Some(self.resolve_operator(
                BuiltinFunction::InternalAnd,
                filters,
                &functions::no_operand_spans,
                span,
            )?)),
        }
    }
}

pub(in crate::analyzer::graph) fn is_graph_group_variable(ty: &Type) -> bool {
    matches!(ty, Type::Array(element) if matches!(&**element, Type::GraphElement(_)))
}

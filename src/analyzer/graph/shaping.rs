use std::rc::Rc;
use std::sync::Arc;

use crate::ast;
use crate::catalog::PropertyGraph;
use crate::error::{Error, Result};
use crate::resolved as r;
use crate::types::Type;

use super::super::{
    AnalyticContext, Analyzer, ExprContext, NameList, NamedColumn, Scope, is_internal_alias,
    output_name,
};
use super::GRAPH_TABLE_PRODUCER;
use super::operator::check_unambiguous;

impl Analyzer<'_> {
    pub(super) fn resolve_graph_table_match(
        &mut self,
        property_graph: Arc<dyn PropertyGraph>,
        match_op: &ast::GqlMatch,
        shape: Option<&ast::Select>,
    ) -> Result<(r::Scan, Vec<NamedColumn>)> {
        if match_op.optional {
            return Err(Error::unsupported(
                "OPTIONAL MATCH in the direct GRAPH_TABLE form",
            ));
        }
        let hint_list = self.resolve_hint(match_op.hint.as_deref())?;

        let (mut pattern, pattern_names) =
            self.resolve_graph_pattern(property_graph.as_ref(), &match_op.pattern, &[])?;
        pattern.set_hint_list(hint_list);
        let (shape_expr_list, column_list, names) = match shape {
            Some(shape) => self.resolve_graph_table_shape(shape, &pattern_names)?,
            None => {
                let columns = pattern_names
                    .iter()
                    .map(|named| named.column.clone())
                    .collect::<Vec<_>>();
                (Vec::new(), columns, pattern_names)
            }
        };

        self.recorded_column_access
            .extend(column_list.iter().map(|column| column.id));
        Ok((
            r::Scan::GraphTable(r::GraphTableScan {
                property_graph,
                input_scan: Box::new(pattern),
                shape_expr_list,
                column_list,
            }),
            names,
        ))
    }

    fn resolve_graph_table_shape(
        &mut self,
        shape: &ast::Select,
        pattern_names: &[NamedColumn],
    ) -> Result<(
        Vec<r::ComputedColumn>,
        Vec<r::ResolvedColumn>,
        Vec<NamedColumn>,
    )> {
        if shape.select_list.is_empty() {
            return Err(Error::invalid_clause(
                Some(shape.select_list_span),
                "COLUMNS cannot be empty",
            ));
        }

        let scope = Scope {
            columns: Rc::new(NameList::new(pattern_names.to_vec())),
            ..Scope::empty()
        }
        .correlated_by(self.correlation.clone());
        let context = ExprContext {
            clause: "graph table shape",
            allows_aggregation: false,
            horizontal_aggregation: crate::analyzer::HorizontalAggregationContext::Allowed,
            analytic: AnalyticContext::Allowed,
            post_group_by: false,
            ..ExprContext::default()
        };
        self.begin_analytic();

        let mut exprs = Vec::with_capacity(shape.select_list.len());
        let mut names = Vec::with_capacity(shape.select_list.len());
        for (index, item) in shape.select_list.iter().enumerate() {
            match item {
                ast::SelectColumn::Expr {
                    expr, alias, order, ..
                } => {
                    if order.is_some() {
                        return Err(Error::unsupported(
                            "per-item ordering suffix in GRAPH_TABLE COLUMNS",
                        ));
                    }
                    let name = output_name(alias.as_ref().map(|alias| &alias.name), expr, index);
                    if is_internal_alias(&name) {
                        return Err(Error::name_not_found(
                            Some(item.span()),
                            "A name must be explicitly defined for this column",
                        ));
                    }
                    let resolved = self.in_context(context.clone(), |analyzer| {
                        analyzer.resolve_expr(expr, &scope)
                    })?;
                    self.add_graph_table_shape_column(name, resolved, &mut exprs, &mut names);
                }
                ast::SelectColumn::DotStar { expr, span } => {
                    let element = self
                        .in_context(ExprContext::clause("graph table shape"), |analyzer| {
                            analyzer.resolve_expr(expr, &scope)
                        })?;
                    let Type::GraphElement(element_type) = element.ty() else {
                        return Err(Error::type_mismatch(
                            Some(*span),
                            format!(
                                "Expects GraphElement type. Found {}",
                                element.ty().debug_string()
                            ),
                        ));
                    };
                    let property_names = element_type
                        .property_types()
                        .iter()
                        .map(|property| property.name().to_string())
                        .collect::<Vec<_>>();
                    for property_name in property_names {
                        let property = self.resolve_graph_element_property_access(
                            element.clone(),
                            &ast::Identifier {
                                name: property_name.clone(),
                                span: *span,
                            },
                        )?;
                        self.add_graph_table_shape_column(
                            property_name.into(),
                            property,
                            &mut exprs,
                            &mut names,
                        );
                    }
                }
                ast::SelectColumn::Star { span } => {
                    return Err(Error::invalid_clause_argument(
                        Some(*span),
                        "Argument * can only be used in COUNT(*)",
                    ));
                }
                ast::SelectColumn::DotStarWithModifiers { span, .. } => {
                    return Err(Error::invalid_clause(
                        Some(*span),
                        "Dot-star is only supported in SELECT expression",
                    ));
                }
                ast::SelectColumn::StarWithModifiers { span, .. } => {
                    return Err(Error::invalid_clause(
                        Some(*span),
                        "Unhandled select-list expression for node kind StarWithModifiers",
                    ));
                }
            }
        }

        if self.has_analytic() {
            return Err(Error::invalid_clause(
                Some(shape.select_list_span),
                "Analytic functions are not supported in GRAPH_TABLE COLUMNS clause",
            ));
        }
        check_unambiguous(&names, shape.select_list_span)?;
        let columns = names.iter().map(|named| named.column.clone()).collect();
        Ok((exprs, columns, names))
    }

    fn add_graph_table_shape_column(
        &mut self,
        name: Arc<str>,
        expr: r::Expr,
        exprs: &mut Vec<r::ComputedColumn>,
        names: &mut Vec<NamedColumn>,
    ) {
        let column = self.new_column(GRAPH_TABLE_PRODUCER, Arc::clone(&name), expr.ty().clone());
        exprs.push(r::ComputedColumn {
            column: column.clone(),
            expr,
        });
        names.push(NamedColumn::explicit(name, column));
    }
}

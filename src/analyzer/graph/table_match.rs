use std::rc::Rc;
use std::sync::Arc;

use crate::ast;
use crate::catalog::PropertyGraph;
use crate::error::{Error, Result};
use crate::resolved as r;
use crate::types::Type;

use super::super::{
    AnalyticContext, Analyzer, ExprContext, HorizontalAggregationContext, NameList, NamedColumn,
    Scope, columns_of, names_itself, output_name, unnamed_column,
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
        pattern.hint_list = hint_list;
        let (shape_expr_list, names) = match shape {
            Some(shape) => self.resolve_graph_table_shape(shape, &pattern_names)?,
            None => (Vec::new(), pattern_names),
        };
        let column_list = columns_of(&names);
        self.recorded_column_access
            .extend(column_list.iter().map(|column| column.id));
        Ok((
            r::Scan::GraphTable(r::GraphTableScan {
                property_graph,
                input_scan: Box::new(r::Scan::GraphPattern(pattern)),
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
    ) -> Result<(Vec<r::ComputedColumn>, Vec<NamedColumn>)> {
        if shape.select_list.is_empty() {
            return Err(Error::invalid_clause(
                Some(shape.select_list.span),
                "COLUMNS cannot be empty",
            ));
        }

        let scope = Scope {
            columns: Rc::new(NameList::new(pattern_names.to_vec())),
            ..Scope::default()
        }
        .correlated_by(self.correlation.clone());
        let context = ExprContext {
            clause: "graph table shape",
            horizontal_aggregation: HorizontalAggregationContext::Allowed,
            analytic: AnalyticContext::Allowed,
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
                    if alias.is_none() && !names_itself(expr) {
                        return Err(unnamed_column(item.span()));
                    }
                    let name = output_name(alias.as_ref().map(|alias| &alias.name), expr, index);
                    let resolved = self.in_context(context.clone(), |analyzer| {
                        analyzer.resolve_expr(expr, &scope)
                    })?;
                    self.add_graph_table_shape_column(name, resolved, &mut exprs, &mut names);
                }
                ast::SelectColumn::DotStar(ast::DotStar { expr, span }) => {
                    let element = self.resolve_expr_in_clause("graph table shape", expr, &scope)?;
                    let Type::GraphElement(element_type) = element.ty() else {
                        return Err(Error::type_mismatch(
                            Some(*span),
                            format!(
                                "Expects GraphElement type. Found {}",
                                element.ty().debug_string()
                            ),
                        ));
                    };
                    for property_type in Arc::clone(element_type).property_types() {
                        let name = property_type.name();
                        let property = self.resolve_graph_element_property_access(
                            element.clone(),
                            name,
                            *span,
                        )?;
                        self.add_graph_table_shape_column(
                            name.into(),
                            property,
                            &mut exprs,
                            &mut names,
                        );
                    }
                }
                ast::SelectColumn::Star(star) => {
                    return Err(Error::invalid_clause_argument(
                        Some(star.span),
                        "Argument * can only be used in COUNT(*)",
                    ));
                }
                ast::SelectColumn::DotStarWithModifiers(star) => {
                    return Err(Error::invalid_clause(
                        Some(star.span),
                        "Dot-star is only supported in SELECT expression",
                    ));
                }
                ast::SelectColumn::StarWithModifiers(star) => {
                    return Err(Error::invalid_clause(
                        Some(star.span),
                        "Unhandled select-list expression for node kind StarWithModifiers",
                    ));
                }
            }
        }

        if self.has_analytic() {
            return Err(Error::invalid_clause(
                Some(shape.select_list.span),
                "Analytic functions are not supported in GRAPH_TABLE COLUMNS clause",
            ));
        }
        check_unambiguous(&names, shape.select_list.span)?;
        Ok((exprs, names))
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

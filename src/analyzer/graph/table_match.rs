use std::sync::Arc;

use crate::ast;
use crate::error::{Error, Result};
use crate::resolved as r;
use crate::types::Type;

use super::super::{
    AnalyticContext, Analyzer, ExprContext, HorizontalAggregationContext, NamedColumn, SharedNames,
    columns_of, names_itself, output_name, shared_names, unnamed_column,
};
use super::GRAPH_TABLE_PRODUCER;
use super::operator::check_unambiguous;

impl Analyzer<'_> {
    pub(super) fn resolve_graph_table_match(
        &mut self,
        match_op: &ast::GqlMatch,
        shape: Option<&ast::Select>,
    ) -> Result<(r::Scan, SharedNames)> {
        let hint_list = self.resolve_hint(match_op.hint.as_deref())?;

        let (mut pattern, pattern_names) = self.resolve_graph_pattern(&match_op.pattern, &[])?;
        pattern.hint_list = hint_list;
        let (shape_expr_list, names) = match shape {
            Some(shape) => self.resolve_graph_table_shape(shape, pattern_names)?,
            None => (Vec::new(), pattern_names),
        };
        let column_list = columns_of(&names);
        self.recorded_column_access.extend(&column_list);
        Ok((
            r::Scan::GraphTable(r::GraphTableScan {
                property_graph: self.property_graph(),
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
        pattern_names: SharedNames,
    ) -> Result<(Vec<r::ComputedColumn>, SharedNames)> {
        if shape.select_list.is_empty() {
            reject!(shape.select_list.span, "COLUMNS cannot be empty");
        }

        let scope = self.scope_of(pattern_names);
        let context = ExprContext {
            clause: "graph table shape",
            horizontal_aggregation: HorizontalAggregationContext::Allowed,
            analytic: AnalyticContext::Allowed,
            ..ExprContext::default()
        };

        let mut exprs = Vec::with_capacity(shape.select_list.len());
        for (index, item) in shape.select_list.iter().enumerate() {
            match item {
                ast::SelectColumn::Expr { expr, alias, .. } => {
                    if alias.is_none() && !names_itself(expr) {
                        return Err(unnamed_column(item.span()));
                    }
                    let name = output_name(alias.as_ref().map(|alias| &alias.name), expr, index);
                    let resolved = self.resolve_expr_in(context.clone(), expr, &scope)?;
                    exprs.push(self.compute_column(GRAPH_TABLE_PRODUCER, name, resolved));
                }
                ast::SelectColumn::Star(ast::Star {
                    expr: Some(expr),
                    modifiers: None,
                    span,
                }) => {
                    let element = self.resolve_expr_in("graph table shape", expr, &scope)?;
                    let Type::GraphElement(element_type) = element.ty() else {
                        return Err(Error::type_mismatch(
                            *span,
                            format!(
                                "Expects GraphElement type. Found {}",
                                element.ty().debug_string()
                            ),
                        ));
                    };
                    for property_type in &Arc::clone(element_type).property_types {
                        let name = property_type.name.as_str();
                        let property = self.resolve_graph_element_property_access(
                            element.clone(),
                            name,
                            *span,
                        )?;
                        exprs.push(self.compute_column(
                            GRAPH_TABLE_PRODUCER,
                            name.into(),
                            property,
                        ));
                    }
                }
                ast::SelectColumn::Star(star) => {
                    let message = match (&star.expr, &star.modifiers) {
                        (Some(_), _) => "Dot-star is only supported in SELECT expression",
                        (None, None) => "Argument * can only be used in COUNT(*)",
                        (None, Some(_)) => {
                            "Unhandled select-list expression for node kind StarWithModifiers"
                        }
                    };
                    reject!(star.span, "{message}");
                }
            }
        }

        if self.has_analytic() {
            reject!(
                shape.select_list.span,
                "Analytic functions are not supported in GRAPH_TABLE COLUMNS clause"
            );
        }
        let columns = exprs.iter().map(|computed| computed.column.clone());
        let names = shared_names(columns.map(NamedColumn::explicit_of));
        check_unambiguous(&names, shape.select_list.span)?;
        Ok((exprs, names))
    }
}

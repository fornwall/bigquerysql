use crate::ascii::EqIgnoreCase as _;
use crate::stable_sort;
use std::sync::Arc;

use crate::ast;
use crate::catalog::{GraphElementLabel, PropertyGraph};
use crate::error::{Error, Result};
use crate::function::BuiltinFunction;
use crate::resolved as r;
use crate::types::{GraphElementKind, GraphElementType, GraphPropertyType, Type};

use super::super::super::scope::Lookup;
use super::super::super::{Analyzer, ExprContext, NamedColumn};

pub(super) struct BoundElement {
    pub(super) scan: r::Scan,
    pub(super) named: NamedColumn,
}

impl Analyzer<'_> {
    pub(super) fn bind_anonymous_graph_node(
        &mut self,
        graph: &dyn PropertyGraph,
        span: crate::error::Span,
    ) -> Result<BoundElement> {
        self.bind_graph_node(
            graph,
            &ast::GraphNodePattern {
                filler: ast::GraphElementPatternFiller {
                    name: None,
                    label: None,
                    properties: None,
                    where_clause: None,
                    hint: None,
                    cost: None,
                    span,
                },
                span,
            },
            &super::label::NamedLabels::default(),
            &[],
        )
    }

    pub(super) fn bind_graph_node(
        &mut self,
        graph: &dyn PropertyGraph,
        node: &ast::GraphNodePattern,
        labels: &super::label::NamedLabels<'_>,
        working_names: &[NamedColumn],
    ) -> Result<BoundElement> {
        let label_expr = labels.resolve(
            graph,
            node.filler.name.as_ref(),
            node.filler.label.as_ref(),
            GraphElementKind::Node,
        )?;
        self.reject_outer_graph_element_redefinition(&node.filler, working_names)?;
        let mut target_element_table_list: Vec<_> = graph
            .node_tables()
            .iter()
            .filter(|table| label_expr_matches(&label_expr, table.element().labels()))
            .cloned()
            .collect();
        stable_sort::sort_by(&mut target_element_table_list, |left, right| {
            left.name().cmp(right.name())
        });
        let ty = element_type(
            graph,
            GraphElementKind::Node,
            target_element_table_list
                .iter()
                .map(|table| table.element()),
        );
        let named = self.graph_element_column(node.filler.name.as_ref(), ty);
        let filter_expr =
            self.resolve_element_filter(graph, &node.filler, &named, working_names)?;
        if let Some(cost) = &node.filler.cost {
            return Err(Error::invalid_clause(
                Some(cost.span()),
                "Cost definition is only allowed on a graph edge pattern",
            ));
        }
        let hint_list = self.resolve_hint(node.filler.hint.as_deref())?;
        let scan = r::Scan::GraphNode(Box::new(r::GraphNodeScan {
            filter_expr,
            hint_list,
            label_expr,
            target_element_table_list,
            column_list: vec![named.column.clone()],
        }));
        Ok(BoundElement { scan, named })
    }

    pub(super) fn bind_graph_edge(
        &mut self,
        graph: &dyn PropertyGraph,
        edge: &ast::GraphEdgePattern,
        labels: &super::label::NamedLabels<'_>,
        working_names: &[NamedColumn],
    ) -> Result<BoundElement> {
        let filler = edge.filler.as_ref();
        let label_expr = labels.resolve(
            graph,
            filler.and_then(|filler| filler.name.as_ref()),
            filler.and_then(|filler| filler.label.as_ref()),
            GraphElementKind::Edge,
        )?;
        if let Some(filler) = filler {
            self.reject_outer_graph_element_redefinition(filler, working_names)?;
        }
        let mut target_element_table_list: Vec<_> = graph
            .edge_tables()
            .iter()
            .filter(|table| label_expr_matches(&label_expr, table.element().labels()))
            .cloned()
            .collect();
        stable_sort::sort_by(&mut target_element_table_list, |left, right| {
            left.name().cmp(right.name())
        });
        let ty = element_type(
            graph,
            GraphElementKind::Edge,
            target_element_table_list
                .iter()
                .map(|table| table.element()),
        );
        let named = self.graph_element_column(filler.and_then(|filler| filler.name.as_ref()), ty);
        let filter_expr = match filler {
            Some(filler) => self.resolve_element_filter(graph, filler, &named, working_names)?,
            None => None,
        };
        let cost_expr = self.resolve_graph_edge_cost(
            filler.and_then(|filler| filler.cost.as_deref()),
            &named,
            working_names,
        )?;
        let hint_list = self.resolve_hint(filler.and_then(|filler| filler.hint.as_deref()))?;
        let lhs_hint_list = self.resolve_hint(edge.lhs_hint.as_deref())?;
        let rhs_hint_list = self.resolve_hint(edge.rhs_hint.as_deref())?;
        let orientation = match edge.orientation {
            ast::EdgeOrientation::Any => r::GraphEdgeOrientation::Any,
            ast::EdgeOrientation::Left => r::GraphEdgeOrientation::Left,
            ast::EdgeOrientation::Right => r::GraphEdgeOrientation::Right,
        };
        let scan = r::Scan::GraphEdge(Box::new(r::GraphEdgeScan {
            filter_expr,
            hint_list,
            label_expr,
            target_element_table_list,
            orientation,
            lhs_hint_list,
            rhs_hint_list,
            cost_expr,
            column_list: vec![named.column.clone()],
        }));
        Ok(BoundElement { scan, named })
    }

    fn reject_outer_graph_element_redefinition(
        &self,
        filler: &ast::GraphElementPatternFiller,
        working_names: &[NamedColumn],
    ) -> Result<()> {
        let Some(name) = &filler.name else {
            return Ok(());
        };
        if working_names
            .iter()
            .chain(&self.graph.call_captures)
            .any(|existing| existing.name.eq_ignore_case(&name.name))
        {
            return Ok(());
        }
        let found = self
            .correlation
            .as_deref()
            .map_or(Lookup::NotFound, |scope| {
                scope.lookup_unqualified(&name.name)
            });
        if matches!(
            found,
            Lookup::ExplicitColumn(column) | Lookup::ImplicitColumn(column)
                if matches!(column.ty, Type::GraphElement(_))
        ) {
            let name = crate::encoding::literal::to_single_quoted_string_literal(&name.name);
            return Err(Error::invalid_clause(
                Some(filler.span),
                format!(
                    "The name {name} is already defined; redefining graph element variables in a \
                     subquery is not allowed. To refer to the same graph element, use a different \
                     name and add an explicit filter that checks for equality"
                ),
            ));
        }
        Ok(())
    }

    fn graph_element_column(
        &mut self,
        explicit_name: Option<&ast::Identifier>,
        ty: Type,
    ) -> NamedColumn {
        let id = self.new_column_id();
        let name: Arc<str> = explicit_name.map_or_else(
            || {
                self.graph.anonymous_element_count += 1;
                Arc::<str>::from(format!("$element{}", self.graph.anonymous_element_count))
            },
            |name| Arc::<str>::from(name.name.as_str()),
        );
        let column = r::ResolvedColumn::new(id, "$element_table", Arc::clone(&name), ty);
        self.recorded_column_access.insert(column.id);
        NamedColumn::explicit(name, column)
    }

    fn resolve_property_specification(
        &mut self,
        graph: &dyn PropertyGraph,
        specification: &ast::GraphPropertySpecification,
        element: &NamedColumn,
        working_names: &[NamedColumn],
    ) -> Result<Option<r::Expr>> {
        let Type::GraphElement(element_type) = &element.column.ty else {
            unreachable!("graph element binding minted a graph element column")
        };
        let scope = self.graph_pattern_filter_scope(std::slice::from_ref(element), working_names);
        let mut equalities = Vec::with_capacity(specification.properties.len());
        for property in &specification.properties {
            let name = property.name.name.as_str();
            let Some(property_type) = element_type.find_property_type(name) else {
                return Err(Error::invalid_clause(
                    Some(property.name.span),
                    format!(
                        "Property {name} is not exposed by element type {}",
                        element_type.debug_string()
                    ),
                ));
            };
            let declaration =
                crate::analyzer::graph::declared_property(graph, name, property.name.span)?;
            let access = r::Expr::GraphGetElementProperty(Box::new(r::GraphGetElementProperty {
                expr: Box::new(r::Expr::local_column_ref(element.column.clone())),
                property: declaration,
                ty: property_type.ty().clone(),
            }));
            let value = self
                .in_context(ExprContext::clause("Property value expr"), |analyzer| {
                    analyzer.resolve_expr(&property.value, &scope)
                })?;
            let value_span = property.value.unparenthesized().span();
            equalities.push(self.resolve_operator(
                BuiltinFunction::InternalEqual,
                vec![access, value],
                &|index| (index == 1).then_some(value_span),
                property.span,
            )?);
        }
        self.combine_graph_filter_exprs(equalities, specification.span)
    }

    fn resolve_element_filter(
        &mut self,
        graph: &dyn PropertyGraph,
        filler: &ast::GraphElementPatternFiller,
        element: &NamedColumn,
        working_names: &[NamedColumn],
    ) -> Result<Option<r::Expr>> {
        if let (Some(_), Some(where_clause)) = (&filler.properties, &filler.where_clause) {
            return Err(Error::invalid_clause(
                Some(where_clause.span),
                "WHERE clause cannot be used together with property specification",
            ));
        }
        if let Some(properties) = &filler.properties {
            return self.resolve_property_specification(graph, properties, element, working_names);
        }
        self.resolve_graph_where_clause(
            filler.where_clause.as_deref(),
            &self.graph_pattern_filter_scope(std::slice::from_ref(element), working_names),
            false,
        )
    }
}

pub(super) fn resolve_label_expr(
    graph: &dyn PropertyGraph,
    filter: Option<&ast::GraphLabelFilter>,
    kind: GraphElementKind,
) -> Result<r::GraphLabelExpr> {
    let Some(filter) = filter else {
        return Ok(r::GraphLabelExpr::Nary {
            op: r::GraphLabelLogicalOp::Or,
            operand_list: vec![
                r::GraphLabelExpr::Wildcard {
                    parse_location: None,
                },
                r::GraphLabelExpr::Nary {
                    op: r::GraphLabelLogicalOp::Not,
                    operand_list: vec![r::GraphLabelExpr::Wildcard {
                        parse_location: None,
                    }],
                    parse_location: None,
                },
            ],
            parse_location: None,
        });
    };
    resolve_label_expr_inner(graph, &filter.expr, kind)
}

fn resolve_label_expr_inner(
    graph: &dyn PropertyGraph,
    expr: &ast::GraphLabelExpr,
    kind: GraphElementKind,
) -> Result<r::GraphLabelExpr> {
    let parse_location = Some(expr.span());
    match expr {
        ast::GraphLabelExpr::Wildcard { .. } => Ok(r::GraphLabelExpr::Wildcard { parse_location }),
        ast::GraphLabelExpr::Label(ast_label) => {
            let name = ast_label.name.name.as_str();
            let Some(label) = graph.find_label(name) else {
                return Err(Error::invalid_clause(
                    Some(ast_label.span),
                    format!("Label {name} not found in property graph {}", graph.name()),
                ));
            };
            if !label_applies_to_kind(graph, &label, kind) {
                let (used, valid) = match kind {
                    GraphElementKind::Node => ("node", "edge"),
                    GraphElementKind::Edge => ("edge", "node"),
                };
                return Err(Error::invalid_clause(
                    Some(ast_label.span),
                    format!(
                        "Label {} is only valid for {valid}s, but used here on a {used}",
                        label.name()
                    ),
                ));
            }
            Ok(r::GraphLabelExpr::Label(r::GraphLabel {
                label: Some(label),
                label_name: None,
                parse_location,
            }))
        }
        ast::GraphLabelExpr::Operation(operation) => Ok(r::GraphLabelExpr::Nary {
            op: match operation.op {
                ast::GraphLabelOp::Not => r::GraphLabelLogicalOp::Not,
                ast::GraphLabelOp::And => r::GraphLabelLogicalOp::And,
                ast::GraphLabelOp::Or => r::GraphLabelLogicalOp::Or,
            },
            operand_list: operation
                .operands
                .iter()
                .map(|operand| resolve_label_expr_inner(graph, operand, kind))
                .collect::<Result<_>>()?,
            parse_location,
        }),
    }
}

fn label_applies_to_kind(
    graph: &dyn PropertyGraph,
    label: &Arc<GraphElementLabel>,
    kind: GraphElementKind,
) -> bool {
    let carried = |labels: &[Arc<GraphElementLabel>]| {
        labels.iter().any(|candidate| Arc::ptr_eq(candidate, label))
    };
    match kind {
        GraphElementKind::Node => graph
            .node_tables()
            .iter()
            .any(|table| carried(table.element().labels())),
        GraphElementKind::Edge => graph
            .edge_tables()
            .iter()
            .any(|table| carried(table.element().labels())),
    }
}

fn label_expr_matches(expr: &r::GraphLabelExpr, labels: &[Arc<GraphElementLabel>]) -> bool {
    match expr {
        r::GraphLabelExpr::Label(label) => label.label.as_ref().is_some_and(|wanted| {
            labels
                .iter()
                .any(|candidate| Arc::ptr_eq(candidate, wanted))
        }),
        r::GraphLabelExpr::Wildcard { .. } => !labels.is_empty(),
        r::GraphLabelExpr::Nary {
            op, operand_list, ..
        } => match op {
            r::GraphLabelLogicalOp::Not => {
                debug_assert_eq!(operand_list.len(), 1);
                !label_expr_matches(&operand_list[0], labels)
            }
            r::GraphLabelLogicalOp::And => operand_list
                .iter()
                .all(|operand| label_expr_matches(operand, labels)),
            r::GraphLabelLogicalOp::Or => operand_list
                .iter()
                .any(|operand| label_expr_matches(operand, labels)),
        },
    }
}

fn element_type<'a>(
    graph: &dyn PropertyGraph,
    kind: GraphElementKind,
    element_tables: impl IntoIterator<Item = &'a crate::catalog::GraphElementTable>,
) -> Type {
    let mut properties: Vec<GraphPropertyType> = Vec::new();
    let mut element_table_names = Vec::new();
    for table in element_tables {
        element_table_names.push(table.name().to_string());
        for definition in table.property_definitions() {
            let declaration = definition.declaration();
            if !properties
                .iter()
                .any(|property| property.name().eq_ignore_case(declaration.name()))
            {
                properties.push(GraphPropertyType::new(
                    declaration.name(),
                    declaration.ty().clone(),
                ));
            }
        }
    }
    Type::GraphElement(Arc::new(GraphElementType::new_with_element_tables(
        graph.name_path().iter().cloned(),
        kind,
        element_table_names,
        properties,
    )))
}

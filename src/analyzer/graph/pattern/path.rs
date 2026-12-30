use std::sync::Arc;

use crate::ast;
use crate::bigquery::deferred_errors::Before;
use crate::catalog::PropertyGraph;
use crate::error::Result;
use crate::resolved as r;
use crate::types::{GraphElementKind, GraphElementType, GraphPathType, Type};

use super::super::super::{Analyzer, NamedColumn};
use super::super::GRAPH_TABLE_PRODUCER;

impl Analyzer<'_> {
    pub(super) fn bind_named_graph_path(
        &mut self,
        graph: &PropertyGraph,
        name: &ast::Identifier,
        path: &[r::Scan],
    ) -> NamedColumn {
        let mut elements = Vec::new();
        add_element_types(path, &mut elements);
        let element = |kind| common_element_type(graph, &elements, kind);
        let ty = Type::GraphPath(Arc::new(GraphPathType {
            node_type: element(GraphElementKind::Node),
            edge_type: element(GraphElementKind::Edge),
        }));
        let column = self.new_column(GRAPH_TABLE_PRODUCER, Arc::clone(&name.name), ty);
        self.recorded_column_access.insert(column.id);
        NamedColumn::explicit_of(column)
    }

    pub(super) fn quantify_graph_names(
        &mut self,
        names: &[NamedColumn],
    ) -> (Vec<NamedColumn>, Vec<r::GraphMakeArrayVariable>) {
        let mut group_names = Vec::with_capacity(names.len());
        let mut variables = Vec::with_capacity(names.len());
        for named in names {
            let array = self.new_column(
                named.column.table_name.as_ref(),
                named.name.as_ref(),
                Type::Array(Arc::new(named.column.ty.clone())),
            );
            variables.push(r::GraphMakeArrayVariable {
                element: named.column.clone(),
                array: array.clone(),
            });
            group_names.push(NamedColumn::explicit(named.name.clone(), array));
        }
        (group_names, variables)
    }

    pub(super) fn graph_path_endpoint(&mut self, name: &str, ty: Type) -> r::ResolvedColumn {
        let column = self.new_column("$path_scan", name, ty);
        self.recorded_column_access.insert(column.id);
        column
    }

    pub(super) fn resolve_graph_path_mode(
        &mut self,
        mode: Option<&ast::GraphPathMode>,
    ) -> Option<ast::GraphPathModeKind> {
        let mode = mode?.mode;
        if mode == ast::GraphPathModeKind::Simple {
            self.deferred_errors
                .defer(Before::Rules, invalid!("SIMPLE path mode not supported"));
        }
        Some(mode)
    }

    pub(super) fn resolve_graph_path_search_prefix(
        &mut self,
        prefix: Option<&ast::GraphPathSearchPrefix>,
    ) -> Result<Option<r::GraphPathSearchPrefix>> {
        let Some(prefix) = prefix else {
            return Ok(None);
        };
        // BigQuery has no path count: `ANY 2` and `SHORTEST 2` are rejected at the count.
        if let Some(count) = &prefix.count {
            reject!(
                count.count.span(),
                "Path search prefix with path count is not supported"
            );
        }
        Ok(match prefix.kind {
            ast::GraphPathSearchPrefixKind::Any => Some(r::GraphPathSearchPrefix::Any),
            ast::GraphPathSearchPrefixKind::Shortest => Some(r::GraphPathSearchPrefix::Shortest),
            ast::GraphPathSearchPrefixKind::Cheapest => Some(r::GraphPathSearchPrefix::Cheapest),
            ast::GraphPathSearchPrefixKind::All => None,
            ast::GraphPathSearchPrefixKind::AllShortest => {
                reject!(prefix.span, "ALL SHORTEST search is unimplemented");
            }
            ast::GraphPathSearchPrefixKind::AllCheapest => {
                reject!(prefix.span, "ALL CHEAPEST search is not supported");
            }
        })
    }
}

/// The types of the nodes and edges that `scans` find, with those in repetitions and those that
/// have no variable.
fn add_element_types<'s>(scans: &'s [r::Scan], elements: &mut Vec<&'s GraphElementType>) {
    for scan in scans {
        let columns = match scan {
            r::Scan::GraphNode(node) => &node.column_list,
            r::Scan::GraphEdge(edge) => &edge.column_list,
            r::Scan::GraphPath(path) => {
                add_element_types(&path.input_scan_list, elements);
                continue;
            }
            _ => unreachable!("a graph path has nodes, edges and paths"),
        };
        elements.extend(columns.iter().filter_map(|column| match &column.ty {
            Type::GraphElement(element) => Some(&**element),
            _ => None,
        }));
    }
}

/// The type that the nodes, or the edges, of a path share.
fn common_element_type(
    graph: &PropertyGraph,
    elements: &[&GraphElementType],
    kind: GraphElementKind,
) -> Arc<GraphElementType> {
    let elements = elements.iter().filter(|element| element.kind == kind);
    let tables = elements
        .clone()
        .flat_map(|element| &element.element_table_names);
    let properties = elements.flat_map(|element| &element.property_types);
    Arc::new(GraphElementType::new(
        &graph.name_path,
        kind,
        tables,
        properties.cloned().collect(),
    ))
}

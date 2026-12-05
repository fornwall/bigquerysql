use std::sync::Arc;

use crate::ast;
use crate::catalog::PropertyGraph;
use crate::error::{Error, Result};
use crate::resolved as r;
use crate::types::{GraphElementKind, GraphElementType, GraphPathType, GraphPropertyType, Type};

use super::super::super::{Analyzer, NamedColumn};

impl Analyzer<'_> {
    pub(super) fn bind_named_graph_path(
        &mut self,
        graph: &dyn PropertyGraph,
        name: &ast::Identifier,
        element_columns: &[r::ResolvedColumn],
    ) -> NamedColumn {
        let node_type = common_element_type(graph, element_columns, GraphElementKind::Node)
            .expect("a graph path has at least one node");
        let edge_type = common_element_type(graph, element_columns, GraphElementKind::Edge)
            .unwrap_or_else(|| {
                Arc::new(GraphElementType::new(
                    graph.name_path().iter().cloned(),
                    GraphElementKind::Edge,
                    Vec::new(),
                ))
            });
        let ty = Type::GraphPath(Arc::new(GraphPathType::new(node_type, edge_type)));
        let column = self.new_column("$graph_table", name.name.as_str(), ty);
        self.recorded_column_access.insert(column.id);
        NamedColumn::explicit_of(column)
    }

    pub(super) fn resolve_graph_path_mode(
        &mut self,
        mode: Option<&ast::GraphPathMode>,
    ) -> Option<r::GraphPathMode> {
        let mode = mode.map(|mode| match mode.mode {
            ast::GraphPathModeKind::Walk => r::GraphPathMode::Walk,
            ast::GraphPathModeKind::Trail => r::GraphPathMode::Trail,
            ast::GraphPathModeKind::Simple => r::GraphPathMode::Simple,
            ast::GraphPathModeKind::Acyclic => r::GraphPathMode::Acyclic,
        })?;
        if mode == r::GraphPathMode::Simple {
            self.collected_rejections.note(
                crate::product::rejection_priority::RejectionPriority::GraphPathModeSimple,
                crate::product::SIMPLE_PATH_MODE_IS_NOT_SUPPORTED,
            );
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
        let path_count = prefix
            .count
            .as_ref()
            .map(|count| self.resolve_graph_search_prefix_count(&count.count, count.span))
            .transpose()?;
        let prefix_type = match prefix.kind {
            ast::GraphPathSearchPrefixKind::Any => r::GraphPathSearchPrefixType::Any,
            ast::GraphPathSearchPrefixKind::Shortest => r::GraphPathSearchPrefixType::Shortest,
            ast::GraphPathSearchPrefixKind::Cheapest => r::GraphPathSearchPrefixType::Cheapest,
            ast::GraphPathSearchPrefixKind::All => return Ok(None),
            ast::GraphPathSearchPrefixKind::AllShortest => {
                return Err(Error::invalid_clause(
                    Some(prefix.span),
                    "ALL SHORTEST search is unimplemented",
                ));
            }
            ast::GraphPathSearchPrefixKind::AllCheapest => {
                return Err(Error::invalid_clause(
                    Some(prefix.span),
                    "ALL CHEAPEST search is not supported",
                ));
            }
        };
        Ok(Some(r::GraphPathSearchPrefix {
            prefix_type,
            path_count,
        }))
    }

    fn resolve_graph_search_prefix_count(
        &mut self,
        count: &ast::Expr,
        span: crate::error::Span,
    ) -> Result<r::Expr> {
        let resolved = self.resolve_expr(count, &crate::analyzer::Scope::empty())?;
        if !super::super::is_int64_literal_or_parameter(&resolved) {
            return Err(Error::invalid_clause_argument(
                Some(count.span()),
                "graph search prefix k expects an integer literal or parameter",
            ));
        }
        if matches!(
            resolved,
            r::Expr::Literal {
                value: r::Value::Int64(value),
                ..
            } if value < 0
        ) {
            return Err(Error::invalid_clause(
                Some(span),
                "Value of search prefix path count must be a non-negative integer",
            ));
        }
        Ok(resolved)
    }
}

fn common_element_type(
    graph: &dyn PropertyGraph,
    columns: &[r::ResolvedColumn],
    kind: GraphElementKind,
) -> Option<Arc<GraphElementType>> {
    let mut properties = Vec::<GraphPropertyType>::new();
    let mut element_table_names = Vec::<String>::new();
    let mut found = false;
    for column in columns {
        let Type::GraphElement(element) = &column.ty else {
            continue;
        };
        if element.element_kind() != kind {
            continue;
        }
        found = true;
        for table_name in element.element_table_names() {
            if !element_table_names
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(table_name))
            {
                element_table_names.push(table_name.clone());
            }
        }
        for property in element.property_types() {
            if !properties
                .iter()
                .any(|existing| existing.name().eq_ignore_ascii_case(property.name()))
            {
                properties.push(property.clone());
            }
        }
    }
    found.then(|| {
        Arc::new(GraphElementType::new_with_element_tables(
            graph.name_path().iter().cloned(),
            kind,
            element_table_names,
            properties,
        ))
    })
}

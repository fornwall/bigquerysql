use crate::analyzer::Analyzer;
use crate::catalog::PropertyGraph;
use crate::error::{AnalysisKind, Error, Result, Span};
use crate::resolved as r;
use crate::types::{GraphElementType, Type};
use std::sync::Arc;

impl Analyzer<'_> {
    pub(crate) fn resolve_graph_element_property_access(
        &self,
        element: r::Expr,
        name: &str,
        span: Span,
    ) -> Result<r::Expr> {
        let graph = self.property_graph_of(element_type(&element), Some(span))?;
        property_access(&graph, element, name, span)
    }
}

pub(super) fn property_access(
    graph: &PropertyGraph,
    element: r::Expr,
    name: &str,
    span: Span,
) -> Result<r::Expr> {
    let element_type = element_type(&element);
    if element_type.find_property_type(name).is_none() {
        reject!(
            span,
            "Property {name} is not exposed by element type {}",
            element_type.debug_string()
        );
    }
    let property = graph.property_declaration(name).ok_or_else(|| {
        Error::analysis_of(
            AnalysisKind::CatalogFailure,
            span,
            format!("No declaration found for property '{name}'."),
        )
    })?;
    Ok(r::Expr::GraphGetElementProperty(Box::new(
        r::GraphGetElementProperty {
            expr: Box::new(element),
            property: Arc::clone(property),
        },
    )))
}

fn element_type(element: &r::Expr) -> &GraphElementType {
    match element.ty() {
        Type::GraphElement(element_type) => element_type,
        other => unreachable!("a graph property is read from an element, not a {other}"),
    }
}

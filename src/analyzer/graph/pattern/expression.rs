use super::*;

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
        let ty = element_type.debug_string();
        reject!(span, "Property {name} is not exposed by element type {ty}");
    }
    let property = graph.property_declaration(name).ok_or_else(|| {
        let message = format!("No declaration found for property '{name}'.");
        Error::analysis_of(AnalysisKind::CatalogFailure, span, message)
    })?;
    let property = r::GraphGetElementProperty {
        expr: Box::new(element),
        property: Arc::clone(property),
    };
    Ok(r::Expr::GraphGetElementProperty(Box::new(property)))
}

fn element_type(element: &r::Expr) -> &GraphElementType {
    match element.ty() {
        Type::GraphElement(element_type) => element_type,
        other => unreachable!("a graph property is read from an element, not a {other}"),
    }
}

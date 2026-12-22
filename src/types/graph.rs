use std::hash::{Hash, Hasher};
use std::sync::Arc;

use crate::ascii::{CaseInsensitiveName, EqIgnoreCase as _, same_names};
use crate::lexer::keyword::to_identifier_literal;
use crate::stable_sort;

use super::structural::{Comparison, TypeComparisons};
use super::{NameStyle, Type, name_with_fields};

/// Whether a graph element is a node or an edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GraphElementKind {
    /// A node, typed `GRAPH_NODE`.
    Node,
    /// An edge, typed `GRAPH_EDGE`.
    Edge,
}

impl GraphElementKind {
    pub(crate) fn type_name(self) -> &'static str {
        match self {
            GraphElementKind::Node => "GRAPH_NODE",
            GraphElementKind::Edge => "GRAPH_EDGE",
        }
    }
}

/// A property's name and type within a [`GraphElementType`]; names compare case-insensitively.
#[derive(Debug, Clone)]
pub struct GraphPropertyType {
    name: String,
    ty: Type,
}

impl GraphPropertyType {
    /// # Panics
    ///
    /// If `name` is empty.
    pub fn new(name: impl Into<String>, ty: Type) -> Self {
        let name = name.into();
        assert!(
            !name.is_empty(),
            "a graph property type name is never empty"
        );
        GraphPropertyType { name, ty }
    }

    /// The property name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The property's value type.
    pub fn ty(&self) -> &Type {
        &self.ty
    }
}

impl PartialEq for GraphPropertyType {
    fn eq(&self, other: &Self) -> bool {
        self.name.eq_ignore_case(&other.name) && self.ty == other.ty
    }
}

impl Eq for GraphPropertyType {}

impl Hash for GraphPropertyType {
    fn hash<H: Hasher>(&self, state: &mut H) {
        CaseInsensitiveName(&self.name).hash(state);
        self.ty.hash(state);
    }
}

/// The type of a node or edge of one property graph: its kind and the properties it exposes.
#[derive(Debug, Clone)]
pub struct GraphElementType {
    graph_reference: Vec<String>,
    element_kind: GraphElementKind,
    element_table_names: Vec<String>,
    property_types: Vec<GraphPropertyType>,
}

impl GraphElementType {
    /// An element type without element table names.
    ///
    /// # Panics
    ///
    /// If `graph_reference` is empty or has an empty part, or property names repeat
    /// case-insensitively.
    pub fn new(
        graph_reference: impl IntoIterator<Item = impl Into<String>>,
        element_kind: GraphElementKind,
        property_types: Vec<GraphPropertyType>,
    ) -> Self {
        Self::new_with_element_tables(
            graph_reference,
            element_kind,
            Vec::<String>::new(),
            property_types,
        )
    }

    /// An element type that also records which element tables its values may come from.
    ///
    /// # Panics
    ///
    /// If `graph_reference` is empty or has an empty part, an element table name is empty,
    /// or element table names or property names repeat case-insensitively.
    pub(crate) fn new_with_element_tables(
        graph_reference: impl IntoIterator<Item = impl Into<String>>,
        element_kind: GraphElementKind,
        element_table_names: impl IntoIterator<Item = impl Into<String>>,
        mut property_types: Vec<GraphPropertyType>,
    ) -> Self {
        let graph_reference: Vec<String> = graph_reference.into_iter().map(Into::into).collect();
        let mut element_table_names: Vec<String> =
            element_table_names.into_iter().map(Into::into).collect();
        assert!(
            !graph_reference.is_empty(),
            "a graph element type's graph reference is never empty"
        );
        assert!(
            graph_reference.iter().all(|part| !part.is_empty()),
            "a graph reference component is never empty"
        );
        assert!(
            element_table_names.iter().all(|name| !name.is_empty()),
            "a graph element table name is never empty"
        );
        stable_sort::sort_by(&mut element_table_names, |left, right| {
            CaseInsensitiveName(left).cmp(&CaseInsensitiveName(right))
        });
        stable_sort::sort_by(&mut property_types, |left, right| {
            CaseInsensitiveName(left.name()).cmp(&CaseInsensitiveName(right.name()))
        });
        assert!(
            element_table_names
                .windows(2)
                .all(|pair| !pair[0].eq_ignore_case(&pair[1])),
            "a graph element type cannot retain an element table twice"
        );
        assert!(
            property_types
                .windows(2)
                .all(|pair| !pair[0].name.eq_ignore_case(&pair[1].name)),
            "a graph element type cannot declare a property name twice"
        );
        GraphElementType {
            graph_reference,
            element_kind,
            element_table_names,
            property_types,
        }
    }

    /// The path of the property graph.
    pub fn graph_reference(&self) -> &[String] {
        &self.graph_reference
    }

    /// Whether elements are nodes or edges.
    pub(crate) fn element_kind(&self) -> GraphElementKind {
        self.element_kind
    }

    /// The element tables values may come from, sorted case-insensitively.
    pub fn element_table_names(&self) -> &[String] {
        &self.element_table_names
    }

    /// Whether elements are nodes.
    pub fn is_node(&self) -> bool {
        self.element_kind == GraphElementKind::Node
    }

    /// Whether elements are edges.
    pub fn is_edge(&self) -> bool {
        self.element_kind == GraphElementKind::Edge
    }

    /// The properties, sorted case-insensitively by name.
    pub fn property_types(&self) -> &[GraphPropertyType] {
        &self.property_types
    }

    /// The property named `name`, compared case-insensitively.
    pub(crate) fn find_property_type(&self, name: &str) -> Option<&GraphPropertyType> {
        self.property_types
            .binary_search_by(|property| {
                CaseInsensitiveName(property.name()).cmp(&CaseInsensitiveName(name))
            })
            .ok()
            .map(|at| &self.property_types[at])
    }

    pub(crate) fn coerces_to(&self, other: &Self) -> bool {
        same_names(&self.graph_reference, &other.graph_reference)
            && self.element_kind == other.element_kind
            && self.property_types.iter().all(|property| {
                other
                    .find_property_type(property.name())
                    .is_some_and(|target| property.ty().equals(target.ty()))
            })
    }

    pub(crate) fn debug_string(&self) -> String {
        self.name_in(NameStyle::Debug)
    }

    pub(super) fn name_in(&self, style: NameStyle) -> String {
        let graph = self
            .graph_reference
            .iter()
            .map(|part| to_identifier_literal(part))
            .collect::<Vec<_>>()
            .join(".");
        let property_style = match style {
            NameStyle::Sql => NameStyle::Message,
            NameStyle::Internal => NameStyle::InternalMessage,
            other => other,
        };
        name_with_fields(
            format!("{}({graph})<", self.element_kind.type_name()),
            self.property_types
                .iter()
                .map(|property| (Some(property.name()), property.ty())),
            style.field_limit(),
            |ty| ty.name_in(property_style),
        )
    }
}

impl PartialEq for GraphElementType {
    fn eq(&self, other: &Self) -> bool {
        TypeComparisons::default().graph_elements(self, other, Comparison::Exact)
    }
}

impl Eq for GraphElementType {}

impl Hash for GraphElementType {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.element_kind.hash(state);
        for name in self.graph_reference.iter().chain(&self.element_table_names) {
            CaseInsensitiveName(name).hash(state);
        }
        for property in &self.property_types {
            CaseInsensitiveName(&property.name).hash(state);
        }
    }
}

/// The type of a path through one property graph, `GRAPH_PATH`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct GraphPathType {
    node_type: Arc<GraphElementType>,
    edge_type: Arc<GraphElementType>,
}

impl GraphPathType {
    /// # Panics
    ///
    /// If `node_type` is not a node type, `edge_type` is not an edge type, or they belong to
    /// different graphs.
    pub fn new(node_type: Arc<GraphElementType>, edge_type: Arc<GraphElementType>) -> Self {
        assert!(
            node_type.is_node(),
            "a graph path's node type must be a node"
        );
        assert!(
            edge_type.is_edge(),
            "a graph path's edge type must be an edge"
        );
        assert!(
            same_names(node_type.graph_reference(), edge_type.graph_reference()),
            "a graph path's node and edge types must reference the same graph"
        );
        GraphPathType {
            node_type,
            edge_type,
        }
    }

    /// The type of the path's nodes.
    pub fn node_type(&self) -> &Arc<GraphElementType> {
        &self.node_type
    }

    /// The type of the path's edges.
    pub fn edge_type(&self) -> &Arc<GraphElementType> {
        &self.edge_type
    }

    pub(super) fn name_in(&self, style: NameStyle) -> String {
        let (node, edge) = (self.node_type.name_in(style), self.edge_type.name_in(style));
        match style {
            NameStyle::Debug => format!("PATH<node: {node}, edge: {edge}>"),
            _ => format!("PATH<{node}, {edge}>"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_graph_reference_matches_element_by_element_and_never_across_a_dot() {
        let element = |graph_reference: &[&str]| {
            GraphElementType::new(graph_reference.to_vec(), GraphElementKind::Node, Vec::new())
        };
        let graph = element(&["catalog", "Graph"]);
        assert_eq!(graph, element(&["CATALOG", "graph"]));
        assert_ne!(graph, element(&["catalog"]));
        assert_ne!(graph, element(&["catalog.Graph"]));
    }
}

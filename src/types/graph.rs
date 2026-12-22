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
    /// The property name.
    pub name: String,
    /// The property's value type.
    pub ty: Type,
}

impl GraphPropertyType {
    /// The property `name` of type `ty`.
    pub fn new(name: impl Into<String>, ty: Type) -> Self {
        let name = name.into();
        GraphPropertyType { name, ty }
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
///
/// [`new`](Self::new) sorts the element tables and the properties case-insensitively by name.
#[derive(Debug, Clone)]
pub struct GraphElementType {
    /// The path of the property graph.
    pub graph_reference: Vec<String>,
    /// Whether elements are nodes or edges.
    pub kind: GraphElementKind,
    /// The element tables that values may come from.
    pub element_table_names: Vec<String>,
    /// The properties.
    pub property_types: Vec<GraphPropertyType>,
}

impl GraphElementType {
    /// An element type. The first of several properties or element tables of one name counts.
    pub fn new(
        graph_reference: impl IntoIterator<Item = impl Into<String>>,
        kind: GraphElementKind,
        element_table_names: impl IntoIterator<Item = impl Into<String>>,
        mut property_types: Vec<GraphPropertyType>,
    ) -> Self {
        let mut element_table_names: Vec<String> =
            element_table_names.into_iter().map(Into::into).collect();
        stable_sort::sort_by(&mut element_table_names, |left, right| {
            CaseInsensitiveName(left).cmp(&CaseInsensitiveName(right))
        });
        element_table_names.dedup_by(|next, first| next.eq_ignore_case(first));
        stable_sort::sort_by(&mut property_types, |left, right| {
            CaseInsensitiveName(&left.name).cmp(&CaseInsensitiveName(&right.name))
        });
        property_types.dedup_by(|next, first| next.name.eq_ignore_case(&first.name));
        GraphElementType {
            graph_reference: graph_reference.into_iter().map(Into::into).collect(),
            kind,
            element_table_names,
            property_types,
        }
    }

    /// The property named `name`, compared case-insensitively.
    pub(crate) fn find_property_type(&self, name: &str) -> Option<&GraphPropertyType> {
        let name = CaseInsensitiveName(name);
        let at = self
            .property_types
            .binary_search_by(|property| CaseInsensitiveName(&property.name).cmp(&name));
        Some(&self.property_types[at.ok()?])
    }

    pub(crate) fn coerces_to(&self, other: &Self) -> bool {
        same_names(&self.graph_reference, &other.graph_reference)
            && self.kind == other.kind
            && self.property_types.iter().all(|property| {
                other
                    .find_property_type(&property.name)
                    .is_some_and(|target| property.ty.equals(&target.ty))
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
            format!("{}({graph})<", self.kind.type_name()),
            self.property_types
                .iter()
                .map(|property| (Some(property.name.as_str()), &property.ty)),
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
        self.kind.hash(state);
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
    /// The type of the path's nodes.
    pub node_type: Arc<GraphElementType>,
    /// The type of the path's edges.
    pub edge_type: Arc<GraphElementType>,
}

impl GraphPathType {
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
            let tables = [""; 0];
            GraphElementType::new(
                graph_reference.to_vec(),
                GraphElementKind::Node,
                tables,
                vec![],
            )
        };
        let graph = element(&["catalog", "Graph"]);
        assert_eq!(graph, element(&["CATALOG", "graph"]));
        assert_ne!(graph, element(&["catalog"]));
        assert_ne!(graph, element(&["catalog.Graph"]));
    }
}

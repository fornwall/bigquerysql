use crate::ascii::EqIgnoreCase as _;
use crate::stable_sort;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use crate::ascii::{CaseInsensitiveName, same_names};
use crate::bigquery::type_name::ProductMode;
use crate::lexer::keyword::to_identifier_literal;

use super::{Type, TypeSpelling, compose_fields};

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
            !has_adjacent_ascii_case_duplicate(element_table_names.iter().map(String::as_str)),
            "a graph element type cannot retain an element table twice"
        );
        assert!(
            !has_adjacent_ascii_case_duplicate(property_types.iter().map(GraphPropertyType::name)),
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

    fn compose(&self, limit: usize, elem: impl Fn(&Type) -> String) -> String {
        compose_fields(
            format!(
                "{}({})<",
                self.element_kind.type_name(),
                self.graph_reference
                    .iter()
                    .map(|part| to_identifier_literal(part))
                    .collect::<Vec<_>>()
                    .join(".")
            ),
            self.property_types
                .iter()
                .take(limit)
                .map(|property| (Some(property.name()), elem(property.ty()))),
            self.property_types.len() > limit,
        )
    }

    pub(crate) fn type_name(&self, mode: ProductMode, property_limit: usize) -> String {
        self.compose(property_limit, |ty| {
            ty.spelled(mode, TypeSpelling::AbbreviatedForAMessage)
                .into_owned()
        })
    }

    pub(crate) fn debug_string(&self) -> String {
        self.compose(usize::MAX, Type::debug_string)
    }
}

impl PartialEq for GraphElementType {
    fn eq(&self, other: &Self) -> bool {
        same_names(&self.graph_reference, &other.graph_reference)
            && self.element_kind == other.element_kind
            && same_names(&self.element_table_names, &other.element_table_names)
            && self.property_types == other.property_types
    }
}

impl Eq for GraphElementType {}

impl Hash for GraphElementType {
    fn hash<H: Hasher>(&self, state: &mut H) {
        for part in &self.graph_reference {
            CaseInsensitiveName(part).hash(state);
        }
        self.element_kind.hash(state);
        for name in &self.element_table_names {
            CaseInsensitiveName(name).hash(state);
        }
        self.property_types.hash(state);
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

    pub(crate) fn type_name(&self, mode: ProductMode, property_limit: usize) -> String {
        format!(
            "PATH<{}, {}>",
            self.node_type.type_name(mode, property_limit),
            self.edge_type.type_name(mode, property_limit)
        )
    }

    pub(crate) fn debug_string(&self) -> String {
        format!(
            "PATH<node: {}, edge: {}>",
            self.node_type.debug_string(),
            self.edge_type.debug_string()
        )
    }
}

fn has_adjacent_ascii_case_duplicate<'a>(mut sorted: impl Iterator<Item = &'a str>) -> bool {
    let Some(mut previous) = sorted.next() else {
        return false;
    };
    sorted.any(|name| std::mem::replace(&mut previous, name).eq_ignore_case(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn property(name: &str, ty: Type) -> GraphPropertyType {
        GraphPropertyType::new(name, ty)
    }

    #[test]
    fn a_graph_reference_matches_element_by_element_and_never_across_a_dot() {
        let element = |graph_reference: &[&str]| {
            GraphElementType::new(graph_reference.to_vec(), GraphElementKind::Node, Vec::new())
        };
        assert_eq!(
            element(&["catalog", "Graph"]),
            element(&["CATALOG", "graph"])
        );
        assert_ne!(element(&["catalog", "Graph"]), element(&["catalog"]));
        assert_ne!(
            element(&["catalog.Graph"]),
            element(&["catalog", "Graph"]),
            "a graph reference is compared element by element, never by splitting an element on \
             '.' the way a catalog lookup path is: merging the two walkers would make \
             `catalog.Graph` and `catalog`.`Graph` the same property graph"
        );
    }

    #[test]
    fn properties_are_sorted_and_found_case_insensitively() {
        let ty = GraphElementType::new(
            ["catalog", "Graph"],
            GraphElementKind::Node,
            vec![
                property("z", Type::String),
                property("Alpha", Type::Int64),
                property("_private", Type::Bool),
                property("B", Type::Date),
                property("Å", Type::Bytes),
            ],
        );
        assert_eq!(ty.property_types()[0].name(), "_private");
        for (name, expected) in [
            ("_PRIVATE", &Type::Bool),
            ("ALPHA", &Type::Int64),
            ("b", &Type::Date),
            ("Z", &Type::String),
            ("Å", &Type::Bytes),
        ] {
            assert_eq!(
                ty.find_property_type(name).map(GraphPropertyType::ty),
                Some(expected)
            );
        }
        for missing in ["", "A", "Alpha2", "y", "zz", "å"] {
            assert!(ty.find_property_type(missing).is_none(), "{missing}");
        }
        let empty = GraphElementType::new(["g"], GraphElementKind::Node, Vec::new());
        assert!(empty.find_property_type("id").is_none());
    }

    #[test]
    fn mixed_case_names_have_case_insensitive_order_and_identity() {
        use std::collections::HashSet;

        let left = GraphElementType::new_with_element_tables(
            ["catalog", "g"],
            GraphElementKind::Node,
            ["aTable", "BTable"],
            vec![property("a", Type::Int64), property("B", Type::String)],
        );
        let right = GraphElementType::new_with_element_tables(
            ["CATALOG", "G"],
            GraphElementKind::Node,
            ["ATABLE", "btable"],
            vec![property("A", Type::Int64), property("b", Type::String)],
        );
        assert_eq!(left.element_table_names(), ["aTable", "BTable"]);
        assert_eq!(left.property_types()[0].name(), "a");
        assert_eq!(left.property_types()[1].name(), "B");
        assert_eq!(
            left.type_name(ProductMode::External, usize::MAX),
            "GRAPH_NODE(catalog.g)<a INT64, B STRING>"
        );
        assert_eq!(
            left.debug_string(),
            "GRAPH_NODE(catalog.g)<a INT64, B STRING>"
        );
        assert_eq!(left, right);
        assert_eq!(HashSet::from([left]).get(&right), Some(&right));

        let no_tables = GraphElementType::new(
            ["catalog", "Graph"],
            GraphElementKind::Node,
            vec![property("Name", Type::String)],
        );
        let no_tables_variant = GraphElementType::new(
            ["CATALOG", "graph"],
            GraphElementKind::Node,
            vec![property("name", Type::String)],
        );
        assert_eq!(no_tables, no_tables_variant);
        assert_eq!(
            HashSet::from([no_tables]).get(&no_tables_variant),
            Some(&no_tables_variant)
        );
    }

    #[test]
    #[should_panic(expected = "cannot declare a property name twice")]
    fn a_property_name_declared_twice_in_any_case_and_order_is_rejected() {
        GraphElementType::new(
            ["catalog", "g"],
            GraphElementKind::Node,
            vec![
                property("Id", Type::Int64),
                property("name", Type::String),
                property("ID", Type::Int64),
            ],
        );
    }

    #[test]
    #[should_panic(expected = "cannot retain an element table twice")]
    fn an_element_table_retained_twice_in_any_case_and_order_is_rejected() {
        GraphElementType::new_with_element_tables(
            ["catalog", "g"],
            GraphElementKind::Node,
            ["Person", "Account", "PERSON"],
            Vec::new(),
        );
    }

    #[test]
    fn element_table_identity_distinguishes_same_shaped_types() {
        let person = GraphElementType::new_with_element_tables(
            ["catalog", "Graph"],
            GraphElementKind::Node,
            ["PersonTable"],
            vec![property("id", Type::Int64)],
        );
        let account = GraphElementType::new_with_element_tables(
            ["catalog", "Graph"],
            GraphElementKind::Node,
            ["AccountTable"],
            vec![property("id", Type::Int64)],
        );
        assert_ne!(person, account);
    }

    #[test]
    fn element_and_path_names_match_upstream_short_and_debug_forms() {
        let node = Arc::new(GraphElementType::new(
            ["catalog", "g"],
            GraphElementKind::Node,
            vec![
                property("a", Type::Int64),
                property("b", Type::String),
                property("c", Type::Float32),
                property("d", Type::Bool),
            ],
        ));
        let edge = Arc::new(GraphElementType::new(
            ["CATALOG", "G"],
            GraphElementKind::Edge,
            vec![property("weight", Type::Float64)],
        ));
        let path = GraphPathType::new(Arc::clone(&node), Arc::clone(&edge));
        assert_eq!(
            node.type_name(ProductMode::External, 3),
            "GRAPH_NODE(catalog.g)<a INT64, b STRING, c FLOAT32, ...>"
        );
        assert_eq!(
            path.debug_string(),
            "PATH<node: GRAPH_NODE(catalog.g)<a INT64, b STRING, c FLOAT, d BOOL>, \
             edge: GRAPH_EDGE(CATALOG.G)<weight DOUBLE>>"
        );
    }
}

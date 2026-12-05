#![allow(
    missing_docs,
    reason = "fields and variants are named after GoogleSQL's parse tree"
)]

use super::dump::{Dump, Dumper, node};
use super::{Alias, ColumnList, CreateScope, Expr, Identifier, OptionsList, PathExpression, Type};
use crate::labelled_enum::labelled_enum;

node!(
    /// `CREATE PROPERTY GRAPH name NODE TABLES (...) [EDGE TABLES (...)]`.
    create CreatePropertyGraphStatement {
        !name: PathExpression, !node_tables: GraphElementTableList,
        ?edge_tables: GraphElementTableList, ?options: OptionsList, -scope: CreateScope,
        -is_or_replace: bool, -is_if_not_exists: bool,
    }
);

node! {
    /// The node or edge tables of a property graph definition.
    GraphElementTableList { ..tables: GraphElementTable },
    /// One node or edge table of a property graph; edge tables set `source` and `destination`.
    GraphElementTable {
        !name: PathExpression, ?alias: Alias, ?key: ColumnList,
        ?source: GraphNodeTableReference, ?destination: GraphNodeTableReference,
        !label_properties: GraphElementLabelAndPropertiesList,
        ?dynamic_label: GraphDynamicLabel, ?dynamic_properties: GraphDynamicProperties,
        ?options: OptionsList, ..inlined_edges: GraphInlinedEdgeDefinition,
    },
}

labelled_enum! {
    /// Which endpoint of an edge a node reference names.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum GraphNodeReferenceKind {
        /// `SOURCE`
        Source => "SOURCE",
        /// `DESTINATION`
        Destination => "DESTINATION",
    }
    fn label(self) -> &'static str;
}

node!(
    /// `{SOURCE | DESTINATION} KEY (columns) REFERENCES node_table [(columns)]` of an edge
    /// table.
    GraphNodeTableReference
    label: |n| format!("GraphNodeTableReference({})", n.kind.label()), {
        -kind: GraphNodeReferenceKind, !table: Identifier, !edge_columns: ColumnList,
        ?node_columns: ColumnList,
    }
);

node!(
    /// `CREATE PROPERTY GRAPH TYPE name NODE TYPES (...) [EDGE TYPES (...)]`.
    create CreatePropertyGraphTypeStatement {
        !name: PathExpression, !node_types: GraphElementTypeList,
        ?edge_types: GraphElementTypeList, ?options: OptionsList, -scope: CreateScope,
        -is_or_replace: bool, -is_if_not_exists: bool,
    }
);

node! {
    /// The node or edge types of a property graph type.
    GraphElementTypeList { ..types: GraphElementType },
    /// One node or edge type of a property graph type; edge types set `source` and
    /// `destination`.
    GraphElementType {
        !name: Identifier, ?source: GraphNodeTypeReference,
        ?destination: GraphNodeTypeReference, ?properties: GraphPropertyDeclarationList,
        ?options: OptionsList,
    },
    /// The declared properties of a graph element type.
    GraphPropertyDeclarationList { ..declarations: GraphPropertyDeclaration },
    /// One `name type` property declaration.
    GraphPropertyDeclaration { !name: Identifier, !ty: Type, ?options: OptionsList },
}

node!(
    /// The node type an edge type's `SOURCE` or `DESTINATION` names.
    GraphNodeTypeReference
    label: |n| format!("GraphNodeTypeReference({})", n.kind.label()), {
        -kind: GraphNodeReferenceKind, !name: Identifier,
    }
);

node! {
    /// The labels of a graph element table, each with its properties.
    GraphElementLabelAndPropertiesList { ..items: GraphElementLabelAndProperties },
    /// `LABEL name [properties]`; `label` is `None` for `DEFAULT LABEL` and for properties
    /// written without a label.
    GraphElementLabelAndProperties {
        ?label: Identifier, ?options: OptionsList, !properties: GraphProperties,
    },
}

node!(
    /// The properties a graph element label exposes.
    GraphProperties { !kind: {GraphPropertiesKind} }
);

/// How a [`GraphProperties`] defines its properties.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum GraphPropertiesKind {
    /// `NO PROPERTIES`.
    NoProperties,
    /// `PROPERTIES [ARE] ALL COLUMNS [EXCEPT (...)]`, also implied by a label without a
    /// properties clause.
    AllColumns { except: Option<ColumnList> },
    /// `PROPERTIES (expression [AS name], ...)`.
    Derived(GraphDerivedPropertyList),
}

impl Dump for GraphPropertiesKind {
    fn dump(&self, d: &mut Dumper) {
        match self {
            GraphPropertiesKind::NoProperties => {}
            GraphPropertiesKind::AllColumns { except } => d.opt(except.as_ref()),
            GraphPropertiesKind::Derived(list) => list.dump(d),
        }
    }
}

node! {
    /// The properties of `PROPERTIES (...)`.
    GraphDerivedPropertyList { ..properties: GraphDerivedProperty },
    /// One `expression [AS name]` property.
    GraphDerivedProperty { !expr: Expr, ?alias: Alias, ?options: OptionsList },
    /// `DYNAMIC LABEL (expression)`.
    GraphDynamicLabel { !expr: Expr },
    /// `DYNAMIC PROPERTIES (expression)`.
    GraphDynamicProperties { !expr: Expr },
}

/// The direction an inlined edge definition declares.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GraphInlinedEdgeDirection {
    /// `FORWARDS`
    Forwards,
    /// `BACKWARDS`
    Backwards,
}

node!(
    /// `EDGE AS alias JOIN KEY (columns) REFERENCES table [(columns)] ...` inside a node table
    /// definition; `direction` is `None` when neither `FORWARDS` nor `BACKWARDS` is written.
    GraphInlinedEdgeDefinition {
        !alias: Alias, !join_columns: ColumnList, !target_table: Identifier,
        ?target_columns: ColumnList, -direction: Option<GraphInlinedEdgeDirection>,
        !label_properties: GraphElementLabelAndPropertiesList,
        ?dynamic_label: GraphDynamicLabel, ?dynamic_properties: GraphDynamicProperties,
        ?options: OptionsList,
    }
);

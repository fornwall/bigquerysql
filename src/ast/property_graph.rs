use super::node::node;
use super::{Alias, ColumnList, CreateScope, Expr, Identifier, OptionsList, PathExpression};
use crate::labelled_enum::labelled_enum;

node! {
    /// `CREATE PROPERTY GRAPH name NODE TABLES (...) [EDGE TABLES (...)]`.
    CreatePropertyGraphStatement {
        name: PathExpression, node_tables: GraphElementTableList,
        edge_tables: Option<GraphElementTableList>, options: Option<OptionsList>,
        +scope: CreateScope, +is_or_replace: bool, +is_if_not_exists: bool,
    },
    /// The node or edge tables of a property graph definition.
    list GraphElementTableList { GraphElementTable },
    /// One node or edge table of a property graph; edge tables set `source` and `destination`.
    GraphElementTable {
        name: PathExpression, alias: Option<Alias>, key: Option<ColumnList>,
        source: Option<GraphNodeTableReference>, destination: Option<GraphNodeTableReference>,
        label_properties: GraphElementLabelAndPropertiesList,
        dynamic_label: Option<GraphDynamicLabel>,
        dynamic_properties: Option<GraphDynamicProperties>, options: Option<OptionsList>,
        inlined_edges: Vec<GraphInlinedEdgeDefinition>,
    },
}

labelled_enum! {
    /// Which endpoint of an edge a node reference names.
    pub enum GraphNodeReferenceKind {
        /// `SOURCE`
        Source => "SOURCE",
        /// `DESTINATION`
        Destination => "DESTINATION",
    }
    pub(super) fn label(self) -> &'static str;
}

node! {
    /// `{SOURCE | DESTINATION} KEY (columns) REFERENCES node_table [(columns)]` of an edge
    /// table.
    GraphNodeTableReference {
        +kind: GraphNodeReferenceKind, table: Identifier, edge_columns: ColumnList,
        node_columns: Option<ColumnList>,
    },
    /// The labels of a graph element table, each with its properties.
    list GraphElementLabelAndPropertiesList { GraphElementLabelAndProperties },
    /// `LABEL name [properties]`; `label` is `None` for `DEFAULT LABEL` and for properties
    /// written without a label.
    GraphElementLabelAndProperties {
        label: Option<Identifier>, options: Option<OptionsList>, properties: GraphProperties,
    },
    /// The properties a graph element label exposes.
    GraphProperties { kind: GraphPropertiesKind },
    /// How a [`GraphProperties`] defines its properties.
    kind GraphPropertiesKind {
        /// `NO PROPERTIES`.
        NoProperties,
        /// `PROPERTIES [ARE] ALL COLUMNS [EXCEPT (...)]`, also implied by a label without a
        /// properties clause.
        AllColumns { except: Option<ColumnList> },
        /// `PROPERTIES (expression [AS name], ...)`.
        Derived(GraphDerivedPropertyList),
    },
    /// The properties of `PROPERTIES (...)`.
    list GraphDerivedPropertyList { GraphDerivedProperty },
    /// One `expression [AS name]` property.
    GraphDerivedProperty { expr: Expr, alias: Option<Alias>, options: Option<OptionsList> },
    /// `DYNAMIC LABEL (expression)`.
    GraphDynamicLabel { expr: Expr },
    /// `DYNAMIC PROPERTIES (expression)`.
    GraphDynamicProperties { expr: Expr },
}

/// The direction an inlined edge definition declares.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GraphInlinedEdgeDirection {
    /// `FORWARDS`
    Forwards,
    /// `BACKWARDS`
    Backwards,
}

node! {
    /// `EDGE AS alias JOIN KEY (columns) REFERENCES table [(columns)] ...` inside a node table
    /// definition; `direction` is `None` when neither `FORWARDS` nor `BACKWARDS` is written.
    GraphInlinedEdgeDefinition {
        alias: Alias, join_columns: ColumnList, target_table: Identifier,
        target_columns: Option<ColumnList>, -direction: Option<GraphInlinedEdgeDirection>,
        label_properties: GraphElementLabelAndPropertiesList,
        dynamic_label: Option<GraphDynamicLabel>,
        dynamic_properties: Option<GraphDynamicProperties>, options: Option<OptionsList>,
    },
}

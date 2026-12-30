use super::tree_types::tree_types;
use super::{CreateMode, Expr, ResolvedColumn, ResolvedOption, TableScan};
use crate::types::Type;

tree_types! {
    /// A `CREATE PROPERTY GRAPH` statement.
    pub struct CreatePropertyGraphStmt {
        pub name_path: Vec<String>,
        pub is_temp: bool,
        pub create_mode: CreateMode,
        pub node_table_list: Vec<GraphElementTable>,
        pub edge_table_list: Vec<GraphElementTable>,
        pub label_list: Vec<GraphElementLabel>,
        pub property_declaration_list: Vec<GraphPropertyDeclaration>,
        pub option_list: Vec<ResolvedOption>,
        pub connection: Option<String>,
    }

    /// A node or edge table of a property graph definition.
    pub struct GraphElementTable {
        pub alias: String,
        pub input_scan: TableScan,
        /// The columns that identify an element.
        pub key_list: Vec<ResolvedColumn> as read,
        /// The `SOURCE KEY ... REFERENCES` of an edge table.
        pub source_node_reference: Option<GraphNodeTableReference>,
        /// The `DESTINATION KEY ... REFERENCES` of an edge table.
        pub dest_node_reference: Option<GraphNodeTableReference>,
        pub label_name_list: Vec<String>,
        pub property_definition_list: Vec<GraphPropertyDefinition>,
    }

    /// How an edge table's columns reference the key of a node table.
    pub struct GraphNodeTableReference {
        /// The node table's alias.
        pub node_table_identifier: String,
        pub edge_table_column_list: Vec<ResolvedColumn> as read,
        pub node_table_column_list: Vec<ResolvedColumn> as read,
    }

    /// A label of a property graph definition and the properties it exposes.
    pub struct GraphElementLabel {
        pub name: String,
        pub property_declaration_name_list: Vec<String>,
        pub option_list: Vec<ResolvedOption>,
    }

    /// A property name and type, shared by every element table that defines it.
    pub struct GraphPropertyDeclaration {
        pub name: String,
        pub ty: Type,
    }

    /// The expression that computes a property for one element table.
    pub struct GraphPropertyDefinition {
        /// Whether the property is a measure, aggregated when read.
        pub is_measure: bool,
        pub expr: Expr,
        /// The expression's text as written.
        pub sql: String,
        pub property_declaration_name: String,
        pub option_list: Vec<ResolvedOption>,
    }
}

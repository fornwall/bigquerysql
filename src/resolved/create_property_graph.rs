use super::{CreateMode, CreateScope, Expr, ResolvedOption, TableScan};
use crate::types::Type;

#[derive(Debug, Clone, PartialEq)]
pub struct CreatePropertyGraphStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub name_path: Vec<String>,
    pub create_scope: CreateScope,
    pub create_mode: CreateMode,
    pub node_table_list: Vec<GraphElementTable>,
    pub edge_table_list: Vec<GraphElementTable>,
    pub label_list: Vec<GraphElementLabel>,
    pub property_declaration_list: Vec<GraphPropertyDeclaration>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GraphElementTable {
    pub alias: String,
    pub input_scan: TableScan,
    pub key_list: Vec<Expr>,
    pub source_node_reference: Option<GraphNodeTableReference>,
    pub dest_node_reference: Option<GraphNodeTableReference>,
    pub label_name_list: Vec<String>,
    pub property_definition_list: Vec<GraphPropertyDefinition>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GraphNodeTableReference {
    pub node_table_identifier: String,
    pub edge_table_column_list: Vec<Expr>,
    pub node_table_column_list: Vec<Expr>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GraphElementLabel {
    pub name: String,
    pub property_declaration_name_list: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GraphPropertyDeclaration {
    pub name: String,
    pub ty: Type,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GraphPropertyDefinition {
    pub is_measure: bool,
    pub expr: Expr,
    pub sql: String,
    pub property_declaration_name: String,
    pub option_list: Vec<ResolvedOption>,
}

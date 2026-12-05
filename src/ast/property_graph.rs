use super::dump::{Dump, Dumper, node};
use super::{Alias, ColumnList, CreateScope, Expr, Identifier, OptionsList, PathExpression, Type};
use crate::labelled_enum::labelled_enum;

node!(create CreatePropertyGraphStatement {
    !name: PathExpression, !node_tables: GraphElementTableList, ?edge_tables: GraphElementTableList,
    ?options: OptionsList, -scope: CreateScope, -is_or_replace: bool, -is_if_not_exists: bool,
});

node! {
    GraphElementTableList { ..tables: GraphElementTable },
    GraphElementTable {
        !name: PathExpression, ?alias: Alias, ?key: ColumnList, ?source: GraphNodeTableReference,
        ?destination: GraphNodeTableReference,
        !label_properties: GraphElementLabelAndPropertiesList, ?dynamic_label: GraphDynamicLabel,
        ?dynamic_properties: GraphDynamicProperties, ?options: OptionsList,
        ..inlined_edges: GraphInlinedEdgeDefinition,
    },
}

labelled_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum GraphNodeReferenceKind {
        Source => "SOURCE",
        Destination => "DESTINATION",
    }
    fn label(self) -> &'static str;
}

node!(GraphNodeTableReference label: |n| format!("GraphNodeTableReference({})", n.kind.label()), {
    -kind: GraphNodeReferenceKind, !table: Identifier, !edge_columns: ColumnList,
    ?node_columns: ColumnList,
});

node!(create CreatePropertyGraphTypeStatement {
    !name: PathExpression, !node_types: GraphElementTypeList, ?edge_types: GraphElementTypeList,
    ?options: OptionsList, -scope: CreateScope, -is_or_replace: bool, -is_if_not_exists: bool,
});

node! {
    GraphElementTypeList { ..types: GraphElementType },
    GraphElementType {
        !name: Identifier, ?source: GraphNodeTypeReference, ?destination: GraphNodeTypeReference,
        ?properties: GraphPropertyDeclarationList, ?options: OptionsList,
    },
    GraphPropertyDeclarationList { ..declarations: GraphPropertyDeclaration },
    GraphPropertyDeclaration { !name: Identifier, !ty: Type, ?options: OptionsList },
}

node!(GraphNodeTypeReference label: |n| format!("GraphNodeTypeReference({})", n.kind.label()), {
    -kind: GraphNodeReferenceKind, !name: Identifier,
});

node! {
    GraphElementLabelAndPropertiesList { ..items: GraphElementLabelAndProperties },
    GraphElementLabelAndProperties {
        ?label: Identifier, ?options: OptionsList, !properties: GraphProperties,
    },
}

node!(GraphProperties { !kind: {GraphPropertiesKind} });

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum GraphPropertiesKind {
    NoProperties,
    AllColumns { except: Option<ColumnList> },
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
    GraphDerivedPropertyList { ..properties: GraphDerivedProperty },
    GraphDerivedProperty { !expr: Expr, ?alias: Alias, ?options: OptionsList },
    GraphDynamicLabel { !expr: Expr },
    GraphDynamicProperties { !expr: Expr },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GraphInlinedEdgeDirection {
    Forwards,
    Backwards,
}

node!(GraphInlinedEdgeDefinition {
    !alias: Alias, !join_columns: ColumnList, !target_table: Identifier,
    ?target_columns: ColumnList, -direction: Option<GraphInlinedEdgeDirection>,
    !label_properties: GraphElementLabelAndPropertiesList, ?dynamic_label: GraphDynamicLabel,
    ?dynamic_properties: GraphDynamicProperties, ?options: OptionsList,
});

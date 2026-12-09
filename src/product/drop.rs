use crate::ast::SchemaObjectKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DropTarget {
    Analyzed,
    UnsupportedTargetType,
    OwnStatement,
    RejectedByTheParser,
}

pub(crate) const fn drop_target(kind: SchemaObjectKind) -> DropTarget {
    match kind {
        SchemaObjectKind::Table
        | SchemaObjectKind::View
        | SchemaObjectKind::Schema
        | SchemaObjectKind::ExternalTable
        | SchemaObjectKind::ExternalSchema
        | SchemaObjectKind::Model
        | SchemaObjectKind::Connection
        | SchemaObjectKind::Procedure
        | SchemaObjectKind::PropertyGraph => DropTarget::Analyzed,
        SchemaObjectKind::Index
        | SchemaObjectKind::Constant
        | SchemaObjectKind::Database
        | SchemaObjectKind::Sequence
        | SchemaObjectKind::ApproxView
        | SchemaObjectKind::LiveTable
        | SchemaObjectKind::PropertyGraphType => DropTarget::UnsupportedTargetType,
        SchemaObjectKind::SnapshotTable
        | SchemaObjectKind::SearchIndex
        | SchemaObjectKind::VectorIndex
        | SchemaObjectKind::AiIndex
        | SchemaObjectKind::Function
        | SchemaObjectKind::TableFunction
        | SchemaObjectKind::MaterializedView => DropTarget::OwnStatement,
        SchemaObjectKind::AggregateFunction => DropTarget::RejectedByTheParser,
    }
}

pub(crate) fn unsupported_target_type(kind: SchemaObjectKind) -> String {
    format!("Unsupported target type {} in DROP statement", kind.name())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lists kinds through a match that stops compiling once the enum gains a variant it lacks.
    macro_rules! every_kind {
        ($($kind:ident),+ $(,)?) => {{
            let _exhaustive = |kind: SchemaObjectKind| match kind {
                $(SchemaObjectKind::$kind)|+ => (),
            };
            [$(SchemaObjectKind::$kind),+]
        }};
    }

    #[test]
    fn a_kind_with_its_own_drop_node_is_exactly_a_kind_the_target_type_rule_never_reads() {
        let every_kind = every_kind! {
            Table, SnapshotTable, View, Schema, ExternalTable, ExternalSchema, Index, SearchIndex,
            VectorIndex, AiIndex, Constant, Database, Model, Connection, Sequence, Procedure,
            Function, TableFunction, AggregateFunction, ApproxView, MaterializedView, LiveTable,
            PropertyGraph, PropertyGraphType,
        };
        for kind in every_kind {
            assert_eq!(
                drop_target(kind) == DropTarget::OwnStatement,
                kind.drop_object_node_name().is_some(),
                "{} disagrees about whether a DROP builds it a node of its own",
                kind.name(),
            );
        }
    }
}

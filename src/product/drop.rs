use crate::ast::SchemaObjectKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DropTarget {
    Analyzed,
    UnsupportedTargetType,
    OwnStatement,
    RefusedByTheParser,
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
        SchemaObjectKind::AggregateFunction => DropTarget::RefusedByTheParser,
    }
}

pub(crate) fn unsupported_target_type(kind: SchemaObjectKind) -> String {
    format!("Unsupported target type {} in DROP statement", kind.name())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_SCHEMA_OBJECT_KINDS: &[SchemaObjectKind] = &[
        SchemaObjectKind::Table,
        SchemaObjectKind::SnapshotTable,
        SchemaObjectKind::View,
        SchemaObjectKind::Schema,
        SchemaObjectKind::ExternalTable,
        SchemaObjectKind::ExternalSchema,
        SchemaObjectKind::Index,
        SchemaObjectKind::SearchIndex,
        SchemaObjectKind::VectorIndex,
        SchemaObjectKind::AiIndex,
        SchemaObjectKind::Constant,
        SchemaObjectKind::Database,
        SchemaObjectKind::Model,
        SchemaObjectKind::Connection,
        SchemaObjectKind::Sequence,
        SchemaObjectKind::Procedure,
        SchemaObjectKind::Function,
        SchemaObjectKind::TableFunction,
        SchemaObjectKind::AggregateFunction,
        SchemaObjectKind::ApproxView,
        SchemaObjectKind::MaterializedView,
        SchemaObjectKind::LiveTable,
        SchemaObjectKind::PropertyGraph,
        SchemaObjectKind::PropertyGraphType,
    ];

    const fn place_in_the_list(kind: SchemaObjectKind) -> usize {
        match kind {
            SchemaObjectKind::Table => 0,
            SchemaObjectKind::SnapshotTable => 1,
            SchemaObjectKind::View => 2,
            SchemaObjectKind::Schema => 3,
            SchemaObjectKind::ExternalTable => 4,
            SchemaObjectKind::ExternalSchema => 5,
            SchemaObjectKind::Index => 6,
            SchemaObjectKind::SearchIndex => 7,
            SchemaObjectKind::VectorIndex => 8,
            SchemaObjectKind::AiIndex => 9,
            SchemaObjectKind::Constant => 10,
            SchemaObjectKind::Database => 11,
            SchemaObjectKind::Model => 12,
            SchemaObjectKind::Connection => 13,
            SchemaObjectKind::Sequence => 14,
            SchemaObjectKind::Procedure => 15,
            SchemaObjectKind::Function => 16,
            SchemaObjectKind::TableFunction => 17,
            SchemaObjectKind::AggregateFunction => 18,
            SchemaObjectKind::ApproxView => 19,
            SchemaObjectKind::MaterializedView => 20,
            SchemaObjectKind::LiveTable => 21,
            SchemaObjectKind::PropertyGraph => 22,
            SchemaObjectKind::PropertyGraphType => 23,
        }
    }

    #[test]
    fn every_kind_the_enum_carries_is_listed_once_and_in_its_own_place() {
        assert_eq!(ALL_SCHEMA_OBJECT_KINDS.len(), 24);
        for (at, kind) in ALL_SCHEMA_OBJECT_KINDS.iter().enumerate() {
            assert_eq!(
                place_in_the_list(*kind),
                at,
                "{} is listed out of place",
                kind.name(),
            );
        }
    }

    #[test]
    fn a_kind_with_its_own_drop_node_is_exactly_a_kind_the_target_type_rule_never_reads() {
        for kind in ALL_SCHEMA_OBJECT_KINDS {
            assert_eq!(
                drop_target(*kind) == DropTarget::OwnStatement,
                kind.drop_object_node_name().is_some(),
                "{} disagrees about whether a DROP builds it a node of its own",
                kind.name(),
            );
        }
    }

    #[test]
    fn only_the_aggregate_function_spelling_dies_in_the_parser() {
        for kind in ALL_SCHEMA_OBJECT_KINDS {
            assert_eq!(
                drop_target(*kind) == DropTarget::RefusedByTheParser,
                *kind == SchemaObjectKind::AggregateFunction,
                "{} disagrees about reaching the analyzer at all",
                kind.name(),
            );
        }
    }

    #[test]
    fn the_sentence_names_the_kind_as_the_statement_spells_it() {
        let refused: Vec<String> = ALL_SCHEMA_OBJECT_KINDS
            .iter()
            .filter(|kind| drop_target(**kind) == DropTarget::UnsupportedTargetType)
            .map(|kind| unsupported_target_type(*kind))
            .collect();
        assert_eq!(
            refused,
            [
                "Unsupported target type INDEX in DROP statement",
                "Unsupported target type CONSTANT in DROP statement",
                "Unsupported target type DATABASE in DROP statement",
                "Unsupported target type SEQUENCE in DROP statement",
                "Unsupported target type APPROX VIEW in DROP statement",
                "Unsupported target type LIVE TABLE in DROP statement",
                "Unsupported target type PROPERTY GRAPH TYPE in DROP statement",
            ],
        );
    }
}

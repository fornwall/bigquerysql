use crate::bigquery::statement_type::StatementType;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum DclVerb {
    Grant,
    Revoke,
}

impl DclVerb {
    pub(crate) fn sql(self) -> &'static str {
        match self {
            DclVerb::Grant => "GRANT",
            DclVerb::Revoke => "REVOKE",
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum DclObjectKind {
    Table,
    Schema,
    View,
    MaterializedView,
    Project,
}

const OBJECT_KINDS: &[(&[&str], DclObjectKind)] = &[
    (&["table"], DclObjectKind::Table),
    (&["schema"], DclObjectKind::Schema),
    (&["view"], DclObjectKind::View),
    (&["materialized", "view"], DclObjectKind::MaterializedView),
    (&["project"], DclObjectKind::Project),
];

/// The object type a `GRANT` or `REVOKE` statement names, given as its words in any
/// case, or `None` for a type BigQuery does not accept there.
pub(crate) fn dcl_object_kind(object_type: &[impl AsRef<str>]) -> Option<DclObjectKind> {
    OBJECT_KINDS
        .iter()
        .find(|(words, _)| crate::ascii::same_names(*words, object_type))
        .map(|(_, kind)| *kind)
}

pub(crate) fn statement_type(
    object_type: &[impl AsRef<str>],
    verb: DclVerb,
) -> Option<StatementType> {
    let (grant, revoke) = match dcl_object_kind(object_type)? {
        DclObjectKind::Table => (StatementType::GrantOnTable, StatementType::RevokeOnTable),
        DclObjectKind::Schema => (StatementType::GrantOnSchema, StatementType::RevokeOnSchema),
        DclObjectKind::View | DclObjectKind::MaterializedView => {
            (StatementType::GrantOnView, StatementType::RevokeOnView)
        }
        DclObjectKind::Project => (
            StatementType::GrantOnProject,
            StatementType::RevokeOnProject,
        ),
    };
    Some(match verb {
        DclVerb::Grant => grant,
        DclVerb::Revoke => revoke,
    })
}

pub(crate) fn invalid_object_type(object_type: &[&str], verb: DclVerb) -> String {
    format!(
        "Invalid object type for {} statement: {}",
        verb.sql(),
        object_type.join(" ")
    )
}

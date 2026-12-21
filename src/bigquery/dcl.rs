use crate::bigquery::statement_type::StatementType;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum DclVerb {
    Grant,
    Revoke,
}

impl DclVerb {
    pub(crate) fn written(self) -> &'static str {
        match self {
            DclVerb::Grant => "GRANT",
            DclVerb::Revoke => "REVOKE",
        }
    }
}

/// An object type BigQuery accepts in `GRANT` and `REVOKE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DclObjectKind {
    /// `TABLE`.
    Table,
    /// `SCHEMA`.
    Schema,
    /// `VIEW`.
    View,
    /// `MATERIALIZED VIEW`.
    MaterializedView,
    /// `PROJECT`.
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
/// case; `None` for a type BigQuery does not accept there.
pub fn dcl_object_kind(object_type: &[impl AsRef<str>]) -> Option<DclObjectKind> {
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

pub(crate) const DCL_OBJECT_TYPE_IS_REQUIRED: &str = "object_type is required, but missing";

pub(crate) const INVALID_DCL_OBJECT_TYPE: &str = "Invalid object type for ";

pub(crate) fn invalid_object_type(object_type: &[&str], verb: DclVerb) -> String {
    format!(
        "{INVALID_DCL_OBJECT_TYPE}{} statement: {}",
        verb.written(),
        object_type.join(" ")
    )
}

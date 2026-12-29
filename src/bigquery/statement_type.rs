use crate::ast::{AlterObject, Identifier, IndexType, SchemaObjectKind, StatementKind, ViewKind};
use crate::bigquery::DdlVerb;
use crate::bigquery::entity::Entity;

macro_rules! statement_types {
    ($($variant:ident => $label:literal, $category:ident;)+) => {
        /// A statement's type as BigQuery reports it in a job's `statementType`.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum StatementType {
            $(
                #[doc = concat!("`", $label, "`.")]
                $variant,
            )+
        }

        impl StatementType {
            /// The broad class the statement type belongs to.
            pub fn category(self) -> StatementCategory {
                match self {
                    $(Self::$variant => StatementCategory::$category,)+
                }
            }

            /// The name BigQuery reports, such as `CREATE_TABLE_AS_SELECT`.
            pub fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $label,)+
                }
            }
        }
    };
}

statement_types! {
    Select => "SELECT", Query;
    Insert => "INSERT", Dml;
    Update => "UPDATE", Dml;
    Delete => "DELETE", Dml;
    Merge => "MERGE", Dml;
    TruncateTable => "TRUNCATE_TABLE", Dml;
    CreateTable => "CREATE_TABLE", Ddl;
    CreateTableAsSelect => "CREATE_TABLE_AS_SELECT", Ddl;
    CreateExternalTable => "CREATE_EXTERNAL_TABLE", Ddl;
    CreateSnapshotTable => "CREATE_SNAPSHOT_TABLE", Ddl;
    CreateSchema => "CREATE_SCHEMA", Ddl;
    CreateView => "CREATE_VIEW", Ddl;
    CreateMaterializedView => "CREATE_MATERIALIZED_VIEW", Ddl;
    CreateModel => "CREATE_MODEL", Ddl;
    CreateFunction => "CREATE_FUNCTION", Ddl;
    CreateProcedure => "CREATE_PROCEDURE", Ddl;
    CreateTableFunction => "CREATE_TABLE_FUNCTION", Ddl;
    CreatePropertyGraph => "CREATE_PROPERTY_GRAPH", Ddl;
    CreateRowAccessPolicy => "CREATE_ROW_ACCESS_POLICY", Ddl;
    CreateSearchIndex => "CREATE_SEARCH_INDEX", Ddl;
    CreateVectorIndex => "CREATE_VECTOR_INDEX", Ddl;
    CreateAiIndex => "CREATE_AI_INDEX", Ddl;
    DropTable => "DROP_TABLE", Ddl;
    DropExternalTable => "DROP_EXTERNAL_TABLE", Ddl;
    DropSnapshotTable => "DROP_SNAPSHOT_TABLE", Ddl;
    DropSchema => "DROP_SCHEMA", Ddl;
    DropView => "DROP_VIEW", Ddl;
    DropMaterializedView => "DROP_MATERIALIZED_VIEW", Ddl;
    DropModel => "DROP_MODEL", Ddl;
    DropFunction => "DROP_FUNCTION", Ddl;
    DropProcedure => "DROP_PROCEDURE", Ddl;
    DropTableFunction => "DROP_TABLE_FUNCTION", Ddl;
    DropPropertyGraph => "DROP_PROPERTY_GRAPH", Ddl;
    DropRowAccessPolicy => "DROP_ROW_ACCESS_POLICY", Ddl;
    DropSearchIndex => "DROP_SEARCH_INDEX", Ddl;
    DropVectorIndex => "DROP_VECTOR_INDEX", Ddl;
    DropAiIndex => "DROP_AI_INDEX", Ddl;
    UndropSchema => "UNDROP_SCHEMA", Ddl;
    AlterTable => "ALTER_TABLE", Ddl;
    AlterView => "ALTER_VIEW", Ddl;
    AlterMaterializedView => "ALTER_MATERIALIZED_VIEW", Ddl;
    AlterSchema => "ALTER_SCHEMA", Ddl;
    AlterModel => "ALTER_MODEL", Ddl;
    GrantOnTable => "GRANT_ON_TABLE", Dcl;
    GrantOnSchema => "GRANT_ON_SCHEMA", Dcl;
    GrantOnView => "GRANT_ON_VIEW", Dcl;
    GrantOnProject => "GRANT_ON_PROJECT", Dcl;
    RevokeOnTable => "REVOKE_ON_TABLE", Dcl;
    RevokeOnSchema => "REVOKE_ON_SCHEMA", Dcl;
    RevokeOnView => "REVOKE_ON_VIEW", Dcl;
    RevokeOnProject => "REVOKE_ON_PROJECT", Dcl;
    CreateConnection => "CREATE_CONNECTION", Ddl;
    AlterConnection => "ALTER_CONNECTION", Ddl;
    DropConnection => "DROP_CONNECTION", Ddl;
    CreateExternalSchema => "CREATE_EXTERNAL_SCHEMA", Ddl;
    AlterExternalSchema => "ALTER_EXTERNAL_SCHEMA", Ddl;
    DropExternalSchema => "DROP_EXTERNAL_SCHEMA", Ddl;
    AlterOrganization => "ALTER_ORGANIZATION", Ddl;
    AlterProject => "ALTER_PROJECT", Ddl;
    AlterBiCapacity => "ALTER_BI_CAPACITY", Ddl;
    CreateReservation => "CREATE_RESERVATION", Ddl;
    AlterReservation => "ALTER_RESERVATION", Ddl;
    DropReservation => "DROP_RESERVATION", Ddl;
    CreateCapacity => "CREATE_CAPACITY", Ddl;
    AlterCapacity => "ALTER_CAPACITY", Ddl;
    DropCapacity => "DROP_CAPACITY", Ddl;
    CreateAssignment => "CREATE_ASSIGNMENT", Ddl;
    AlterAssignment => "ALTER_ASSIGNMENT", Ddl;
    DropAssignment => "DROP_ASSIGNMENT", Ddl;
    CreateReservationGroup => "CREATE_RESERVATION_GROUP", Ddl;
    AlterReservationGroup => "ALTER_RESERVATION_GROUP", Ddl;
    DropReservationGroup => "DROP_RESERVATION_GROUP", Ddl;
    CreateDataPolicy => "CREATE_DATA_POLICY", Ddl;
    AlterDataPolicy => "ALTER_DATA_POLICY", Ddl;
    DropDataPolicy => "DROP_DATA_POLICY", Ddl;
    ExportData => "EXPORT_DATA", Export;
    ExportModel => "EXPORT_MODEL", Export;
    LoadData => "LOAD_DATA", LoadData;
    Call => "CALL", Call;
    Assert => "ASSERT", Assert;
    Script => "SCRIPT", Script;
    BeginTransaction => "BEGIN_TRANSACTION", Transaction;
    CommitTransaction => "COMMIT_TRANSACTION", Transaction;
    RollbackTransaction => "ROLLBACK_TRANSACTION", Transaction;
}

/// The broad class of a [`StatementType`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatementCategory {
    /// A query.
    Query,
    /// Data manipulation: `INSERT`, `UPDATE`, `DELETE`, `MERGE` and `TRUNCATE TABLE`.
    Dml,
    /// Data definition: `CREATE`, `ALTER`, `DROP` and `UNDROP`.
    Ddl,
    /// Access control: `GRANT` and `REVOKE`.
    Dcl,
    /// `EXPORT DATA` and `EXPORT MODEL`.
    Export,
    /// `LOAD DATA`.
    LoadData,
    /// `CALL`.
    Call,
    /// `ASSERT`.
    Assert,
    /// `BEGIN`, `COMMIT` and `ROLLBACK`.
    Transaction,
    /// A multi-statement script.
    Script,
}

impl StatementKind {
    /// The type BigQuery reports for a statement of this kind; `None` for script control
    /// statements such as `IF` or `DECLARE`, and for statements BigQuery does not support.
    pub fn statement_type(&self) -> Option<StatementType> {
        Some(match self {
            StatementKind::Hinted(s) => return s.statement.kind.statement_type(),
            StatementKind::Query(_) => StatementType::Select,
            StatementKind::CreateTable(s) if s.query.is_some() => {
                StatementType::CreateTableAsSelect
            }
            StatementKind::CreateTable(_) => StatementType::CreateTable,
            StatementKind::CreateExternalTable(_) => StatementType::CreateExternalTable,
            StatementKind::CreateSnapshotTable(_) => StatementType::CreateSnapshotTable,
            StatementKind::CreateFunction(_) => StatementType::CreateFunction,
            StatementKind::CreateTableFunction(_) => StatementType::CreateTableFunction,
            StatementKind::CreateProcedure(_) => StatementType::CreateProcedure,
            StatementKind::CreateView(s) => match s.kind {
                ViewKind::View => StatementType::CreateView,
                ViewKind::Materialized => StatementType::CreateMaterializedView,
                ViewKind::Approx => return None,
            },
            StatementKind::CreateIndex(s) => match s.index_type {
                IndexType::Search => StatementType::CreateSearchIndex,
                IndexType::Vector => StatementType::CreateVectorIndex,
                IndexType::Ai => StatementType::CreateAiIndex,
                IndexType::Default => return None,
            },
            StatementKind::CreateModel(_) => StatementType::CreateModel,
            StatementKind::CreateSchema(_) => StatementType::CreateSchema,
            StatementKind::CreatePropertyGraph(_) => StatementType::CreatePropertyGraph,
            StatementKind::CreateRowAccessPolicy(_) => StatementType::CreateRowAccessPolicy,
            StatementKind::Drop(s) => drop_statement_type(s.object_kind)?,
            StatementKind::DropObject(s) => drop_statement_type(s.kind)?,
            StatementKind::DropRowAccessPolicy(_) => StatementType::DropRowAccessPolicy,
            StatementKind::Alter(s) => match s.object {
                AlterObject::Table => StatementType::AlterTable,
                AlterObject::View => StatementType::AlterView,
                AlterObject::MaterializedView => StatementType::AlterMaterializedView,
                AlterObject::Schema => StatementType::AlterSchema,
                AlterObject::Model => StatementType::AlterModel,
                AlterObject::ExternalSchema => StatementType::AlterExternalSchema,
                AlterObject::Connection => StatementType::AlterConnection,
            },
            StatementKind::Insert(_) => StatementType::Insert,
            StatementKind::Delete(_) => StatementType::Delete,
            StatementKind::Update(_) => StatementType::Update,
            StatementKind::Truncate(_) => StatementType::TruncateTable,
            StatementKind::Merge(_) => StatementType::Merge,
            StatementKind::Begin(_) => StatementType::BeginTransaction,
            StatementKind::Commit(_) => StatementType::CommitTransaction,
            StatementKind::Rollback(_) => StatementType::RollbackTransaction,
            StatementKind::Assert(_) => StatementType::Assert,
            StatementKind::Call(_) => StatementType::Call,
            StatementKind::ExportData(_) => StatementType::ExportData,
            StatementKind::ExportModel(_) => StatementType::ExportModel,
            StatementKind::LoadData(_) => StatementType::LoadData,
            StatementKind::Undrop(_) => StatementType::UndropSchema,
            StatementKind::DropAllRowAccessPolicies(_) => StatementType::DropRowAccessPolicy,
            StatementKind::Grant(s) => grant_and_revoke_types(&s.object_type)?.0,
            StatementKind::Revoke(s) => grant_and_revoke_types(&s.object_type)?.1,
            StatementKind::CreateEntity(s) => {
                entity_statement_type(&s.entity_type, DdlVerb::Create)?
            }
            StatementKind::AlterEntity(s) => entity_statement_type(&s.entity_type, DdlVerb::Alter)?,
            StatementKind::DropEntity(s) => entity_statement_type(&s.entity_type, DdlVerb::Drop)?,
            StatementKind::CreateConnection(_) => StatementType::CreateConnection,
            StatementKind::CreateExternalSchema(_) => StatementType::CreateExternalSchema,
            _ => return None,
        })
    }
}

/// The type of a `DROP` statement; `None` for an object kind BigQuery does not drop.
pub(crate) fn drop_statement_type(kind: SchemaObjectKind) -> Option<StatementType> {
    Some(match kind {
        SchemaObjectKind::Table => StatementType::DropTable,
        SchemaObjectKind::SnapshotTable => StatementType::DropSnapshotTable,
        SchemaObjectKind::ExternalTable => StatementType::DropExternalTable,
        SchemaObjectKind::View => StatementType::DropView,
        SchemaObjectKind::MaterializedView => StatementType::DropMaterializedView,
        SchemaObjectKind::Schema => StatementType::DropSchema,
        SchemaObjectKind::ExternalSchema => StatementType::DropExternalSchema,
        SchemaObjectKind::Model => StatementType::DropModel,
        SchemaObjectKind::Connection => StatementType::DropConnection,
        SchemaObjectKind::Procedure => StatementType::DropProcedure,
        SchemaObjectKind::Function => StatementType::DropFunction,
        SchemaObjectKind::TableFunction => StatementType::DropTableFunction,
        SchemaObjectKind::SearchIndex => StatementType::DropSearchIndex,
        SchemaObjectKind::VectorIndex => StatementType::DropVectorIndex,
        SchemaObjectKind::AiIndex => StatementType::DropAiIndex,
        SchemaObjectKind::PropertyGraph => StatementType::DropPropertyGraph,
        _ => return None,
    })
}

/// The types of the `GRANT` and of the `REVOKE` statement on an object whose type has these words;
/// `None` for a type BigQuery does not accept there.
pub(crate) fn grant_and_revoke_types(
    object_type: &[Identifier],
) -> Option<(StatementType, StatementType)> {
    use StatementType as S;
    const TYPES: [(&[&str], (StatementType, StatementType)); 5] = [
        (&["TABLE"], (S::GrantOnTable, S::RevokeOnTable)),
        (&["SCHEMA"], (S::GrantOnSchema, S::RevokeOnSchema)),
        (&["VIEW"], (S::GrantOnView, S::RevokeOnView)),
        (&["MATERIALIZED", "VIEW"], (S::GrantOnView, S::RevokeOnView)),
        (&["PROJECT"], (S::GrantOnProject, S::RevokeOnProject)),
    ];
    let mut types = TYPES.into_iter();
    let (_, types) = types.find(|(words, _)| crate::ascii::same_names(*words, object_type))?;
    Some(types)
}

fn entity_statement_type(entity_type: &Identifier, verb: DdlVerb) -> Option<StatementType> {
    Entity::of(entity_type.as_str())?.statement_type(verb)
}

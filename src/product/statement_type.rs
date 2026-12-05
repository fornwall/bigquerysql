use crate::ast::{AlterKind, Identifier, IndexType, SchemaObjectKind, StatementKind, ViewKind};
use crate::product::DdlVerb;
use crate::product::dcl::{self, DclVerb};
use crate::product::entity::Entity;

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

/// The kind of a data manipulation statement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DmlKind {
    /// `INSERT`.
    Insert,
    /// `UPDATE`.
    Update,
    /// `DELETE`.
    Delete,
    /// `MERGE`.
    Merge,
    /// `TRUNCATE TABLE`.
    Truncate,
}

impl StatementKind {
    /// The type BigQuery reports for a statement of this kind; `None` for script control
    /// statements such as `IF` or `DECLARE`, and for statements BigQuery does not support.
    pub fn statement_type(&self) -> Option<StatementType> {
        match self {
            StatementKind::Hinted(s) => s.statement.kind.statement_type(),
            StatementKind::Query(_) => Some(StatementType::Select),
            StatementKind::CreateTable(s) => Some(if s.query.is_some() {
                StatementType::CreateTableAsSelect
            } else {
                StatementType::CreateTable
            }),
            StatementKind::CreateExternalTable(_) => Some(StatementType::CreateExternalTable),
            StatementKind::CreateSnapshotTable(_) => Some(StatementType::CreateSnapshotTable),
            StatementKind::CreateFunction(_) => Some(StatementType::CreateFunction),
            StatementKind::CreateTableFunction(_) => Some(StatementType::CreateTableFunction),
            StatementKind::CreateProcedure(_) => Some(StatementType::CreateProcedure),
            StatementKind::CreateView(s) => match s.kind {
                ViewKind::View => Some(StatementType::CreateView),
                ViewKind::Materialized => Some(StatementType::CreateMaterializedView),
                ViewKind::Approx => None,
            },
            StatementKind::CreateIndex(s) => match s.index_type {
                IndexType::Search => Some(StatementType::CreateSearchIndex),
                IndexType::Vector => Some(StatementType::CreateVectorIndex),
                IndexType::Default | IndexType::Ai => None,
            },
            StatementKind::CreateModel(_) => Some(StatementType::CreateModel),
            StatementKind::CreateSchema(_) => Some(StatementType::CreateSchema),
            StatementKind::CreatePropertyGraph(_) => Some(StatementType::CreatePropertyGraph),
            StatementKind::CreateRowAccessPolicy(_) => Some(StatementType::CreateRowAccessPolicy),
            StatementKind::Drop(s) => drop_statement_type(s.object_kind),
            StatementKind::DropObject(s) => drop_statement_type(s.kind),
            StatementKind::DropRowAccessPolicy(_) => Some(StatementType::DropRowAccessPolicy),
            StatementKind::Alter(s) => match s.kind {
                AlterKind::Table => Some(StatementType::AlterTable),
                AlterKind::View => Some(StatementType::AlterView),
                AlterKind::MaterializedView => Some(StatementType::AlterMaterializedView),
                AlterKind::Schema => Some(StatementType::AlterSchema),
                AlterKind::Model => Some(StatementType::AlterModel),
                AlterKind::ExternalSchema => Some(StatementType::AlterExternalSchema),
                AlterKind::Connection => Some(StatementType::AlterConnection),
                AlterKind::ApproxView | AlterKind::Database | AlterKind::Sequence => None,
            },
            StatementKind::Insert(_) => Some(StatementType::Insert),
            StatementKind::Delete(_) => Some(StatementType::Delete),
            StatementKind::Update(_) => Some(StatementType::Update),
            StatementKind::Truncate(_) => Some(StatementType::TruncateTable),
            StatementKind::Merge(_) => Some(StatementType::Merge),
            StatementKind::Begin(_) => Some(StatementType::BeginTransaction),
            StatementKind::Commit(_) => Some(StatementType::CommitTransaction),
            StatementKind::Rollback(_) => Some(StatementType::RollbackTransaction),
            StatementKind::Assert(_) => Some(StatementType::Assert),
            StatementKind::Call(_) => Some(StatementType::Call),
            StatementKind::ExportData(_) => Some(StatementType::ExportData),
            StatementKind::ExportModel(_) => Some(StatementType::ExportModel),
            StatementKind::LoadData(_) => Some(StatementType::LoadData),
            StatementKind::Undrop(_) => Some(StatementType::UndropSchema),
            StatementKind::DropAllRowAccessPolicies(_) => Some(StatementType::DropRowAccessPolicy),
            StatementKind::Grant(s) => dcl::statement_type(&s.object_type, DclVerb::Grant),
            StatementKind::Revoke(s) => dcl::statement_type(&s.object_type, DclVerb::Revoke),
            StatementKind::CreateEntity(s) => {
                entity_statement_type(&s.entity_type, DdlVerb::Create)
            }
            StatementKind::AlterEntity(s) => entity_statement_type(&s.entity_type, DdlVerb::Alter),
            StatementKind::DropEntity(s) => entity_statement_type(&s.entity_type, DdlVerb::Drop),
            StatementKind::CreateConnection(_) => Some(StatementType::CreateConnection),
            StatementKind::CreateExternalSchema(_) => Some(StatementType::CreateExternalSchema),
            StatementKind::Subpipeline(_)
            | StatementKind::CreateLiveTable(_)
            | StatementKind::CreatePropertyGraphType(_)
            | StatementKind::CreateSnapshot(_)
            | StatementKind::CreateDatabase(_)
            | StatementKind::CreateSequence(_)
            | StatementKind::CreateConstant(_)
            | StatementKind::CreatePrivilegeRestriction(_)
            | StatementKind::DropPrivilegeRestriction(_)
            | StatementKind::AlterIndex(_)
            | StatementKind::AlterRowAccessPolicy(_)
            | StatementKind::AlterPrivilegeRestriction(_)
            | StatementKind::AlterAllRowAccessPolicies(_)
            | StatementKind::StartBatch(_)
            | StatementKind::RunBatch(_)
            | StatementKind::AbortBatch(_)
            | StatementKind::SetTransaction(_)
            | StatementKind::SingleAssignment(_)
            | StatementKind::ParameterAssignment(_)
            | StatementKind::SystemVariableAssignment(_)
            | StatementKind::AssignmentFromStruct(_)
            | StatementKind::ExecuteImmediate(_)
            | StatementKind::Import(_)
            | StatementKind::Module(_)
            | StatementKind::ExportMetadata(_)
            | StatementKind::Describe(_)
            | StatementKind::Show(_)
            | StatementKind::Rename(_)
            | StatementKind::DefineTable(_)
            | StatementKind::Analyze(_)
            | StatementKind::Explain(_)
            | StatementKind::CloneData(_)
            | StatementKind::BeginEndBlock(_)
            | StatementKind::If(_)
            | StatementKind::Case(_)
            | StatementKind::While(_)
            | StatementKind::Repeat(_)
            | StatementKind::ForIn(_)
            | StatementKind::VariableDeclaration(_)
            | StatementKind::Break(_)
            | StatementKind::Continue(_)
            | StatementKind::Return(_)
            | StatementKind::Raise(_) => None,
        }
    }
}

fn drop_statement_type(kind: SchemaObjectKind) -> Option<StatementType> {
    match kind {
        SchemaObjectKind::Table => Some(StatementType::DropTable),
        SchemaObjectKind::SnapshotTable => Some(StatementType::DropSnapshotTable),
        SchemaObjectKind::ExternalTable => Some(StatementType::DropExternalTable),
        SchemaObjectKind::View => Some(StatementType::DropView),
        SchemaObjectKind::MaterializedView => Some(StatementType::DropMaterializedView),
        SchemaObjectKind::Schema => Some(StatementType::DropSchema),
        SchemaObjectKind::ExternalSchema => Some(StatementType::DropExternalSchema),
        SchemaObjectKind::Model => Some(StatementType::DropModel),
        SchemaObjectKind::Connection => Some(StatementType::DropConnection),
        SchemaObjectKind::Procedure => Some(StatementType::DropProcedure),
        SchemaObjectKind::Function => Some(StatementType::DropFunction),
        SchemaObjectKind::TableFunction => Some(StatementType::DropTableFunction),
        SchemaObjectKind::SearchIndex => Some(StatementType::DropSearchIndex),
        SchemaObjectKind::VectorIndex => Some(StatementType::DropVectorIndex),
        SchemaObjectKind::PropertyGraph => Some(StatementType::DropPropertyGraph),
        SchemaObjectKind::Index
        | SchemaObjectKind::AiIndex
        | SchemaObjectKind::Constant
        | SchemaObjectKind::Database
        | SchemaObjectKind::Sequence
        | SchemaObjectKind::AggregateFunction
        | SchemaObjectKind::ApproxView
        | SchemaObjectKind::LiveTable
        | SchemaObjectKind::PropertyGraphType => None,
    }
}

fn entity_statement_type(entity_type: &Identifier, verb: DdlVerb) -> Option<StatementType> {
    Entity::of(entity_type.as_str())?.statement_type(verb)
}

use crate::ast::{Identifier, IndexType, StatementKind, ViewKind};

macro_rules! statement_types {
    ($($category:ident: $($variant:ident)+;)+) => {
        /// A statement's type, which BigQuery reports in a job's `statementType`.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum StatementType {
            $($(
                #[doc = concat!("`", stringify!($variant), "` in upper case, with underscores.")]
                $variant,
            )+)+
        }

        impl StatementType {
            const ALL: &[(&str, Self)] = &[$($((stringify!($variant), Self::$variant),)+)+];

            /// The broad class the statement type belongs to.
            pub fn category(self) -> StatementCategory {
                match self {
                    $($(Self::$variant)|+ => StatementCategory::$category,)+
                }
            }
        }
    };
}

statement_types! {
    Query: Select;
    Dml: Insert Update Delete Merge TruncateTable;
    Ddl:
        CreateTable CreateTableAsSelect CreateExternalTable CreateSnapshotTable CreateSchema
        CreateView CreateMaterializedView CreateModel CreateFunction CreateProcedure
        CreateTableFunction CreatePropertyGraph CreateRowAccessPolicy CreateSearchIndex
        CreateVectorIndex CreateAiIndex DropTable DropExternalTable DropSnapshotTable DropSchema
        DropView DropMaterializedView DropModel DropFunction DropProcedure DropTableFunction
        DropPropertyGraph DropRowAccessPolicy DropSearchIndex DropVectorIndex DropAiIndex
        UndropSchema AlterTable AlterView AlterMaterializedView AlterSchema AlterModel
        CreateConnection AlterConnection DropConnection CreateExternalSchema AlterExternalSchema
        DropExternalSchema AlterOrganization AlterProject AlterBiCapacity CreateReservation
        AlterReservation DropReservation CreateCapacity AlterCapacity DropCapacity
        CreateAssignment AlterAssignment DropAssignment CreateReservationGroup
        AlterReservationGroup DropReservationGroup CreateDataPolicy AlterDataPolicy
        DropDataPolicy;
    Dcl:
        GrantOnTable GrantOnSchema GrantOnView GrantOnProject GrantOnDataPolicy RevokeOnTable
        RevokeOnSchema RevokeOnView RevokeOnProject RevokeOnDataPolicy;
    Export: ExportData ExportModel;
    LoadData: LoadData;
    Call: Call;
    Assert: Assert;
    Script: Script;
    Transaction: BeginTransaction CommitTransaction RollbackTransaction;
}

impl StatementType {
    /// The name BigQuery reports, such as `CREATE_TABLE_AS_SELECT`.
    pub fn name(self) -> String {
        let mut name = String::new();
        for letter in format!("{self:?}").chars() {
            if letter.is_ascii_uppercase() && !name.is_empty() {
                name.push('_');
            }
            name.push(letter.to_ascii_uppercase());
        }
        name
    }

    /// The type of the statement that does what `verb` says to an `object` such as a `MATERIALIZED
    /// VIEW`; `None` if BigQuery has no such statement.
    pub(crate) fn of(verb: &str, object: &str) -> Option<Self> {
        let letters = verb.bytes().chain(object.bytes());
        let letters = letters.filter(|byte| !matches!(byte, b' ' | b'_'));
        let length = letters.clone().count();
        let mut all = Self::ALL.iter();
        let (_, ty) = all.find(|(name, _)| {
            name.len() == length
                && (name.bytes().zip(letters.clone())).all(|(a, b)| a.eq_ignore_ascii_case(&b))
        })?;
        Some(*ty)
    }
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
            StatementKind::Drop(s) => StatementType::of("DROP", s.object_kind.name())?,
            StatementKind::DropRowAccessPolicy(_) => StatementType::DropRowAccessPolicy,
            StatementKind::Alter(s) => StatementType::of("ALTER", s.object.sql())?,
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
            StatementKind::GrantOrRevoke(s) => {
                let verb = if s.is_revoke { "REVOKE ON" } else { "GRANT ON" };
                StatementType::of(verb, granted_object(&s.object_type)?)?
            }
            StatementKind::CreateEntity(s) => StatementType::of("CREATE", s.entity_type.as_str())?,
            StatementKind::AlterEntity(s) => StatementType::of("ALTER", s.entity_type.as_str())?,
            StatementKind::DropEntity(s) => StatementType::of("DROP", s.entity_type.as_str())?,
            StatementKind::CreateConnection(_) => StatementType::CreateConnection,
            StatementKind::CreateExternalSchema(_) => StatementType::CreateExternalSchema,
            _ => return None,
        })
    }
}

/// The kind of object that these words of a `GRANT` or `REVOKE` statement name; `None` for one that
/// BigQuery does not accept there.
pub(crate) fn granted_object(words: &[Identifier]) -> Option<&'static str> {
    const OBJECTS: [(&[&str], &str); 6] = [
        (&["TABLE"], "TABLE"),
        (&["SCHEMA"], "SCHEMA"),
        (&["VIEW"], "VIEW"),
        (&["MATERIALIZED", "VIEW"], "VIEW"),
        (&["PROJECT"], "PROJECT"),
        (&["DATA_POLICY"], "DATA_POLICY"),
    ];
    let mut objects = OBJECTS.into_iter();
    let (_, object) = objects.find(|(known, _)| crate::ascii::same_names(*known, words))?;
    Some(object)
}

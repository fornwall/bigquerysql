use crate::Type;
use crate::ast::ProcedureParameterMode::{self, In, Out};
use crate::resolved::{ProcedureSignature, ProcedureSignatureArgument};

/// A BigQuery system procedure a `CALL` statement can name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemProcedure {
    /// `BQ.ABORT_SESSION`, which ends the current or the given session.
    AbortSession,
    /// `BQ.CANCEL_INDEX_ALTERATION`, which cancels the alteration of a table's index.
    CancelIndexAlteration,
    /// `BQ.JOBS.CANCEL`, which cancels a running job.
    CancelJob,
    /// `BQ.REFRESH_EXTERNAL_METADATA_CACHE`, which refreshes the metadata cache of an external
    /// table, or of the given directories in it.
    RefreshExternalMetadataCache,
    /// `BQ.REFRESH_MATERIALIZED_VIEW`, which refreshes the named materialized view.
    RefreshMaterializedView,
    /// `BQ.SHOW_GRAPH_EXPAND_SCHEMA`, which assigns a variable the schema of what
    /// `GRAPH_EXPAND` returns for a graph.
    ShowGraphExpandSchema,
}

/// An argument's name, which is empty if a call cannot use one, with its mode and type.
type Argument = (&'static str, ProcedureParameterMode, Type);

impl SystemProcedure {
    const ALL: [Self; 6] = [
        Self::AbortSession,
        Self::CancelIndexAlteration,
        Self::CancelJob,
        Self::RefreshExternalMetadataCache,
        Self::RefreshMaterializedView,
        Self::ShowGraphExpandSchema,
    ];

    /// Matches a name such as `BQ.JOBS.CANCEL`, however its parts are divided into identifiers,
    /// ignoring case.
    pub(crate) fn from_path(path: &[&str]) -> Option<Self> {
        let written = || path.iter().flat_map(|part| part.split('.'));
        Self::ALL
            .into_iter()
            .find(|procedure| crate::ascii::same_names(procedure.name_path(), written()))
    }

    /// The procedure's name, such as `["BQ", "ABORT_SESSION"]`.
    pub fn name_path(self) -> &'static [&'static str] {
        match self {
            Self::AbortSession => &["BQ", "ABORT_SESSION"],
            Self::CancelIndexAlteration => &["BQ", "CANCEL_INDEX_ALTERATION"],
            Self::CancelJob => &["BQ", "JOBS", "CANCEL"],
            Self::RefreshExternalMetadataCache => &["BQ", "REFRESH_EXTERNAL_METADATA_CACHE"],
            Self::RefreshMaterializedView => &["BQ", "REFRESH_MATERIALIZED_VIEW"],
            Self::ShowGraphExpandSchema => &["BQ", "SHOW_GRAPH_EXPAND_SCHEMA"],
        }
    }

    /// The argument counts the procedure accepts, as its error message words them.
    pub(crate) fn expected_arity(self) -> &'static str {
        match self {
            Self::AbortSession => "0 or 1",
            Self::CancelJob | Self::RefreshMaterializedView => "1",
            Self::RefreshExternalMetadataCache => "1 or 2",
            Self::CancelIndexAlteration => "2",
            Self::ShowGraphExpandSchema => "2, 3, or 4",
        }
    }

    /// The signature a call with `count` arguments resolves to, or `None` if the procedure does
    /// not accept that many.
    pub fn signature(self, count: usize) -> Option<ProcedureSignature> {
        let arguments: Vec<Argument> = match (self, count) {
            (Self::AbortSession, 0) => Vec::new(),
            (Self::AbortSession, 1) => vec![("session_id", In, Type::String)],
            (Self::CancelJob, 1) => vec![("job_id", In, Type::String)],
            (Self::RefreshMaterializedView | Self::RefreshExternalMetadataCache, 1) => {
                vec![("", In, Type::String)]
            }
            (Self::RefreshExternalMetadataCache, 2) => {
                vec![
                    ("", In, Type::String),
                    ("", In, Type::Array(std::sync::Arc::new(Type::String))),
                ]
            }
            (Self::CancelIndexAlteration, 2) => {
                vec![
                    ("base_table_name", In, Type::String),
                    ("index_name", In, Type::String),
                ]
            }
            (Self::ShowGraphExpandSchema, 2..=4) => {
                let mut arguments = vec![
                    ("graph_reference", In, Type::String),
                    ("start_node", In, Type::String),
                    ("flatten_results", In, Type::Bool),
                ];
                arguments.truncate(count - 1);
                arguments.push(("schema", Out, Type::String));
                arguments
            }
            _ => return None,
        };
        Some(ProcedureSignature {
            arguments: arguments
                .into_iter()
                .map(|(name, mode, ty)| ProcedureSignatureArgument {
                    name: name.to_owned(),
                    mode,
                    ty: Some(ty),
                })
                .collect(),
        })
    }
}

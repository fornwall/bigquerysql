use crate::Type;
use crate::ast::ProcedureParameterMode;
use crate::resolved::{ProcedureArgumentKind, ProcedureSignature, ProcedureSignatureArgument};

/// A BigQuery system procedure a `CALL` statement can name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemProcedure {
    /// `BQ.ABORT_SESSION`, which ends the current or the given session.
    AbortSession,
    /// `BQ.REFRESH_MATERIALIZED_VIEW`, which refreshes the named materialized view.
    RefreshMaterializedView,
}

impl SystemProcedure {
    /// Matches `BQ.NAME` written as one identifier or as two, ignoring case.
    pub(crate) fn from_path(path: &[&str]) -> Option<Self> {
        let written = || path.iter().flat_map(|part| part.split('.'));
        [Self::AbortSession, Self::RefreshMaterializedView]
            .into_iter()
            .find(|procedure| crate::ascii::same_names(procedure.name_path(), written()))
    }

    /// The procedure's name, such as `["BQ", "ABORT_SESSION"]`.
    pub fn name_path(self) -> &'static [&'static str] {
        match self {
            Self::AbortSession => &["BQ", "ABORT_SESSION"],
            Self::RefreshMaterializedView => &["BQ", "REFRESH_MATERIALIZED_VIEW"],
        }
    }

    /// Whether a call may pass `count` arguments.
    pub(crate) fn accepts_arity(self, count: usize) -> bool {
        match self {
            Self::AbortSession => count <= 1,
            Self::RefreshMaterializedView => count == 1,
        }
    }

    /// The argument counts the procedure accepts, as its error message words them.
    pub(crate) fn expected_arity(self) -> &'static str {
        match self {
            Self::AbortSession => "0 or 1",
            Self::RefreshMaterializedView => "1",
        }
    }

    /// The signature a call with `count` arguments resolves to; the caller checks
    /// first that the procedure accepts that many.
    pub fn signature(self, count: usize) -> ProcedureSignature {
        match self {
            Self::RefreshMaterializedView => ProcedureSignature {
                arguments: vec![ProcedureSignatureArgument {
                    name: String::new(),
                    mode: ProcedureParameterMode::In,
                    kind: ProcedureArgumentKind::Scalar(Type::String),
                }],
            },
            Self::AbortSession => ProcedureSignature {
                arguments: if count == 0 {
                    Vec::new()
                } else {
                    vec![ProcedureSignatureArgument {
                        name: "session_id".to_owned(),
                        mode: ProcedureParameterMode::In,
                        kind: ProcedureArgumentKind::Scalar(Type::String),
                    }]
                },
            },
        }
    }
}

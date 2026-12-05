use crate::Type;
use crate::resolved::{
    ProcedureArgumentKind, ProcedureArgumentMode, ProcedureSignature, ProcedureSignatureArgument,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemProcedure {
    AbortSession,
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

    pub fn name_path(self) -> &'static [&'static str] {
        match self {
            Self::AbortSession => &["BQ", "ABORT_SESSION"],
            Self::RefreshMaterializedView => &["BQ", "REFRESH_MATERIALIZED_VIEW"],
        }
    }

    pub(crate) fn accepts_arity(self, count: usize) -> bool {
        match self {
            Self::AbortSession => count <= 1,
            Self::RefreshMaterializedView => count == 1,
        }
    }

    pub(crate) fn expected_arity(self) -> &'static str {
        match self {
            Self::AbortSession => "0 or 1",
            Self::RefreshMaterializedView => "1",
        }
    }

    pub fn signature(self, count: usize) -> ProcedureSignature {
        match self {
            Self::RefreshMaterializedView => ProcedureSignature {
                arguments: vec![ProcedureSignatureArgument {
                    name: String::new(),
                    mode: ProcedureArgumentMode::In,
                    kind: ProcedureArgumentKind::Scalar(Type::String),
                }],
            },
            Self::AbortSession => ProcedureSignature {
                arguments: if count == 0 {
                    Vec::new()
                } else {
                    vec![ProcedureSignatureArgument {
                        name: "session_id".to_owned(),
                        mode: ProcedureArgumentMode::In,
                        kind: ProcedureArgumentKind::Scalar(Type::String),
                    }]
                },
            },
        }
    }
}

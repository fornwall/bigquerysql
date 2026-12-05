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
    pub fn from_path(path: &[&str]) -> Option<Self> {
        match path {
            [name] if name.eq_ignore_ascii_case("BQ.REFRESH_MATERIALIZED_VIEW") => {
                Some(Self::RefreshMaterializedView)
            }
            [namespace, name]
                if namespace.eq_ignore_ascii_case("BQ")
                    && name.eq_ignore_ascii_case("REFRESH_MATERIALIZED_VIEW") =>
            {
                Some(Self::RefreshMaterializedView)
            }
            [name] if name.eq_ignore_ascii_case("BQ.ABORT_SESSION") => Some(Self::AbortSession),
            [namespace, name]
                if namespace.eq_ignore_ascii_case("BQ")
                    && name.eq_ignore_ascii_case("ABORT_SESSION") =>
            {
                Some(Self::AbortSession)
            }
            _ => None,
        }
    }

    pub fn name_path(self) -> &'static [&'static str] {
        match self {
            Self::AbortSession => &["BQ", "ABORT_SESSION"],
            Self::RefreshMaterializedView => &["BQ", "REFRESH_MATERIALIZED_VIEW"],
        }
    }

    pub fn accepts_arity(self, count: usize) -> bool {
        match self {
            Self::AbortSession => count <= 1,
            Self::RefreshMaterializedView => count == 1,
        }
    }

    pub fn expected_arity(self) -> &'static str {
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

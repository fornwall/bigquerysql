#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuiltinTableValuedFunction {
    RangeSessionize,
    GapFill,
    VectorSearch,
    Appends,
    Changes,
    ExternalQuery,
    ExternalObjectTransform,
}

impl BuiltinTableValuedFunction {
    const ALL: &[Self] = &[
        Self::RangeSessionize,
        Self::GapFill,
        Self::VectorSearch,
        Self::Appends,
        Self::Changes,
        Self::ExternalQuery,
        Self::ExternalObjectTransform,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::RangeSessionize => "RANGE_SESSIONIZE",
            Self::GapFill => "GAP_FILL",
            Self::VectorSearch => "VECTOR_SEARCH",
            Self::Appends => "APPENDS",
            Self::Changes => "CHANGES",
            Self::ExternalQuery => "EXTERNAL_QUERY",
            Self::ExternalObjectTransform => "EXTERNAL_OBJECT_TRANSFORM",
        }
    }

    pub fn lookup(name: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|function| name.eq_ignore_ascii_case(function.name()))
    }
}

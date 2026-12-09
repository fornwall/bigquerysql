use crate::ascii::EqIgnoreCase as _;
/// A table-valued function BigQuery provides, such as `VECTOR_SEARCH`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuiltinTableValuedFunction {
    /// `RANGE_SESSIONIZE`.
    RangeSessionize,
    /// `GAP_FILL`.
    GapFill,
    /// `VECTOR_SEARCH`.
    VectorSearch,
    /// `APPENDS`.
    Appends,
    /// `CHANGES`.
    Changes,
    /// `EXTERNAL_QUERY`.
    ExternalQuery,
    /// `EXTERNAL_OBJECT_TRANSFORM`.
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

    /// The function's SQL name, in upper case.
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

    /// The function with this name, ignoring ASCII case.
    pub fn lookup(name: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|function| name.eq_ignore_case(function.name()))
    }
}

//! The fields several kinds of scan have in common.

use super::{AggregateBase, NodeSource, ResolvedColumn, ResolvedOption, Scan};

/// Generates the accessors of the fields each scan names; `_` stands for one it lacks.
macro_rules! common_fields {
    ($($variant:ident: $columns:tt, $hints:tt, $source:tt;)*) => {
        impl Scan {
            #[cfg(test)]
            pub(crate) const VARIANT_COUNT: usize = [$(stringify!($variant)),*].len();

            /// The columns the scan produces; empty for a single-row scan.
            pub fn column_list(&self) -> &[ResolvedColumn] {
                match self {$(
                    common_fields!(@pattern scan $variant $columns)
                        => common_fields!(@columns scan $columns),
                )*}
            }

            pub(crate) fn column_list_mut(&mut self) -> Option<&mut Vec<ResolvedColumn>> {
                match self {$(
                    common_fields!(@pattern scan $variant $columns)
                        => common_fields!(@columns_mut scan $columns),
                )*}
            }

            /// The scan's hints; empty for kinds that take none.
            pub fn hint_list(&self) -> &[ResolvedOption] {
                common_fields!(@field &self $($variant $hints)*).map_or(&[], |hints| hints)
            }

            pub(crate) fn hint_list_mut(&mut self) -> Option<&mut Vec<ResolvedOption>> {
                common_fields!(@field &mut self $($variant $hints)*)
            }

            /// The construct the analyzer synthesized this scan for, if any.
            pub fn node_source(&self) -> Option<NodeSource> {
                *common_fields!(@field &self $($variant $source)*)?
            }

            pub(crate) fn node_source_mut(&mut self) -> Option<&mut Option<NodeSource>> {
                common_fields!(@field &mut self $($variant $source)*)
            }
        }
    };

    (@field & $self:ident $($variant:ident $field:tt)*) => {
        match $self {$(
            common_fields!(@pattern scan $variant $field) => common_fields!(@some [&] scan $field),
        )*}
    };
    (@field &mut $self:ident $($variant:ident $field:tt)*) => {
        match $self {$(
            common_fields!(@pattern scan $variant $field) => common_fields!(@some [&mut] scan $field),
        )*}
    };
    (@pattern $scan:ident $variant:ident _) => { Scan::$variant { .. } };
    (@pattern $scan:ident $variant:ident $field:ident) => { Scan::$variant($scan) };
    (@some [$($borrow:tt)*] $scan:ident _) => { None };
    (@some [$($borrow:tt)*] $scan:ident $field:ident) => { Some($($borrow)* $scan.$field) };

    (@columns $scan:ident _) => { &[] };
    (@columns $scan:ident base) => { &$scan.base.column_list };
    (@columns $scan:ident $columns:ident) => { &$scan.column_list };
    (@columns_mut $scan:ident _) => { None };
    (@columns_mut $scan:ident base) => { Some(&mut $scan.base.column_list) };
    (@columns_mut $scan:ident $columns:ident) => { Some(&mut $scan.$columns) };
}

common_fields! {
    SingleRow: _, _, _;
    Table: column_list, hint_list, node_source;
    RelationArgument: column_list, _, node_source;
    Tvf: column_list, hint_list, node_source;
    Array: column_list, hint_list, _;
    Sample: column_list, _, _;
    Filter: column_list, _, _;
    Project: column_list, hint_list, node_source;
    Aggregate: base, hint_list, _;
    DifferentialPrivacyAggregate: base, hint_list, _;
    AggregationThresholdAggregate: base, hint_list, _;
    Pivot: column_list, _, _;
    Unpivot: column_list, _, _;
    Analytic: column_list, _, _;
    MatchRecognize: column_list, _, _;
    OrderBy: column_list, hint_list, _;
    LimitOffset: column_list, _, _;
    Join: column_list, hint_list, _;
    SetOperation: column_list, hint_list, _;
    Recursive: column_list, hint_list, _;
    RecursiveRef: column_list, hint_list, node_source;
    With: column_list, _, _;
    WithRef: column_list, hint_list, node_source;
    GraphRef: column_list, _, _;
    GraphPattern: column_list, hint_list, _;
    GraphNode: column_list, hint_list, _;
    GraphEdge: column_list, hint_list, _;
    GraphPath: column_list, _, _;
    GraphLinear: column_list, _, _;
    GraphTable: column_list, _, _;
    GraphCall: column_list, _, _;
}

impl Scan {
    pub(crate) fn set_hint_list(&mut self, hints: Vec<ResolvedOption>) {
        if !hints.is_empty() {
            *self.hint_list_mut().expect("a hinted scan has a hint_list") = hints;
        }
    }

    pub(crate) fn set_node_source(&mut self, source: NodeSource) {
        let slot = self.node_source_mut();
        *slot.expect("a scan of a table has a node_source") = Some(source);
    }

    /// What the three kinds of aggregate scan have in common.
    pub(crate) fn aggregate_base(&self) -> Option<&AggregateBase> {
        match self {
            Scan::Aggregate(scan) => Some(&scan.base),
            Scan::DifferentialPrivacyAggregate(scan) => Some(&scan.base),
            Scan::AggregationThresholdAggregate(scan) => Some(&scan.base),
            _ => None,
        }
    }
}

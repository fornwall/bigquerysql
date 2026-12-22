//! The fields several kinds of scan have in common.

use super::tree_types::{Fields as _, VisitorMut};
use super::visit::NodeMut;
use super::{AggregateBase, NodeSource, ResolvedColumn, ResolvedOption, Scan};

/// Generates the accessors of the fields each scan names; `_` stands for one it lacks.
macro_rules! common_fields {
    ($($variant:ident: $columns:tt, $hints:tt, $is_ordered:tt, $source:tt;)*) => {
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

            /// Whether the scan's rows are in a defined order, as after `ORDER BY`.
            pub fn is_ordered(&self) -> bool {
                common_fields!(@field &self $($variant $is_ordered)*).is_some_and(|ordered| *ordered)
            }

            pub(crate) fn clear_is_ordered(&mut self) {
                if let Some(is_ordered) = common_fields!(@field &mut self $($variant $is_ordered)*) {
                    *is_ordered = false;
                }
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
    (@columns_mut $scan:ident shared) => { Some($scan.column_list.make_mut()) };
    (@columns_mut $scan:ident $columns:ident) => { Some(&mut $scan.$columns) };
}

common_fields! {
    SingleRow: _, _, _, _;
    Table: column_list, hint_list, _, node_source;
    RelationArgument: column_list, _, _, node_source;
    Tvf: column_list, hint_list, _, node_source;
    Array: column_list, hint_list, _, _;
    Sample: column_list, _, _, _;
    Filter: column_list, _, _, _;
    Project: column_list, hint_list, is_ordered, node_source;
    Aggregate: base, hint_list, _, _;
    DifferentialPrivacyAggregate: base, hint_list, _, _;
    AggregationThresholdAggregate: base, hint_list, _, _;
    Pivot: column_list, _, _, _;
    Unpivot: column_list, _, _, _;
    Analytic: column_list, _, _, _;
    MatchRecognize: column_list, _, _, _;
    OrderBy: column_list, hint_list, is_ordered, _;
    LimitOffset: column_list, _, is_ordered, _;
    Join: shared, hint_list, _, _;
    SetOperation: column_list, hint_list, _, _;
    Recursive: column_list, hint_list, _, _;
    RecursiveRef: column_list, hint_list, _, node_source;
    With: column_list, _, is_ordered, _;
    WithRef: column_list, hint_list, _, node_source;
    GraphRef: column_list, _, _, _;
    GraphPattern: column_list, hint_list, _, _;
    GraphNode: column_list, hint_list, _, _;
    GraphEdge: column_list, hint_list, _, _;
    GraphPath: column_list, _, _, _;
    GraphLinear: column_list, _, _, _;
    GraphTable: column_list, _, _, _;
    GraphCall: column_list, _, _, _;
}

struct ClearIsOrdered;

impl<'a> VisitorMut<'a> for ClearIsOrdered {
    fn node(&mut self, node: NodeMut<'a>) {
        if let NodeMut::Scan(scan) = node {
            scan.clear_is_ordered();
        }
    }
}

impl Scan {
    /// Marks this scan's input scans unordered unless their order shows in its own output or,
    /// under `LIMIT`, decides which rows it keeps.
    pub(crate) fn clear_unused_input_order(&mut self) {
        let uses_input_order = match self {
            Scan::LimitOffset(_) | Scan::GraphLinear(_) => true,
            Scan::OrderBy(_) => false,
            _ => self.is_ordered(),
        };
        if !uses_input_order {
            self.visit_fields_mut(&mut ClearIsOrdered);
        }
    }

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

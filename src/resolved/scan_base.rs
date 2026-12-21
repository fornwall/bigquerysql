use super::tree_types::{Fields as _, VisitorMut};
use super::visit::NodeMut;
use super::{AggregateBase, ColumnLists, NodeSource, ResolvedColumn, ResolvedOption, Scan};

impl Scan {
    /// Marks this scan's input scans unordered unless their order shows in its own output or,
    /// under `LIMIT`, decides which rows it keeps.
    pub(crate) fn clear_unused_input_order(&mut self) {
        struct ClearIsOrdered;

        impl<'a> VisitorMut<'a> for ClearIsOrdered {
            fn node(&mut self, node: NodeMut<'a>) {
                if let NodeMut::Scan(scan) = node {
                    scan.clear_is_ordered();
                }
            }
        }

        let uses_input_order = match self {
            Scan::LimitOffset(_) | Scan::GraphLinear(_) => true,
            Scan::OrderBy(_) => false,
            _ => self.is_ordered(),
        };
        if !uses_input_order {
            self.visit_fields_mut(&mut ClearIsOrdered);
        }
    }
}

macro_rules! scan_base_fields {
    ( $( $variant:ident {
            column_list: $column_list:ident,
            hint_list: $hint_list:ident,
            is_ordered: $is_ordered:ident,
            node_source: $node_source:ident $(,)?
        } ),* $(,)? ) => {
        impl Scan {
            #[cfg(test)]
            pub(crate) const VARIANT_COUNT: usize = [$(stringify!($variant)),*].len();

            /// The columns the scan produces; empty for a single-row scan.
            pub fn column_list(&self) -> &[ResolvedColumn] {
                match self {
                    $( scan_base_fields!(@pattern held, $variant, $column_list)
                        => scan_base_fields!(@columns held, $column_list), )*
                }
            }

            pub(crate) fn column_lists_mut(&mut self) -> ColumnLists<'_> {
                match self {
                    $( scan_base_fields!(@pattern held, $variant, $column_list)
                        => scan_base_fields!(@columns_mut held, $column_list), )*
                }
            }

            /// The scan's hints; empty for kinds that take none.
            pub fn hint_list(&self) -> &[ResolvedOption] {
                match self {
                    $( scan_base_fields!(@pattern held, $variant, $hint_list)
                        => scan_base_fields!(@hints held, $hint_list), )*
                }
            }

            pub(crate) fn set_hint_list(&mut self, hints: Vec<ResolvedOption>) {
                if hints.is_empty() {
                    return;
                }
                match self {
                    $( scan_base_fields!(@pattern held, $variant, $hint_list)
                        => scan_base_fields!(@set_hints held, hints, $hint_list), )*
                }
            }

            /// Whether the scan's rows are in a defined order, as after `ORDER BY`.
            pub fn is_ordered(&self) -> bool {
                match self {
                    $( scan_base_fields!(@pattern held, $variant, $is_ordered)
                        => scan_base_fields!(@ordered held, $is_ordered), )*
                }
            }

            pub(crate) fn clear_is_ordered(&mut self) {
                match self {
                    $( scan_base_fields!(@pattern held, $variant, $is_ordered)
                        => scan_base_fields!(@clear_ordered held, $is_ordered), )*
                }
            }

            /// The construct the analyzer synthesized this scan for, if any.
            pub fn node_source(&self) -> Option<NodeSource> {
                match self {
                    $( scan_base_fields!(@pattern held, $variant, $node_source)
                        => scan_base_fields!(@source held, $node_source), )*
                }
            }

            pub(crate) fn set_node_source(&mut self, source: NodeSource) {
                match self {
                    $( scan_base_fields!(@pattern held, $variant, $node_source)
                        => scan_base_fields!(@set_source held, source, $node_source), )*
                }
            }
        }
    };

    (@pattern $held:ident, $variant:ident, absent) => { Scan::$variant { .. } };
    (@pattern $held:ident, $variant:ident, $marker:ident) => { Scan::$variant($held) };

    (@columns $held:ident, absent) => { &[] };
    (@columns $held:ident, in_base) => { &$held.base.column_list };
    (@columns $held:ident, $marker:ident) => { &$held.column_list };

    (@columns_mut $held:ident, absent) => { ColumnLists::Absent };
    (@columns_mut $held:ident, shared) => { ColumnLists::Shared(&mut $held.column_list) };
    (@columns_mut $held:ident, plain) => { ColumnLists::Plain(&mut $held.column_list) };
    (@columns_mut $held:ident, in_base) => { ColumnLists::Plain(&mut $held.base.column_list) };
    (@columns_mut $held:ident, indexed) => {
        ColumnLists::Indexed(&mut $held.column_list, &mut $held.column_index_list)
    };

    (@hints $held:ident, absent) => { &[] };
    (@hints $held:ident, present) => { &$held.hint_list };

    (@set_hints $held:ident, $hints:ident, absent) => {
        unreachable!("scan kind has no hint_list")
    };
    (@set_hints $held:ident, $hints:ident, present) => { $held.hint_list = $hints };

    (@ordered $held:ident, absent) => { false };
    (@ordered $held:ident, present) => { $held.is_ordered };

    (@clear_ordered $held:ident, absent) => { () };
    (@clear_ordered $held:ident, present) => { $held.is_ordered = false };

    (@source $held:ident, absent) => { None };
    (@source $held:ident, present) => { $held.node_source };

    (@set_source $held:ident, $source:ident, absent) => {
        unreachable!("scan kind has no node_source")
    };
    (@set_source $held:ident, $source:ident, present) => {
        $held.node_source = Some($source)
    };
}

scan_base_fields! {
    SingleRow {
        column_list: absent, hint_list: absent, is_ordered: absent, node_source: absent,
    },
    Table {
        column_list: indexed, hint_list: present, is_ordered: absent, node_source: present,
    },
    RelationArgument {
        column_list: plain, hint_list: present, is_ordered: absent, node_source: absent,
    },
    Tvf {
        column_list: indexed, hint_list: present, is_ordered: absent, node_source: present,
    },
    Array {
        column_list: plain, hint_list: present, is_ordered: absent, node_source: absent,
    },
    Sample {
        column_list: plain, hint_list: absent, is_ordered: absent, node_source: absent,
    },
    Filter {
        column_list: plain, hint_list: absent, is_ordered: absent, node_source: absent,
    },
    Project {
        column_list: plain, hint_list: present, is_ordered: present, node_source: present,
    },
    Aggregate {
        column_list: in_base, hint_list: present, is_ordered: absent, node_source: absent,
    },
    DifferentialPrivacyAggregate {
        column_list: in_base, hint_list: present, is_ordered: absent, node_source: absent,
    },
    AggregationThresholdAggregate {
        column_list: in_base, hint_list: present, is_ordered: absent, node_source: absent,
    },
    Pivot {
        column_list: plain, hint_list: absent, is_ordered: absent, node_source: absent,
    },
    Unpivot {
        column_list: plain, hint_list: absent, is_ordered: absent, node_source: absent,
    },
    Analytic {
        column_list: plain, hint_list: absent, is_ordered: absent, node_source: absent,
    },
    MatchRecognize {
        column_list: plain, hint_list: absent, is_ordered: absent, node_source: absent,
    },
    OrderBy {
        column_list: plain, hint_list: present, is_ordered: present, node_source: absent,
    },
    LimitOffset {
        column_list: plain, hint_list: absent, is_ordered: present, node_source: absent,
    },
    Join {
        column_list: shared, hint_list: present, is_ordered: absent, node_source: absent,
    },
    SetOperation {
        column_list: plain, hint_list: present, is_ordered: absent, node_source: absent,
    },
    Recursive {
        column_list: plain, hint_list: present, is_ordered: absent, node_source: absent,
    },
    RecursiveRef {
        column_list: plain, hint_list: present, is_ordered: absent, node_source: present,
    },
    With {
        column_list: plain, hint_list: absent, is_ordered: present, node_source: absent,
    },
    WithRef {
        column_list: plain, hint_list: present, is_ordered: absent, node_source: present,
    },
    GraphRef {
        column_list: plain, hint_list: absent, is_ordered: absent, node_source: absent,
    },
    GraphPattern {
        column_list: plain, hint_list: present, is_ordered: absent, node_source: absent,
    },
    GraphNode {
        column_list: plain, hint_list: present, is_ordered: absent, node_source: absent,
    },
    GraphEdge {
        column_list: plain, hint_list: present, is_ordered: absent, node_source: absent,
    },
    GraphPath {
        column_list: plain, hint_list: absent, is_ordered: absent, node_source: absent,
    },
    GraphLinear {
        column_list: plain, hint_list: absent, is_ordered: absent, node_source: absent,
    },
    GraphTable {
        column_list: plain, hint_list: absent, is_ordered: absent, node_source: absent,
    },
    GraphCall {
        column_list: plain, hint_list: absent, is_ordered: absent, node_source: absent,
    },
}

impl Scan {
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

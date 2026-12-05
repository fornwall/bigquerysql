use super::{
    AggregateScan, AggregationThresholdAggregateScan, AnalyticScan, ArrayScan,
    DifferentialPrivacyAggregateScan, FilterScan, GraphCallScan, GraphEdgeScan, GraphLinearScan,
    GraphNodeScan, GraphPathScan, GraphPatternScan, GraphRefScan, GraphTableScan, JoinScan,
    LimitOffsetScan, MatchRecognizeScan, OrderByScan, PivotScan, ProjectScan, RecursiveRefScan,
    RecursiveScan, RelationArgument, RelationArgumentScan, SampleScan, Scan, SetOperationItem,
    SetOperationScan, TableScan, TvfArgument, TvfScan, UnpivotScan, WithRefScan, WithScan,
};
use crate::spine::{Holes, IndirectSpineField, Spine, SpineNode, spine_variants};
use std::fmt;
use std::ops::{Deref, DerefMut};

/// A boxed input scan that derefs to [`Scan`].
///
/// Dropping, cloning and comparing walk long input chains iteratively, so
/// deeply nested queries do not overflow the stack.
#[derive(Clone, PartialEq)]
pub struct ScanSpine(Spine<Scan>);

impl ScanSpine {
    /// Boxes `scan`.
    pub fn new(scan: Scan) -> Self {
        ScanSpine(Spine::new(scan))
    }

    pub(crate) fn into_scan(mut self) -> Scan {
        std::mem::replace(&mut *self.0, Scan::SingleRow)
    }
}

impl Scan {
    /// The input that continues this scan's chain, such as a filter's input or
    /// a join's left input; `None` for a scan that ends one.
    pub fn spine_child(&self) -> Option<&Scan> {
        SpineNode::spine_child(self)
    }
}

impl Deref for ScanSpine {
    type Target = Scan;

    fn deref(&self) -> &Scan {
        &self.0
    }
}

impl DerefMut for ScanSpine {
    fn deref_mut(&mut self) -> &mut Scan {
        &mut self.0
    }
}

impl Drop for ScanSpine {
    fn drop(&mut self) {
        super::drop_scans(&mut self.0);
    }
}

impl fmt::Debug for ScanSpine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

spine_variants! {
    enum Scan, wrapper ScanSpine,
    chaining {
        Array: boxed ArrayScan {
            hint_list: clone,
            input: spine_opt,
            array_expr_list: clone,
            element_column_list: clone,
            array_offset_column: clone,
            join_expr: clone,
            is_outer: copy,
            column_list: clone,
        },
        Sample: boxed SampleScan {
            input_scan: spine,
            method: clone,
            size: clone,
            unit: copy,
            repeatable_argument: clone,
            weight_column: clone,
            partition_by_list: clone,
            column_list: clone,
        },
        Filter: boxed FilterScan {
            input: spine,
            predicate: clone,
            column_list: clone,
        },
        Project: inline ProjectScan {
            hint_list: clone,
            input: spine,
            exprs: clone,
            column_list: clone,
            is_ordered: copy,
            node_source: copy,
        },
        Aggregate: boxed AggregateScan {
            hint_list: clone,
            input: spine,
            base: clone,
        },
        Pivot: boxed PivotScan {
            input: spine,
            group_by_list: clone,
            pivot_expr_list: clone,
            for_expr: clone,
            pivot_value_list: clone,
            pivot_column_list: clone,
            column_list: clone,
        },
        Unpivot: boxed UnpivotScan {
            input: spine,
            value_column_list: clone,
            label_column: clone,
            label_list: clone,
            unpivot_arg_list: clone,
            projected_input_column_list: clone,
            include_nulls: copy,
            column_list: clone,
        },
        Analytic: inline AnalyticScan {
            input: spine,
            function_group_list: clone,
            column_list: clone,
        },
        MatchRecognize: boxed MatchRecognizeScan {
            input: spine,
            option_list: clone,
            analytic_function_group_list: clone,
            pattern_variable_definition_list: clone,
            pattern: clone,
            after_match_skip_mode: copy,
            measure_group_list: clone,
            match_number_column: clone,
            match_row_number_column: clone,
            classifier_column: clone,
            column_list: clone,
        },
        OrderBy: inline OrderByScan {
            hint_list: clone,
            input: spine,
            items: clone,
            column_list: clone,
            is_ordered: copy,
        },
        LimitOffset: boxed LimitOffsetScan {
            input: spine,
            limit: clone,
            offset: clone,
            column_list: clone,
            is_ordered: copy,
        },
        Join: boxed JoinScan {
            hint_list: clone,
            left: spine,
            right: clone,
            join_type: copy,
            join_expr: clone,
            has_using: copy,
            column_list: clone,
        },
        Tvf: boxed TvfScan {
            hint_list: clone,
            tvf: clone,
            signature: clone,
            function_call_signature: clone,
            argument_list: indirect,
            column_index_list: clone,
            alias: clone,
            node_source: copy,
            history_bounds: copy,
            column_list: clone,
        },
        SetOperation: inline SetOperationScan {
            hint_list: clone,
            op_type: copy,
            column_match_mode: copy,
            column_propagation_mode: copy,
            input_item_list: indirect,
            column_list: clone,
        },
    }
    terminal {
        SingleRow: unit,
        Table: boxed(value) TableScan {
            hint_list,
            table,
            written_path,
            for_system_time_expr,
            alias,
            column_list,
            column_index_list,
            node_source,
        },
        RelationArgument: inline RelationArgumentScan {
            hint_list,
            name,
            is_value_table,
            column_list,
        },
        DifferentialPrivacyAggregate: boxed(value) DifferentialPrivacyAggregateScan {
            hint_list,
            input,
            base,
            option_list,
        },
        AggregationThresholdAggregate: boxed(value) AggregationThresholdAggregateScan {
            hint_list,
            input,
            base,
            option_list,
        },
        Recursive: boxed(value) RecursiveScan {
            hint_list,
            op_type,
            non_recursive_term,
            recursive_term,
            column_list,
        },
        RecursiveRef: inline RecursiveRefScan {
            hint_list,
            column_list,
            node_source,
        },
        With: inline WithScan {
            entries,
            query,
            column_list,
            is_ordered,
            recursive,
        },
        WithRef: inline WithRefScan {
            hint_list,
            with_query_name,
            column_list,
            node_source,
        },
        GraphRef: inline GraphRefScan { column_list },
        GraphPattern: boxed(value) GraphPatternScan {
            hint_list,
            input_scan_list,
            filter_expr,
            input_scan,
            optional,
            column_list,
        },
        GraphNode: boxed(value) GraphNodeScan {
            filter_expr,
            hint_list,
            label_expr,
            target_element_table_list,
            column_list,
        },
        GraphEdge: boxed(value) GraphEdgeScan {
            filter_expr,
            hint_list,
            label_expr,
            target_element_table_list,
            orientation,
            lhs_hint_list,
            rhs_hint_list,
            cost_expr,
            column_list,
        },
        GraphPath: boxed(value) GraphPathScan {
            input_scan_list,
            filter_expr,
            path,
            head,
            tail,
            path_hint_list,
            quantifier,
            group_variable_list,
            path_mode,
            search_prefix,
            path_cost,
            column_list,
        },
        GraphLinear: inline GraphLinearScan {
            scan_list,
            column_list,
        },
        GraphTable: inline GraphTableScan {
            property_graph,
            input_scan,
            shape_expr_list,
            column_list,
        },
        GraphCall: inline GraphCallScan {
            optional,
            subquery,
            input_scan,
            parameter_list,
            column_list,
        },
    }
}

impl IndirectSpineField for Vec<SetOperationItem> {
    type Node = Scan;

    fn spine_child(&self) -> Option<&Scan> {
        self.first().map(|item| &*item.scan)
    }

    fn clone_with_spine_child(&self, child: Scan) -> Self {
        let mut child = Some(child);
        self.iter()
            .enumerate()
            .map(|(index, item)| SetOperationItem {
                scan: if index == 0 {
                    ScanSpine::new(child.take().expect("one child fills one spine slot"))
                } else {
                    item.scan.clone()
                },
                output_column_list: item.output_column_list.clone(),
            })
            .collect()
    }

    fn eq_without_spine_child(&self, other: &Self) -> bool {
        self.len() == other.len()
            && self
                .iter()
                .zip(other)
                .enumerate()
                .all(|(index, (left_item, right_item))| {
                    left_item.output_column_list == right_item.output_column_list
                        && (index == 0 || left_item.scan == right_item.scan)
                })
    }

    fn fmt_spine_shell<'a>(&'a self, f: &mut fmt::Formatter<'_>, holes: &Holes<'a>) -> fmt::Result {
        let mut list = f.debug_list();
        for (index, item) in self.iter().enumerate() {
            if index != 0 {
                list.entry(holes.at(item));
                continue;
            }
            list.entry(&crate::spine::HeldShell(|f: &mut fmt::Formatter<'_>| {
                f.debug_struct("SetOperationItem")
                    .field("scan", holes.spine())
                    .field("output_column_list", holes.at(&item.output_column_list))
                    .finish()
            }));
        }
        list.finish()
    }
}

impl IndirectSpineField for Vec<TvfArgument> {
    type Node = Scan;

    fn spine_child(&self) -> Option<&Scan> {
        self.iter().find_map(|argument| match argument {
            TvfArgument::Relation(relation) => Some(&*relation.scan),
            _ => None,
        })
    }

    fn clone_with_spine_child(&self, child: Scan) -> Self {
        let first_relation = first_relation_index(self)
            .expect("a TVF without a relation argument never heads a scan spine");
        let mut child = Some(child);
        self.iter()
            .enumerate()
            .map(|(index, argument)| {
                if index != first_relation {
                    return argument.clone();
                }
                let TvfArgument::Relation(relation) = argument else {
                    unreachable!("the first relation argument has relation shape")
                };
                TvfArgument::Relation(Box::new(RelationArgument {
                    scan: ScanSpine::new(child.take().expect("one child fills one spine slot")),
                    argument_column_list: relation.argument_column_list.clone(),
                }))
            })
            .collect()
    }

    fn eq_without_spine_child(&self, other: &Self) -> bool {
        let left = first_relation_index(self);
        let right = first_relation_index(other);
        left == right
            && self.len() == other.len()
            && self
                .iter()
                .zip(other)
                .enumerate()
                .all(|(index, (left_argument, right_argument))| {
                    if Some(index) != left {
                        return left_argument == right_argument;
                    }
                    match (left_argument, right_argument) {
                        (TvfArgument::Relation(left), TvfArgument::Relation(right)) => {
                            left.argument_column_list == right.argument_column_list
                        }
                        _ => false,
                    }
                })
    }

    fn fmt_spine_shell<'a>(&'a self, f: &mut fmt::Formatter<'_>, holes: &Holes<'a>) -> fmt::Result {
        let first_relation = first_relation_index(self);
        let mut list = f.debug_list();
        for (index, argument) in self.iter().enumerate() {
            if Some(index) != first_relation {
                list.entry(holes.at(argument));
                continue;
            }
            let TvfArgument::Relation(relation) = argument else {
                unreachable!("the first relation argument has relation shape")
            };
            list.entry(&crate::spine::HeldShell(|f: &mut fmt::Formatter<'_>| {
                f.debug_tuple("Relation")
                    .field(&crate::spine::HeldShell(|f: &mut fmt::Formatter<'_>| {
                        f.debug_struct("RelationArgument")
                            .field("scan", holes.spine())
                            .field(
                                "argument_column_list",
                                holes.at(&relation.argument_column_list),
                            )
                            .finish()
                    }))
                    .finish()
            }));
        }
        list.finish()
    }
}

fn first_relation_index(arguments: &[TvfArgument]) -> Option<usize> {
    arguments
        .iter()
        .position(|argument| matches!(argument, TvfArgument::Relation(_)))
}

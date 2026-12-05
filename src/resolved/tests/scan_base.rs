use super::*;

fn graph_expand_tvf_scan() -> TvfScan {
    TvfScan {
        hint_list: Vec::new(),
        tvf: TableValuedFunctionIdentity::GraphExpand(graph_expand_call_over_no_property()),
        signature: ConcreteTvfSignature {
            arguments: Vec::new(),
            result_schema: Vec::new(),
        },
        function_call_signature: TableValuedFunctionSignature {
            arguments: Vec::new(),
            result: TableValuedFunctionResult::RelationWithSchema(Vec::new()),
        },
        argument_list: Vec::new(),
        column_index_list: Vec::new(),
        alias: None,
        node_source: None,
        history_bounds: None,
        column_list: Vec::new(),
    }
}

fn empty_aggregate_base() -> AggregateBase {
    AggregateBase {
        group_by_list: Vec::new(),
        aggregate_list: Vec::new(),
        grouping_set_list: Vec::new(),
        grouping_call_list: Vec::new(),
        column_list: Vec::new(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum ColumnLayout {
    NoColumnList,
    Plain,
    Indexed,
}

#[derive(Clone, Copy)]
pub(super) struct BaseFields {
    columns: ColumnLayout,
    hints: bool,
    ordering: bool,
    node_source: Option<NodeSource>,
}

const NO_BASE_FIELDS: BaseFields = BaseFields {
    columns: ColumnLayout::NoColumnList,
    hints: false,
    ordering: false,
    node_source: None,
};
const NOTHING_BUT_A_COLUMN_LIST: BaseFields = BaseFields {
    columns: ColumnLayout::Plain,
    ..NO_BASE_FIELDS
};
const HINTS: BaseFields = BaseFields {
    hints: true,
    ..NOTHING_BUT_A_COLUMN_LIST
};
const ORDERING: BaseFields = BaseFields {
    ordering: true,
    ..NOTHING_BUT_A_COLUMN_LIST
};
const HINTS_AND_ORDERING: BaseFields = BaseFields {
    ordering: true,
    ..HINTS
};
const HINTS_AND_A_TABLE_CLAUSE_STAMP: BaseFields = BaseFields {
    node_source: Some(NodeSource::TableClause),
    ..HINTS
};
const AN_INDEXED_LIST_HINTS_AND_A_TABLE_CLAUSE_STAMP: BaseFields = BaseFields {
    columns: ColumnLayout::Indexed,
    ..HINTS_AND_A_TABLE_CLAUSE_STAMP
};
const HINTS_ORDERING_AND_A_CORRESPONDING_STAMP: BaseFields = BaseFields {
    node_source: Some(NodeSource::SetOperationCorresponding),
    ..HINTS_AND_ORDERING
};

macro_rules! scan_variants {
    ($($name:literal($fields:ident) => $scan:expr),+ $(,)?) => {
        vec![$(($name, $scan, $fields)),+]
    };
}

pub(super) fn one_of_each_scan_variant() -> Vec<(&'static str, Scan, BaseFields)> {
    let property_graph: Arc<dyn PropertyGraph> =
        Arc::new(SimplePropertyGraph::new(["catalog", "graph"]));
    scan_variants![
        "SingleRowScan"(NO_BASE_FIELDS) => Scan::SingleRow,
        "TableScan"(AN_INDEXED_LIST_HINTS_AND_A_TABLE_CLAUSE_STAMP) => Scan::Table(Box::new(TableScan {
            hint_list: hint_named("carried"),
            node_source: Some(NodeSource::TableClause),
            ..table_scan_over(Vec::new())
        })),
        "RelationArgumentScan"(HINTS) => Scan::RelationArgument(RelationArgumentScan {
            hint_list: hint_named("carried"),
            name: "t".to_string(),
            is_value_table: false,
            column_list: Vec::new(),
        }),
        "TvfScan"(AN_INDEXED_LIST_HINTS_AND_A_TABLE_CLAUSE_STAMP) => Scan::Tvf(Box::new(TvfScan {
            hint_list: hint_named("carried"),
            node_source: Some(NodeSource::TableClause),
            ..graph_expand_tvf_scan()
        })),
        "ArrayScan"(HINTS) => Scan::Array(Box::new(ArrayScan {
            hint_list: hint_named("carried"),
            input: Some(ScanSpine::new(Scan::SingleRow)),
            array_expr_list: Vec::new(),
            element_column_list: Vec::new(),
            array_offset_column: None,
            join_expr: None,
            is_outer: false,
            column_list: Vec::new(),
        })),
        "SampleScan"(NOTHING_BUT_A_COLUMN_LIST) => Scan::Sample(Box::new(SampleScan {
            input_scan: ScanSpine::new(Scan::SingleRow),
            method: "reservoir".to_string(),
            size: int64(1),
            unit: SampleUnit::Rows,
            repeatable_argument: None,
            weight_column: None,
            partition_by_list: Vec::new(),
            column_list: Vec::new(),
        })),
        "FilterScan"(NOTHING_BUT_A_COLUMN_LIST) => Scan::Filter(Box::new(FilterScan {
            input: ScanSpine::new(Scan::SingleRow),
            predicate: boolean(true),
            column_list: Vec::new(),
        })),
        "ProjectScan"(HINTS_ORDERING_AND_A_CORRESPONDING_STAMP) => Scan::Project(ProjectScan {
            hint_list: hint_named("carried"),
            is_ordered: true,
            input: ScanSpine::new(Scan::SingleRow),
            exprs: Vec::new(),
            column_list: Vec::new(),
            node_source: Some(NodeSource::SetOperationCorresponding),
        }),
        "AggregateScan"(HINTS) => Scan::Aggregate(Box::new(AggregateScan {
            hint_list: hint_named("carried"),
            input: ScanSpine::new(Scan::SingleRow),
            base: empty_aggregate_base(),
        })),
        "DifferentialPrivacyAggregateScan"(HINTS) => Scan::DifferentialPrivacyAggregate(Box::new(DifferentialPrivacyAggregateScan {
            hint_list: hint_named("carried"),
            input: Box::new(Scan::SingleRow),
            base: empty_aggregate_base(),
            option_list: Vec::new(),
        })),
        "AggregationThresholdAggregateScan"(HINTS) => Scan::AggregationThresholdAggregate(Box::new(AggregationThresholdAggregateScan {
            hint_list: hint_named("carried"),
            input: Box::new(Scan::SingleRow),
            base: empty_aggregate_base(),
            option_list: Vec::new(),
        })),
        "PivotScan"(NOTHING_BUT_A_COLUMN_LIST) => Scan::Pivot(Box::new(PivotScan {
            input: ScanSpine::new(Scan::SingleRow),
            group_by_list: Vec::new(),
            pivot_expr_list: Vec::new(),
            for_expr: PivotForExpr {
                expr: int64(0),
                parse_location: crate::Span::new(0, 0),
            },
            pivot_value_list: Vec::new(),
            pivot_column_list: Vec::new(),
            column_list: Vec::new(),
        })),
        "UnpivotScan"(NOTHING_BUT_A_COLUMN_LIST) => Scan::Unpivot(Box::new(UnpivotScan {
            input: ScanSpine::new(Scan::SingleRow),
            value_column_list: Vec::new(),
            label_column: ResolvedColumn::new(1, "$unpivot", "label", Type::String),
            label_list: Vec::new(),
            unpivot_arg_list: Vec::new(),
            projected_input_column_list: Vec::new(),
            include_nulls: false,
            column_list: Vec::new(),
        })),
        "AnalyticScan"(NOTHING_BUT_A_COLUMN_LIST) => Scan::Analytic(AnalyticScan {
            input: ScanSpine::new(Scan::SingleRow),
            function_group_list: Vec::new(),
            column_list: Vec::new(),
        }),
        "OrderByScan"(HINTS_AND_ORDERING) => Scan::OrderBy(OrderByScan {
            hint_list: hint_named("carried"),
            input: ScanSpine::new(Scan::SingleRow),
            items: Vec::new(),
            column_list: Vec::new(),
            is_ordered: true,
        }),
        "LimitOffsetScan"(ORDERING) => Scan::LimitOffset(Box::new(LimitOffsetScan {
            input: ScanSpine::new(Scan::SingleRow),
            limit: int64(1),
            offset: None,
            column_list: Vec::new(),
            is_ordered: true,
        })),
        "JoinScan"(HINTS) => Scan::Join(Box::new(JoinScan {
            hint_list: hint_named("carried"),
            left: ScanSpine::new(Scan::SingleRow),
            right: Box::new(Scan::SingleRow),
            join_type: JoinType::Left,
            join_expr: None,
            has_using: false,
            column_list: Vec::new().into(),
        })),
        "WithScan"(ORDERING) => Scan::With(WithScan {
            entries: Vec::new(),
            query: Box::new(Scan::SingleRow),
            column_list: Vec::new(),
            is_ordered: true,
            recursive: false,
        }),
        "WithRefScan"(HINTS_AND_A_TABLE_CLAUSE_STAMP) => Scan::WithRef(WithRefScan {
            hint_list: hint_named("carried"),
            with_query_name: "q".to_string(),
            column_list: Vec::new(),
            node_source: Some(NodeSource::TableClause),
        }),
        "SetOperationScan"(HINTS) => Scan::SetOperation(SetOperationScan {
            hint_list: hint_named("carried"),
            op_type: SetOperationType::UnionAll,
            column_match_mode: SetOperationColumnMatchMode::ByPosition,
            column_propagation_mode: SetOperationColumnPropagationMode::Strict,
            input_item_list: Vec::new(),
            column_list: Vec::new(),
        }),
        "RecursiveScan"(HINTS) => Scan::Recursive(Box::new(RecursiveScan {
            hint_list: hint_named("carried"),
            op_type: RecursiveSetOperationType::UnionAll,
            non_recursive_term: Box::new(SetOperationItem {
                scan: ScanSpine::new(Scan::SingleRow),
                output_column_list: Vec::new(),
            }),
            recursive_term: Box::new(SetOperationItem {
                scan: ScanSpine::new(Scan::SingleRow),
                output_column_list: Vec::new(),
            }),
            column_list: Vec::new(),
        })),
        "RecursiveRefScan"(HINTS_AND_A_TABLE_CLAUSE_STAMP) => Scan::RecursiveRef(RecursiveRefScan {
            hint_list: hint_named("carried"),
            column_list: Vec::new(),
            node_source: Some(NodeSource::TableClause),
        }),
        "GraphRefScan"(NOTHING_BUT_A_COLUMN_LIST) => Scan::GraphRef(GraphRefScan {
            column_list: Vec::new(),
        }),
        "GraphLinearScan"(NOTHING_BUT_A_COLUMN_LIST) => Scan::GraphLinear(GraphLinearScan {
            scan_list: vec![Scan::SingleRow],
            column_list: Vec::new(),
        }),
        "GraphTableScan"(NOTHING_BUT_A_COLUMN_LIST) => Scan::GraphTable(GraphTableScan {
            property_graph: Arc::clone(&property_graph),
            input_scan: Box::new(Scan::SingleRow),
            shape_expr_list: Vec::new(),
            column_list: Vec::new(),
        }),
        "GraphCallScan"(NOTHING_BUT_A_COLUMN_LIST) => Scan::GraphCall(GraphCallScan {
            optional: false,
            subquery: Box::new(Scan::SingleRow),
            input_scan: Box::new(Scan::SingleRow),
            parameter_list: Vec::new(),
            column_list: Vec::new(),
        }),
        "GraphPatternScan"(HINTS) => Scan::GraphPattern(Box::new(GraphPatternScan {
            hint_list: hint_named("carried"),
            input_scan_list: vec![Scan::SingleRow],
            filter_expr: None,
            input_scan: Some(Box::new(Scan::SingleRow)),
            optional: false,
            column_list: Vec::new(),
        })),
        "GraphNodeScan"(HINTS) => Scan::GraphNode(Box::new(GraphNodeScan {
            filter_expr: None,
            hint_list: hint_named("carried"),
            label_expr: GraphLabelExpr::Wildcard {
                parse_location: None,
            },
            target_element_table_list: Vec::new(),
            column_list: Vec::new(),
        })),
        "GraphEdgeScan"(HINTS) => Scan::GraphEdge(Box::new(GraphEdgeScan {
            filter_expr: None,
            hint_list: hint_named("carried"),
            label_expr: GraphLabelExpr::Wildcard {
                parse_location: None,
            },
            target_element_table_list: Vec::new(),
            orientation: GraphEdgeOrientation::Any,
            lhs_hint_list: Vec::new(),
            rhs_hint_list: Vec::new(),
            cost_expr: None,
            column_list: Vec::new(),
        })),
        "GraphPathScan"(NOTHING_BUT_A_COLUMN_LIST) => Scan::GraphPath(Box::new(GraphPathScan {
            input_scan_list: vec![Scan::SingleRow],
            filter_expr: None,
            path: None,
            head: ResolvedColumn::new(1, "$graph", "head", Type::Int64),
            tail: ResolvedColumn::new(2, "$graph", "tail", Type::Int64),
            path_hint_list: Vec::new(),
            quantifier: None,
            group_variable_list: Vec::new(),
            path_mode: None,
            search_prefix: None,
            path_cost: None,
            column_list: Vec::new(),
        })),
        "MatchRecognizeScan"(NOTHING_BUT_A_COLUMN_LIST) => Scan::MatchRecognize(Box::new(MatchRecognizeScan {
            input: ScanSpine::new(Scan::SingleRow),
            option_list: Vec::new(),
            analytic_function_group_list: Vec::new(),
            pattern_variable_definition_list: Vec::new(),
            pattern: MatchRecognizePatternExpr::Empty {},
            after_match_skip_mode: AfterMatchSkipMode::EndOfMatch,
            measure_group_list: Vec::new(),
            match_number_column: ResolvedColumn::new(
                1,
                "$match_recognize",
                "$match_number",
                Type::Int64,
            ),
            match_row_number_column: ResolvedColumn::new(
                2,
                "$match_recognize",
                "$match_row_number",
                Type::Int64,
            ),
            classifier_column: ResolvedColumn::new(
                3,
                "$match_recognize",
                "$classifier",
                Type::String,
            ),
            column_list: Vec::new(),
        })),
    ]
}

#[test]
fn one_of_each_scan_variant_holds_every_scan_variant_once() {
    let mut distinct = Vec::new();
    for (kind, scan, _) in one_of_each_scan_variant() {
        let discriminant = std::mem::discriminant(&scan);
        assert!(
            !distinct.contains(&discriminant),
            "{kind} repeats a Scan variant"
        );
        distinct.push(discriminant);
    }
    assert_eq!(
        distinct.len(),
        Scan::VARIANT_COUNT,
        "`scan_base.rs`'s table is an exhaustive match, so it names every Scan variant once; \
         each one needs an entry here for the base-field test to read its row"
    );
}

fn graph_expand_call_over_no_property() -> GraphExpandCall {
    GraphExpandCall::new(
        Arc::new(GraphNodeTable::new(InstalledGraphElementTable::new(
            "t",
            ["g"],
            Arc::new(SimpleTable::new("t", vec![Column::new("a", Type::Int64)])),
            vec![0],
            Vec::new(),
            Vec::new(),
        ))),
        Vec::new(),
        None,
    )
}

fn scans_a_table_clause_can_build() -> Vec<Scan> {
    let table = Scan::Table(Box::new(table_scan_over(Vec::new())));
    let tvf = Scan::Tvf(Box::new(graph_expand_tvf_scan()));
    let with_ref = Scan::WithRef(WithRefScan {
        hint_list: Vec::new(),
        with_query_name: "q".to_string(),
        column_list: Vec::new(),
        node_source: None,
    });
    let recursive_ref = Scan::RecursiveRef(RecursiveRefScan {
        hint_list: Vec::new(),
        column_list: Vec::new(),
        node_source: None,
    });
    vec![table, tvf, with_ref, recursive_ref]
}

#[test]
fn every_scan_a_table_clause_builds_takes_the_stamp_rather_than_refusing_it() {
    for mut scan in scans_a_table_clause_can_build() {
        let kind = scan.as_node().kind();
        assert_eq!(
            scan.node_source(),
            None,
            "{kind} starts unstamped, so reading the stamp back proves the setter wrote it"
        );
        scan.set_node_source(NodeSource::TableClause);
        assert_eq!(
            scan.node_source(),
            Some(NodeSource::TableClause),
            "`resolve_tvf_table_clause` stamps whatever it resolved to and cannot refuse: \
             `scan_table` yields a TableScan, `resolve_tvf` a TvfScan, and `with_ref_scan` a \
             WithRefScan or -- for a recursive named subquery -- a RecursiveRefScan. Upstream \
             does the same, casting `output_scan` to ResolvedScan and calling set_node_source \
             on it (resolver_query.cc:18113). RecursiveRefScan is the one this port cannot \
             reach from SQL yet: `WITH RECURSIVE q AS (SELECT TRUE AS x UNION ALL SELECT \
             column_bool FROM tvf_one_relation_arg_with_fixed_output(TABLE q))` answers \
             `Table not found: q` because the recursive name is not registered when a TABLE \
             clause looks it up. It carries the field anyway, so that divergence stays an \
             error message to fix rather than a panic to discover. Got {kind}"
        );
    }
}

fn recursive_query_whose_reference_is(node_source: Option<NodeSource>) -> Statement {
    let seed = ResolvedColumn::new(1, "$union_all1", "x", Type::Int64);
    let recursive = ResolvedColumn::new(2, "$union_all", "x", Type::Int64);
    let referenced = ResolvedColumn::new(3, "q", "x", Type::Int64);
    let selected = ResolvedColumn::new(4, "q", "x", Type::Int64);

    let entry = WithEntry {
        name: "q".to_string(),
        subquery: Scan::Recursive(Box::new(RecursiveScan {
            hint_list: Vec::new(),
            op_type: RecursiveSetOperationType::UnionAll,
            non_recursive_term: Box::new(SetOperationItem {
                scan: ScanSpine::new(Scan::Project(ProjectScan {
                    hint_list: Vec::new(),
                    is_ordered: false,
                    input: ScanSpine::new(Scan::SingleRow),
                    exprs: vec![ComputedColumn {
                        column: seed.clone(),
                        expr: int64(1),
                    }],
                    column_list: vec![seed.clone()],
                    node_source: None,
                })),
                output_column_list: vec![seed],
            }),
            recursive_term: Box::new(SetOperationItem {
                scan: ScanSpine::new(Scan::Project(ProjectScan {
                    hint_list: Vec::new(),
                    is_ordered: false,
                    input: ScanSpine::new(Scan::RecursiveRef(RecursiveRefScan {
                        hint_list: Vec::new(),
                        column_list: vec![referenced.clone()],
                        node_source,
                    })),
                    exprs: Vec::new(),
                    column_list: vec![referenced.clone()],
                    node_source: None,
                })),
                output_column_list: vec![referenced],
            }),
            column_list: vec![recursive],
        })),
    };

    Statement::Query(QueryStmt {
        hint_list: Vec::new(),
        is_value_table: false,
        output_columns: vec![OutputColumn {
            name: "x".into(),
            column: selected.clone(),
        }],
        query: Scan::With(WithScan {
            entries: vec![entry],
            query: Box::new(Scan::Project(ProjectScan {
                hint_list: Vec::new(),
                is_ordered: false,
                input: ScanSpine::new(Scan::WithRef(WithRefScan {
                    hint_list: Vec::new(),
                    with_query_name: "q".to_string(),
                    column_list: vec![selected.clone()],
                    node_source: None,
                })),
                exprs: Vec::new(),
                column_list: vec![selected.clone()],
                node_source: None,
            })),
            column_list: vec![selected],
            is_ordered: false,
            recursive: true,
        }),
    })
}

#[test]
fn a_recursive_reference_a_table_clause_stamped_dumps_the_stamp_next_to_its_columns() {
    let stamped = recursive_query_whose_reference_is(Some(NodeSource::TableClause));
    assert_eq!(
        validate::validate(&stamped),
        Vec::new(),
        "the fixture is the tree `WITH RECURSIVE q AS (SELECT 1 AS x UNION ALL SELECT x FROM \
         q) SELECT x FROM q` resolves to, with the stamp a TABLE clause would add"
    );
    assert_eq!(
        stamped.debug_string(),
        "\
QueryStmt
  output_columns:
    x := q.x#4 [INT64]
  WithScan(recursive) [q.x#4]
    with_entry: q
      RecursiveScan(UNION_ALL) [$union_all.x#2]
        non_recursive_term: [$union_all1.x#1]
          ProjectScan [$union_all1.x#1]
            x#1 := Literal(Int64(1)) [INT64]
            SingleRowScan
        recursive_term: [q.x#3]
          ProjectScan [q.x#3]
            RecursiveRefScan [q.x#3] node_source=table_clause
    query:
      ProjectScan [q.x#4]
        WithRefScan(q) [q.x#4]
",
        "the tree is built rather than analyzed because the analyzer cannot reach a stamped \
         RecursiveRefScan yet: `TABLE q` naming a recursive named subquery answers `Table not \
         found: q`, so a query cannot settle this branch and the dumper is exercised at \
         the level that is. The stamp reaches the compact dump for the same reason it does on \
         a TableScan -- two trees that differ only in it must not dump alike"
    );
    assert!(
        !recursive_query_whose_reference_is(None)
            .debug_string()
            .contains("node_source"),
        "an ordinary recursive reference stamps nothing, so the marker means what it says"
    );
}

#[test]
fn clearing_project_ordering_leaves_the_input_ordered_and_clones_keep_both_flags() {
    let column = ResolvedColumn::new(1, "t", "x", Type::Int64);
    let input = Scan::OrderBy(OrderByScan {
        hint_list: Vec::new(),
        input: ScanSpine::new(Scan::Table(Box::new(table_scan_over(vec![column.clone()])))),
        items: vec![OrderByItem {
            column_ref: KeyColumnRef::local(column.clone()),
            collation: Collation::Unspecified,
            is_descending: false,
            null_order: NullOrderMode::Unspecified,
        }],
        column_list: vec![column.clone()],
        is_ordered: true,
    });
    let mut project = Scan::Project(ProjectScan {
        hint_list: Vec::new(),
        is_ordered: input.is_ordered(),
        input: ScanSpine::new(input),
        exprs: Vec::new(),
        column_list: vec![column],
        node_source: None,
    });
    let ordered_copy = ScanSpine::new(project.clone());
    assert!(project.is_ordered());
    assert!(ordered_copy.is_ordered());

    project.clear_is_ordered();
    let unordered_copy = ScanSpine::new(project.clone());
    assert!(!project.is_ordered());
    assert!(!unordered_copy.is_ordered());
    assert_ne!(*ordered_copy, *unordered_copy);
    for scan in [&project, &*ordered_copy, &*unordered_copy] {
        let Scan::Project(project) = scan else {
            panic!("the outer scan remains a projection");
        };
        assert!(project.input.is_ordered());
    }
}

#[test]
fn every_base_field_a_scan_carries_reads_back_through_the_row_that_generated_its_accessor() {
    let carried = hint_named("carried");
    let replacement = hint_named("replacement");
    let written = ResolvedColumn::new(9, "$written", "c", Type::Int64);
    for (kind, mut scan, base) in one_of_each_scan_variant() {
        let layout = match scan.column_lists_mut() {
            ColumnLists::Absent => ColumnLayout::NoColumnList,
            ColumnLists::Shared(columns) => {
                columns.make_mut().push(written.clone());
                ColumnLayout::Plain
            }
            ColumnLists::Plain(columns) => {
                columns.push(written.clone());
                ColumnLayout::Plain
            }
            ColumnLists::Indexed(columns, indexes) => {
                columns.push(written.clone());
                indexes.push(0);
                ColumnLayout::Indexed
            }
        };
        assert_eq!(
            layout, base.columns,
            "{kind}'s fixture names every column-list field its struct declares, and the \
             mutable view is the only accessor that tells the two lists apart: a `scan_base.rs` \
             row calling an indexed kind `plain` hands out the columns without the ordinals \
             that have to stay in step with them, and a row calling a kind that has a list \
             `absent` hands out nothing to prune"
        );
        assert_eq!(
            scan.column_list(),
            match base.columns {
                ColumnLayout::NoColumnList => &[][..],
                ColumnLayout::Plain | ColumnLayout::Indexed => std::slice::from_ref(&written),
            },
            "{kind} reads back the column the mutable view just wrote, so the reading half of \
             the row is exercised on a value rather than on the empty list absence also \
             answers -- which is how an unreachable scan kind could be marked `absent` with \
             the whole suite green"
        );

        let hints: &[ResolvedOption] = if base.hints { &carried } else { &[] };
        assert_eq!(
            scan.hint_list(),
            hints,
            "{kind}'s fixture writes a hint into every hint_list field its struct declares, so \
             a `scan_base.rs` row calling a hinted kind `absent` reads back empty here and a row \
             calling a hintless kind `present` stops compiling"
        );
        assert_eq!(
            scan.is_ordered(),
            base.ordering,
            "{kind}'s fixture sets every is_ordered field its struct declares, so a \
             `scan_base.rs` row that misclassifies orderedness answers false for a scan that \
             carries an order"
        );
        assert_eq!(
            scan.node_source(),
            base.node_source,
            "{kind}'s fixture stamps every node_source field its struct declares, so the getter \
             is read for an answer rather than for totality: a kind carrying no field answers \
             None without panicking, and a `scan_base.rs` row that calls a stamped kind `absent` \
             answers None for a stamp that is there"
        );

        scan.clear_is_ordered();
        assert!(
            !scan.is_ordered(),
            "{kind} keeps an order the clearing setter was asked to drop"
        );

        if base.hints {
            scan.set_hint_list(replacement.clone());
            assert_eq!(
                scan.hint_list(),
                replacement.as_slice(),
                "{kind} carries a hint_list, so `hinted_mut` hands its slot out rather than \
                 raising the refusal that defends the hintless kinds"
            );
        }
    }
}

#[test]
#[should_panic(expected = "scan kind has no hint_list")]
fn hinting_a_scan_without_a_hint_list_panics() {
    Scan::SingleRow.set_hint_list(hint_named("carried"));
}

#[test]
#[should_panic(expected = "scan kind has no node_source")]
fn stamping_a_scan_without_a_node_source_panics() {
    Scan::SingleRow.set_node_source(NodeSource::TableClause);
}

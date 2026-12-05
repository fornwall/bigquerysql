use super::scan_base::one_of_each_scan_variant;
use super::*;

fn inner_join(left: Scan, right: Scan) -> Scan {
    Scan::Join(Box::new(JoinScan {
        hint_list: Vec::new(),
        left: ScanSpine::new(left),
        right: Box::new(right),
        join_type: JoinType::Inner,
        join_expr: None,
        has_using: false,
        column_list: Vec::new().into(),
    }))
}

fn deep_chain_over(base: Scan, depth: usize) -> Scan {
    let mut scan = base;
    for _ in 0..depth {
        scan = inner_join(scan, Scan::SingleRow);
    }
    scan
}

pub(super) fn deep_chain(depth: usize) -> Scan {
    deep_chain_over(Scan::SingleRow, depth)
}

fn deep_chain_under_a_right_operand(depth: usize) -> Scan {
    inner_join(Scan::SingleRow, deep_chain(depth))
}

fn bare_array_scan(input: Option<Scan>) -> Scan {
    Scan::Array(Box::new(ArrayScan {
        hint_list: Vec::new(),
        input: input.map(ScanSpine::new),
        array_expr_list: Vec::new(),
        element_column_list: Vec::new(),
        array_offset_column: None,
        join_expr: None,
        is_outer: false,
        column_list: Vec::new(),
    }))
}

fn deep_array_chain_over(base: Scan, depth: usize) -> Scan {
    let mut scan = base;
    for _ in 0..depth {
        scan = bare_array_scan(Some(scan));
    }
    scan
}

fn deep_array_chain(depth: usize) -> Scan {
    deep_array_chain_over(bare_array_scan(None), depth)
}

fn deep_tvf_chain(depth: usize) -> Scan {
    let function_call_signature = TableValuedFunctionSignature {
        arguments: vec![TableValuedFunctionArgument::any_relation()],
        result: TableValuedFunctionResult::RelationWithSchema(Vec::new()),
    };
    let tvf = TableValuedFunctionIdentity::Catalog(Arc::new(SimpleTableValuedFunction::new(
        ["f"],
        vec![function_call_signature.clone()],
        TableValuedFunctionOutput::Fixed(Vec::new()),
    )));
    let mut scan = Scan::SingleRow;
    for _ in 0..depth {
        scan = Scan::Tvf(Box::new(TvfScan {
            hint_list: Vec::new(),
            tvf: tvf.clone(),
            signature: ConcreteTvfSignature {
                arguments: vec![ConcreteTvfArgument::Relation(Vec::new())],
                result_schema: Vec::new(),
            },
            function_call_signature: function_call_signature.clone(),
            argument_list: vec![TvfArgument::Relation(Box::new(RelationArgument {
                scan: ScanSpine::new(scan),
                argument_column_list: Vec::new(),
            }))],
            column_index_list: Vec::new(),
            alias: None,
            node_source: None,
            history_bounds: None,
            column_list: Vec::new(),
        }));
    }
    scan
}

fn deep_pipe_set_operation_chain(depth: usize) -> Scan {
    let mut scan = Scan::SingleRow;
    for _ in 0..depth {
        scan = Scan::SetOperation(SetOperationScan {
            hint_list: Vec::new(),
            op_type: SetOperationType::UnionAll,
            column_match_mode: SetOperationColumnMatchMode::ByPosition,
            column_propagation_mode: SetOperationColumnPropagationMode::Strict,
            input_item_list: vec![
                SetOperationItem {
                    scan: ScanSpine::new(scan),
                    output_column_list: Vec::new(),
                },
                SetOperationItem {
                    scan: ScanSpine::new(Scan::SingleRow),
                    output_column_list: Vec::new(),
                },
            ],
            column_list: Vec::new(),
        });
    }
    scan
}

pub(super) const DEEP: usize = 100_000;

type Shape = fn(usize) -> Scan;

#[test]
fn deep_chains_in_every_position_clone_compare_and_drop() {
    let shapes: [(&str, Shape); 6] = [
        ("join", deep_chain),
        ("right operand", deep_chain_under_a_right_operand),
        ("array", deep_array_chain),
        ("join over an array", |depth| {
            deep_chain_over(deep_array_chain(depth), 1)
        }),
        ("array over a join", |depth| {
            deep_array_chain_over(deep_chain(depth), 1)
        }),
        ("project input", |depth| {
            Scan::Project(ProjectScan {
                hint_list: Vec::new(),
                is_ordered: false,
                input: ScanSpine::new(deep_chain(depth)),
                exprs: Vec::new(),
                column_list: Vec::new(),
                node_source: None,
            })
        }),
    ];
    for (name, build) in shapes {
        let chain = build(DEEP);
        assert!(
            chain == chain.clone(),
            "a deep {name} chain differs from its clone"
        );
        assert!(
            chain != build(DEEP - 1),
            "deep {name} chains of two depths compare equal"
        );
    }
    let with_ref = Scan::WithRef(WithRefScan {
        hint_list: Vec::new(),
        with_query_name: "q".to_string(),
        column_list: Vec::new(),
        node_source: None,
    });
    assert!(
        deep_chain_over(with_ref, DEEP) != deep_chain(DEEP),
        "deep join chains over two different bases compare equal"
    );

    let drop_only: [Shape; 2] = [
        |depth| (0..depth).fold(Scan::SingleRow, |scan, _| inner_join(Scan::SingleRow, scan)),
        |depth| deep_chain_over(deep_predicate_subquery_chain(depth), 1),
    ];
    for build in drop_only {
        drop(build(DEEP));
    }
}

fn deep_predicate_subquery_chain(depth: usize) -> Scan {
    let mut scan = Scan::SingleRow;
    for _ in 0..depth {
        scan = Scan::Filter(Box::new(FilterScan {
            input: ScanSpine::new(Scan::SingleRow),
            predicate: Expr::SubqueryExpr(Box::new(SubqueryExpr {
                hint_list: Vec::new(),
                subquery_type: SubqueryType::Exists,
                parameter_list: Vec::new(),
                in_expr: None,
                in_collation: Collation::default(),
                subquery: Box::new(scan),
                ty: Type::Bool,
            })),
            column_list: Vec::new(),
        }));
    }
    scan
}

struct Sink(usize);

impl std::fmt::Write for Sink {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        self.0 += s.len();
        Ok(())
    }
}

#[test]
fn a_deep_tvf_relation_chain_clones_compares_renders_and_drops_on_a_small_stack() {
    let depth = 2_000;
    std::thread::Builder::new()
        .stack_size(128 * 1024)
        .spawn(move || {
            let scan = deep_tvf_chain(depth);
            let copy = scan.clone();
            assert!(scan == copy, "a clone of a deep TVF chain differs from it");
            let mut sink = Sink(0);
            write!(sink, "{scan:?}").expect("rendering a deep TVF chain");
            assert!(
                sink.0 > depth * 20,
                "the TVF rendering is truncated: {} bytes for {depth} levels",
                sink.0
            );
            drop(copy);
            drop(scan);
        })
        .expect("spawn")
        .join()
        .expect("a deep TVF relation chain overflowed the stack");
}

#[test]
fn a_deep_chain_renders_with_debug_without_overflowing_the_stack() {
    let plain = 10_000;
    let pretty = 300;
    let trees = vec![
        (deep_chain(plain), plain, false),
        (deep_chain_under_a_right_operand(plain), plain, false),
        (deep_chain(pretty), pretty, true),
        (deep_chain_under_a_right_operand(pretty), pretty, true),
    ];

    std::thread::Builder::new()
        .stack_size(128 * 1024)
        .spawn(move || {
            for (scan, n, alternate) in trees {
                let mut sink = Sink(0);
                if alternate {
                    write!(sink, "{scan:#?}").expect("rendering a deep chain");
                } else {
                    write!(sink, "{scan:?}").expect("rendering a deep chain");
                }
                assert!(
                    sink.0 > n * 20,
                    "the rendering is truncated: {} bytes for {n} levels",
                    sink.0
                );
            }
        })
        .expect("spawn")
        .join()
        .expect("rendering a deep chain overflowed the stack");
}

fn chain_shapes() -> Vec<Scan> {
    let column = ResolvedColumn::new(1, "t", "a", Type::Int64);
    let table = || {
        Scan::Table(Box::new(TableScan {
            alias: Some("x".to_string()),
            ..table_scan_over(vec![column.clone()])
        }))
    };
    let dressed = |left: Scan, right: Scan| {
        Scan::Join(Box::new(JoinScan {
            hint_list: Vec::new(),
            left: ScanSpine::new(left),
            right: Box::new(right),
            join_type: JoinType::Full,
            join_expr: Some(Expr::local_column_ref(column.clone())),
            has_using: false,
            column_list: vec![column.clone()].into(),
        }))
    };

    let mut shapes = vec![
        deep_chain(1),
        deep_chain(2),
        deep_chain(3),
        deep_chain_over(table(), 3),
        dressed(table(), table()),
        dressed(dressed(table(), table()), table()),
        deep_chain_under_a_right_operand(3),
        dressed(deep_chain(3), deep_chain(3)),
        Scan::Project(ProjectScan {
            hint_list: Vec::new(),
            is_ordered: false,
            input: ScanSpine::new(deep_chain_over(table(), 3)),
            exprs: vec![ComputedColumn {
                column: column.clone(),
                expr: int64(1),
            }],
            column_list: vec![column.clone()],
            node_source: None,
        }),
        Scan::With(WithScan {
            entries: vec![WithEntry {
                name: "q".to_string(),
                subquery: deep_chain(2),
            }],
            query: Box::new(deep_chain(2)),
            column_list: Vec::new(),
            is_ordered: true,
            recursive: false,
        }),
        deep_array_chain(0),
        deep_array_chain(1),
        deep_array_chain(3),
        deep_array_chain_over(table(), 3),
        dressed_array(deep_array_chain(2)),
        deep_array_chain_over(deep_chain(2), 2),
        deep_chain_over(deep_array_chain(2), 2),
        deep_tvf_chain(2),
        deep_pipe_set_operation_chain(2),
    ];
    for (_, level) in dressed_levels() {
        shapes.push(level(table()));
        shapes.push(level(level(table())));
        shapes.push(level(level(level(deep_chain_over(table(), 2)))));
        shapes.push(deep_chain_over(level(level(table())), 2));
        shapes.push(dressed(level(level(table())), level(table())));
    }
    shapes.push(stacked_levels(table(), 2));
    shapes.push(stacked_levels(stacked_levels(table(), 1), 1));
    shapes
}

fn stacked_levels(base: Scan, rounds: usize) -> Scan {
    let mut scan = base;
    for _ in 0..rounds {
        for (_, level) in dressed_levels() {
            scan = level(scan);
        }
    }
    scan
}

type Level = Box<dyn Fn(Scan) -> Scan>;

macro_rules! dressed_levels {
    ($($name:literal => |$input:ident| $scan:expr),+ $(,)?) => {
        vec![$(($name, Box::new(move |$input: Scan| $scan) as Level)),+]
    };
}

fn dressed_levels() -> Vec<(&'static str, Level)> {
    let column = |id: usize, name: &str| ResolvedColumn::new(id, "t", name, Type::Int64);
    let analytic_group = move || AnalyticFunctionGroup {
        partition_by: Some(WindowPartitioning {
            hint_list: Vec::new(),
            partition_by_list: vec![KeyColumnRef::local(column(3, "c"))],
        }),
        order_by: Some(WindowOrdering {
            hint_list: Vec::new(),
            order_by_item_list: vec![OrderByItem {
                column_ref: KeyColumnRef::local(column(3, "c")),
                is_descending: true,
                null_order: NullOrderMode::NullsLast,
                collation: Collation::UndCi,
            }],
        }),
        analytic_function_list: vec![ComputedColumn {
            column: column(4, "d"),
            expr: Expr::AnalyticFunctionCall(Box::new(AnalyticCall {
                hint_list: Vec::new(),
                function: crate::Function::Builtin(crate::BuiltinFunction::RowNumber),
                written_alias: WrittenAlias::Canonical,
                args: Vec::new(),
                distinct: false,
                null_handling: NullHandlingModifier::IgnoreNulls,
                where_expr: None,
                window_frame: None,
                ty: Type::Int64,
                error_mode: ErrorMode::SafeErrorMode,
                signature: CallSignature::each_argument_required(),
                collation_list: Default::default(),
            })),
        }],
    };

    dressed_levels![
        "Sample" => |input| Scan::Sample(Box::new(SampleScan {
            input_scan: ScanSpine::new(input),
            method: "reservoir".to_string(),
            size: int64(1),
            unit: SampleUnit::Percent,
            repeatable_argument: Some(int64(1)),
            weight_column: Some(column(9, "weight")),
            partition_by_list: vec![Expr::ColumnRef {
                column: column(1, "a"),
                is_correlated: false,
            }],
            column_list: vec![column(1, "a")],
        })),
        "Filter" => |input| Scan::Filter(Box::new(FilterScan {
            input: ScanSpine::new(input),
            predicate: Expr::Literal {
                value: Value::Bool(true),
                ty: Type::Bool,
                has_explicit_type: true,
                float_literal_id: crate::resolved::FloatLiteralId::default(),
            },
            column_list: vec![column(1, "a")],
        })),
        "Project" => |input| Scan::Project(ProjectScan {
            hint_list: Vec::new(),
            is_ordered: input.is_ordered(),
            input: ScanSpine::new(input),
            exprs: vec![ComputedColumn {
                column: column(3, "c"),
                expr: int64(1),
            }],
            column_list: vec![column(1, "a"), column(3, "c")],
            node_source: Some(NodeSource::TableClause),
        }),
        "Aggregate" => |input| Scan::Aggregate(Box::new(AggregateScan {
            hint_list: Vec::new(),
            input: ScanSpine::new(input),
            base: AggregateBase {
                group_by_list: vec![ComputedColumn {
                    column: column(3, "c"),
                    expr: int64(1),
                }],
                aggregate_list: vec![ComputedColumn {
                    column: column(4, "d"),
                    expr: int64(1),
                }],
                grouping_set_list: vec![GroupingSet::Set(vec![int64(1)])],
                grouping_call_list: vec![GroupingCall {
                    group_by_column: column(3, "c"),
                    output_column: column(5, "grouping"),
                }],
                column_list: vec![column(3, "c"), column(4, "d")],
            },
        })),
        "Pivot" => |input| Scan::Pivot(Box::new(PivotScan {
            input: ScanSpine::new(input),
            group_by_list: vec![ComputedColumn {
                column: column(3, "c"),
                expr: int64(1),
            }],
            pivot_expr_list: vec![PivotExpr {
                expr: int64(1),
                parse_location: crate::Span::new(1, 2),
            }],
            for_expr: PivotForExpr {
                expr: int64(1),
                parse_location: crate::Span::new(3, 4),
            },
            pivot_value_list: vec![PivotValueExpr {
                expr: int64(1),
                preserve_in_literal_remover: true,
            }],
            pivot_column_list: vec![PivotColumn {
                column: column(6, "pivot"),
                pivot_expr_index: 0,
                pivot_value_index: 0,
            }],
            column_list: vec![column(6, "pivot")],
        })),
        "Unpivot" => |input| Scan::Unpivot(Box::new(UnpivotScan {
            input: ScanSpine::new(input),
            value_column_list: vec![column(7, "value")],
            label_column: column(8, "label"),
            label_list: vec![int64(1)],
            unpivot_arg_list: vec![UnpivotArg {
                column_list: vec![Expr::ColumnRef {
                    column: column(6, "pivot"),
                    is_correlated: false,
                }],
            }],
            projected_input_column_list: vec![ComputedColumn {
                column: column(3, "c"),
                expr: int64(1),
            }],
            include_nulls: true,
            column_list: vec![column(7, "value"), column(8, "label")],
        })),
        "Analytic" => |input| Scan::Analytic(AnalyticScan {
            input: ScanSpine::new(input),
            function_group_list: vec![analytic_group()],
            column_list: vec![column(3, "c"), column(4, "d")],
        }),
        "MatchRecognize" => |input| Scan::MatchRecognize(Box::new(MatchRecognizeScan {
            input: ScanSpine::new(input),
            option_list: vec![ResolvedOption {
                qualifier: Some("q".to_string()),
                name: "use_longest_match".to_string(),
                value: int64(1),
                assignment_op: AssignmentOp::AddAssign,
            }],
            analytic_function_group_list: vec![analytic_group()],
            pattern_variable_definition_list: vec![MatchRecognizeVariableDefinition {
                name: "a".to_string(),
                predicate: int64(1),
            }],
            pattern: MatchRecognizePatternExpr::Quantification {
                operand: Box::new(MatchRecognizePatternExpr::VariableRef("a".to_string())),
                lower_bound: Box::new(int64(1)),
                upper_bound: Some(Box::new(int64(1))),
                is_reluctant: true,
            },
            after_match_skip_mode: AfterMatchSkipMode::NextRow,
            measure_group_list: vec![MeasureGroup {
                pattern_variable_ref: Some("a".to_string()),
                aggregate_list: vec![ComputedColumn {
                    column: column(4, "d"),
                    expr: int64(1),
                }],
            }],
            match_number_column: column(10, "$match_number"),
            match_row_number_column: column(11, "$match_row_number"),
            classifier_column: column(12, "$classifier"),
            column_list: vec![column(4, "d")],
        })),
        "OrderBy" => |input| Scan::OrderBy(OrderByScan {
            hint_list: Vec::new(),
            input: ScanSpine::new(input),
            items: vec![OrderByItem {
                column_ref: KeyColumnRef::local(column(3, "c")),
                collation: Collation::UndCi,
                is_descending: true,
                null_order: NullOrderMode::NullsFirst,
            }],
            column_list: vec![column(3, "c")],
            is_ordered: true,
        }),
        "LimitOffset" => |input| Scan::LimitOffset(Box::new(LimitOffsetScan {
            input: ScanSpine::new(input),
            limit: int64(1),
            offset: Some(int64(1)),
            column_list: vec![column(3, "c")],
            is_ordered: true,
        })),
        "Join" => |input| Scan::Join(Box::new(JoinScan {
            hint_list: Vec::new(),
            left: ScanSpine::new(input),
            right: Box::new(Scan::SingleRow),
            join_type: JoinType::Full,
            join_expr: Some(int64(1)),
            has_using: true,
            column_list: vec![column(1, "a")].into(),
        })),
        "Array" => |input| dressed_array(input),
    ]
}

#[test]
fn every_spine_variant_is_a_dressed_level() {
    let mut heads: Vec<std::mem::Discriminant<Scan>> = Vec::new();
    for (_, level) in dressed_levels() {
        heads.push(std::mem::discriminant(&level(Scan::SingleRow)));
    }
    let mut spined: Vec<std::mem::Discriminant<Scan>> = Vec::new();
    for (_, scan, _) in one_of_each_scan_variant() {
        if crate::spine::SpineNode::spine_child(&scan).is_some() {
            spined.push(std::mem::discriminant(&scan));
        }
    }
    for head in &spined {
        assert!(
            heads.contains(head),
            "a Scan variant with a spine child owes `dressed_levels` an entry: it is what \
             `debug_renders_a_chain_exactly_as_the_derive_does` and \
             `a_deep_chain_of_every_spine_variant_clones_compares_renders_and_drops` read the \
             variant set off, and a variant missing here is a field list nothing checks"
        );
    }
    assert_eq!(heads.len(), spined.len(), "one level per spine variant");
}

#[test]
fn a_deep_chain_of_every_spine_variant_clones_compares_renders_and_drops() {
    for (name, level) in dressed_levels() {
        let mut chain = Scan::SingleRow;
        for _ in 0..DEEP {
            chain = level(chain);
        }
        let copy = chain.clone();
        assert!(
            chain == copy,
            "a clone of a deep {name} chain differs from it"
        );
        drop(copy);
        drop(chain);
    }
}

#[test]
fn a_deep_chain_of_every_spine_variant_clones_compares_renders_and_drops_on_a_small_stack() {
    let plain = 2_000;
    let mut trees = Vec::new();
    for (name, level) in dressed_levels() {
        let mut chain = Scan::SingleRow;
        for _ in 0..plain {
            chain = level(chain);
        }
        trees.push((name, chain));
    }

    std::thread::Builder::new()
        .stack_size(128 * 1024)
        .spawn(move || {
            for (name, scan) in &trees {
                let copy: Scan = (*scan).clone();
                assert!(
                    scan == &copy,
                    "a clone of a deep {name} chain differs from it"
                );
                let mut sink = Sink(0);
                write!(sink, "{scan:?}").expect("rendering a deep chain");
                assert!(
                    sink.0 > plain * 20,
                    "the {name} rendering is truncated: {} bytes for {plain} levels",
                    sink.0
                );
                drop(copy);
            }
            drop(trees);
        })
        .expect("spawn")
        .join()
        .expect("operating on a deep chain of one spine variant overflowed the stack");
}

fn dressed_array(input: Scan) -> Scan {
    let column = ResolvedColumn::new(2, "$array", "e", Type::Int64);
    Scan::Array(Box::new(ArrayScan {
        hint_list: Vec::new(),
        input: Some(ScanSpine::new(input)),
        array_expr_list: vec![int64(1)],
        element_column_list: vec![column.clone()],
        array_offset_column: Some(ResolvedColumn::new(
            3,
            "$array_offset",
            "offset",
            Type::Int64,
        )),
        join_expr: Some(Expr::local_column_ref(column.clone())),
        is_outer: true,
        column_list: vec![column],
    }))
}

#[test]
fn debug_renders_a_chain_exactly_as_the_derive_does() {
    let expected = "Join(JoinScan { hint_list: [], left: Join(JoinScan { hint_list: [], left: \
                    SingleRow, right: SingleRow, join_type: Inner, join_expr: None, has_using: \
                    false, column_list: [] }), right: SingleRow, join_type: Inner, join_expr: \
                    None, has_using: false, column_list: [] })";
    assert_eq!(
        format!("{:?}", deep_chain(2)),
        expected,
        "the iterative walk"
    );
    assert_eq!(
        format!("{:1?}", deep_chain(2)),
        expected,
        "the derive itself"
    );

    let expected = "\
Join(
    JoinScan {
        hint_list: [],
        left: Join(
            JoinScan {
                hint_list: [],
                left: SingleRow,
                right: SingleRow,
                join_type: Inner,
                join_expr: None,
                has_using: false,
                column_list: [],
            },
        ),
        right: SingleRow,
        join_type: Inner,
        join_expr: None,
        has_using: false,
        column_list: [],
    },
)";
    assert_eq!(
        format!("{:#?}", deep_chain(2)),
        expected,
        "the iterative walk"
    );
    assert_eq!(
        format!("{:#1?}", deep_chain(2)),
        expected,
        "the derive itself"
    );

    for (i, scan) in chain_shapes().into_iter().enumerate() {
        assert_eq!(format!("{scan:?}"), format!("{scan:1?}"), "shape {i}");
        assert_eq!(format!("{scan:#?}"), format!("{scan:#1?}"), "shape {i}");
        assert_eq!(format!("{scan:x?}"), format!("{scan:1x?}"), "shape {i}");
        assert_eq!(format!("{scan:X?}"), format!("{scan:1X?}"), "shape {i}");
    }
}

#[test]
fn a_nul_in_the_tree_is_not_mistaken_for_the_hole_marker() {
    let nul = "\u{0}";
    let column = ResolvedColumn::new(1, format!("t{nul}"), format!("a{nul}"), Type::Int64);
    let base = Scan::WithRef(WithRefScan {
        hint_list: Vec::new(),
        with_query_name: format!("q{nul}"),
        column_list: vec![column.clone()],
        node_source: None,
    });
    let level = |left: Scan| {
        Scan::Join(Box::new(JoinScan {
            hint_list: Vec::new(),
            left: ScanSpine::new(left),
            right: Box::new(Scan::WithRef(WithRefScan {
                hint_list: Vec::new(),
                with_query_name: format!("r{nul}"),
                column_list: Vec::new(),
                node_source: None,
            })),
            join_type: JoinType::Inner,
            join_expr: Some(string_literal(&format!("s{nul}"))),
            has_using: false,
            column_list: vec![column.clone()].into(),
        }))
    };
    let bytes = Scan::Filter(Box::new(FilterScan {
        input: ScanSpine::new(level(level(base.clone()))),
        predicate: Expr::Literal {
            value: Value::Bytes(vec![0, 1, 0]),
            ty: Type::Bytes,
            has_explicit_type: false,
            float_literal_id: crate::resolved::FloatLiteralId::default(),
        },
        column_list: Vec::new(),
    }));

    for scan in [level(level(level(base))), bytes] {
        assert_eq!(format!("{scan:?}"), format!("{scan:1?}"));
        assert_eq!(format!("{scan:#?}"), format!("{scan:#1?}"));
    }
}

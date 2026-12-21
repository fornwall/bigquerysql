use super::*;
use crate::resolved::visit::NodeMut;

fn match_recognize_scan(statement: &mut Statement) -> &mut MatchRecognizeScan {
    let Statement::Query(query) = statement else {
        unreachable!("fixture shape")
    };
    let Scan::MatchRecognize(scan) = &mut query.query else {
        unreachable!("fixture shape")
    };
    scan
}

fn matching_dump_lines(statement: &Statement, prefixes: &[&str]) -> Vec<String> {
    statement
        .debug_string()
        .lines()
        .filter(|line| {
            prefixes
                .iter()
                .any(|prefix| line.trim_start().starts_with(prefix))
        })
        .map(str::to_string)
        .collect()
}

#[test]
fn match_recognize_dump_distinguishes_options() {
    let mut statement = match_recognize_fixture();
    let scan = match_recognize_scan(&mut statement);
    scan.option_list = vec![option_named("use_longest_match", boolean(true))];
    assert_eq!(
        matching_dump_lines(&statement, &["option_list:", "use_longest_match"]),
        [
            "    option_list:",
            "      use_longest_match := Literal(Bool(true)) [BOOL]",
        ]
    );

    match_recognize_scan(&mut statement).option_list[0].value = boolean(false);
    assert_eq!(
        matching_dump_lines(&statement, &["option_list:", "use_longest_match"]),
        [
            "    option_list:",
            "      use_longest_match := Literal(Bool(false)) [BOOL]",
        ]
    );
}

#[test]
fn match_recognize_dump_distinguishes_order_item_details() {
    let mut statement = match_recognize_fixture();
    let group = &mut match_recognize_scan(&mut statement).analytic_function_group_list[0];
    group.order_by = Some(WindowOrdering {
        hint_list: Vec::new(),
        order_by_item_list: vec![OrderByItem {
            column_ref: KeyColumnRef::local(ResolvedColumn::new(9, "t", "s", Type::String)),
            collation: Collation::UndCi,
            is_descending: true,
            null_order: NullOrderMode::NullsFirst,
        }],
    });
    assert_eq!(
        matching_dump_lines(&statement, &["order_by:"]),
        ["    order_by: t.s#9 DESC NULLS FIRST COLLATE und:ci"]
    );

    let ordering = match_recognize_scan(&mut statement).analytic_function_group_list[0]
        .order_by
        .as_mut()
        .expect("fixture field");
    ordering.order_by_item_list[0].collation = Collation::Unspecified;
    ordering.order_by_item_list[0].is_descending = false;
    ordering.order_by_item_list[0].null_order = NullOrderMode::NullsLast;
    assert_eq!(
        matching_dump_lines(&statement, &["order_by:"]),
        ["    order_by: t.s#9 ASC NULLS LAST"]
    );
}

#[test]
fn a_dump_marks_every_correlated_key() {
    let key = KeyColumnRef::local(ResolvedColumn::new(9, "t", "s", Type::String));
    let item = OrderByItem {
        column_ref: key.clone(),
        collation: Collation::Unspecified,
        is_descending: false,
        null_order: NullOrderMode::Unspecified,
    };
    let mut statements = [one_of_everything(), match_recognize_fixture()];
    statements[0].for_each_node_mut(|node| {
        if let NodeMut::Expr(Expr::AggregateFunctionCall(call)) = node {
            call.order_by_item_list = vec![item.clone()].into_boxed_slice();
        }
    });
    let group = &mut match_recognize_scan(&mut statements[1]).analytic_function_group_list[0];
    group.partition_by = Some(WindowPartitioning {
        hint_list: Vec::new(),
        partition_by_list: vec![key],
    });
    group.order_by = Some(WindowOrdering {
        hint_list: Vec::new(),
        order_by_item_list: vec![item],
    });

    let mut marked = Vec::new();
    for statement in &mut statements {
        let before = statement.debug_string();
        statement.for_each_node_mut(|node| match node {
            NodeMut::OrderByItem(item) => item.column_ref.is_correlated = true,
            NodeMut::AnalyticFunctionGroup(group) => {
                for key in group
                    .partition_by
                    .iter_mut()
                    .flat_map(|p| &mut p.partition_by_list)
                {
                    key.is_correlated = true;
                }
            }
            _ => {}
        });
        let after = statement.debug_string();
        marked.extend(
            before
                .lines()
                .zip(after.lines())
                .filter(|(before, after)| before != after)
                .map(|(_, after)| after.trim_start().to_owned()),
        );
    }
    assert_eq!(
        marked,
        [
            "order_by: ColumnRef(t.c#3, correlated) [INT64] ASC",
            "group PARTITION BY t.c#3 (correlated) ORDER BY t.c#3 (correlated) DESC NULLS LAST",
            "pivot_expr: $count_star() [INT64] ORDER BY t.s#9 (correlated) @0-0",
            "partition_by: t.s#9 (correlated)",
            "order_by: t.s#9 (correlated) ASC",
        ]
    );
}

#[test]
fn match_recognize_dump_distinguishes_window_hints() {
    let ordered = ResolvedColumn::new(9, "t", "s", Type::String);
    let mut statement = match_recognize_fixture();
    let group = &mut match_recognize_scan(&mut statement).analytic_function_group_list[0];
    group.partition_by = Some(WindowPartitioning {
        hint_list: hint_named("partition"),
        partition_by_list: vec![KeyColumnRef::local(ordered.clone())],
    });
    group.order_by = Some(WindowOrdering {
        hint_list: hint_named("ordering"),
        order_by_item_list: vec![OrderByItem {
            column_ref: KeyColumnRef::local(ordered),
            collation: Collation::Unspecified,
            is_descending: false,
            null_order: NullOrderMode::Unspecified,
        }],
    });
    assert_eq!(
        matching_dump_lines(&statement, &["partition_by:", "order_by:"]),
        [
            "    partition_by: t.s#9 hints(partition := Literal(String(\"partition\")) [STRING])",
            "    order_by: t.s#9 ASC hints(ordering := Literal(String(\"ordering\")) [STRING])",
        ]
    );

    let group = &mut match_recognize_scan(&mut statement).analytic_function_group_list[0];
    group
        .partition_by
        .as_mut()
        .expect("fixture field")
        .hint_list = hint_named("changed_partition");
    let ordering = group.order_by.as_mut().expect("fixture field");
    ordering.hint_list = hint_named("changed_ordering");
    assert_eq!(
        matching_dump_lines(&statement, &["partition_by:", "order_by:"]),
        [
            "    partition_by: t.s#9 hints(changed_partition := Literal(String(\"changed_partition\")) [STRING])",
            "    order_by: t.s#9 ASC hints(changed_ordering := Literal(String(\"changed_ordering\")) [STRING])",
        ]
    );
}

#[test]
fn a_dump_targets_any_writer_and_a_writer_failure_is_reachable() {
    let write: fn(&Statement, &mut dyn std::fmt::Write) -> std::fmt::Result =
        Statement::write_debug_string;

    struct Budgeted {
        out: String,
        budget: usize,
    }

    impl std::fmt::Write for Budgeted {
        fn write_str(&mut self, s: &str) -> std::fmt::Result {
            if s.len() > self.budget {
                return Err(std::fmt::Error);
            }
            self.budget -= s.len();
            self.out.push_str(s);
            Ok(())
        }
    }

    for stmt in every_fixture() {
        let mut writer = Budgeted {
            out: String::new(),
            budget: usize::MAX,
        };
        write(&stmt, &mut writer).expect("a writer with room to spare cannot fail");
        assert_eq!(writer.out, stmt.debug_string());

        let mut writer = Budgeted {
            out: String::new(),
            budget: 8,
        };
        assert!(
            write(&stmt, &mut writer).is_err(),
            "a writer that runs out of room mid-dump must surface as an Err from \
             write_debug_string rather than a silently truncated string. Note what this \
             cannot see: it asserts the dump failed *somewhere*, not that any particular \
             write propagated, so a single site that dropped its Result would still leave \
             this green -- a later site fails too, on the same exhausted budget, and \
             propagates instead. Nor can a golden see it, because a swallowed error moves \
             no bytes when the writer is a String. Reading the call site is what establishes \
             propagation; this pin only establishes that failure is reachable at all",
        );
    }
}

#[test]
fn graph_dump_negates_a_label() {
    let mut statement = graph_pattern_fixture();
    statement.for_each_node_mut(|node| {
        if let crate::resolved::visit::NodeMut::Scan(Scan::GraphNode(scan)) = node {
            scan.label_expr = GraphLabelExpr::Nary {
                op: GraphLabelLogicalOp::Not,
                operand_list: vec![GraphLabelExpr::Wildcard {
                    parse_location: None,
                }],
                parse_location: None,
            };
        }
    });
    assert_eq!(
        matching_dump_lines(&statement, &["label: !"]),
        ["            label: !%", "            label: !%"]
    );
}

#[test]
fn relation_argument_scans_follow_all_arguments_last_first() {
    let embedding = || vec![Column::new("e", Type::Array(Arc::new(Type::Float64)))];
    let catalog = crate::SimpleCatalog::new()
        .with_table(SimpleTable::new("base", embedding()))
        .with_table(SimpleTable::new("query", embedding()));
    let sql = "SELECT 1 FROM VECTOR_SEARCH(TABLE base, 'e', TABLE query)";
    let dump = crate::analyze(sql, &catalog)
        .unwrap()
        .statement()
        .debug_string();
    let base = dump.find("TableScan(base)").unwrap();
    let query = dump.find("TableScan(query)").unwrap();
    assert!(
        dump.rfind("argument:").unwrap() < query && query < base,
        "{dump}"
    );
}

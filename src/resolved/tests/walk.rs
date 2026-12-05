use super::deep_chains::{DEEP, deep_chain};
use super::scan_base::one_of_each_scan_variant;
use super::*;
use crate::function::{BuiltinFunction, Function};

#[test]
fn descendants_mut_visits_the_same_nodes() {
    for mut stmt in every_fixture() {
        let borrowed: Vec<&str> = stmt.descendants().map(Node::kind).collect();
        let mut mutable: Vec<&str> = Vec::new();
        stmt.for_each_node_mut(|node| mutable.push(node.kind()));
        assert_eq!(
            borrowed, mutable,
            "both walkers expand the same table in `visit.rs`; this checks the \
             four slot expansions that differ by mutability — \
             `iter`/`iter_mut`, `as_ref`/`as_mut`, `as_deref`/`as_deref_mut` and the \
             `{{Ty}}` slot's `&*`/`&mut *` — plus the hand-written `Children`/\
             `ChildrenMut` impls for `GraphLabelExpr`, which are still two sources that \
             can drift"
        );
    }
}

#[test]
fn aggregate_modifiers_are_children_in_resolved_field_order() {
    let mut call = Expr::AggregateFunctionCall(Box::new(AggregateCall {
        hint_list: Vec::new(),
        function: Function::Builtin(BuiltinFunction::ArrayAgg),
        written_alias: WrittenAlias::Canonical,
        args: vec![int64(1)],
        distinct: false,
        null_handling: NullHandlingModifier::IgnoreNulls,
        where_expr: Some(Box::new(boolean(true))),
        order_by_item_list: vec![OrderByItem {
            column_ref: KeyColumnRef::local(ResolvedColumn::new(1, "t", "sort", Type::Int64)),
            is_descending: false,
            null_order: NullOrderMode::Unspecified,
            collation: Default::default(),
        }]
        .into_boxed_slice(),
        limit: Some(Box::new(int64(1))),
        multi_level: None,
        having_modifier: Some(Box::new(AggregateHavingModifier {
            kind: AggregateHavingModifierKind::Max,
            expr: int64(1),
        })),
        ty: Type::Array(Arc::new(Type::Int64)),
        error_mode: ErrorMode::DefaultErrorMode,
        signature: CallSignature::each_argument_required(),
        collation_list: Default::default(),
    }));
    let borrowed: Vec<&str> = call.descendants().map(Node::kind).collect();
    assert_eq!(
        borrowed,
        ["Expr", "Expr", "Expr", "Expr", "OrderByItem", "Expr"],
        "root, argument, WHERE expression, HAVING expression, ORDER BY item, LIMIT expression",
    );
    let mut mutable = Vec::new();
    call.for_each_node_mut(|node| mutable.push(node.kind()));
    assert_eq!(mutable, borrowed);
}

fn query_over(query: Scan) -> Statement {
    Statement::Query(QueryStmt {
        hint_list: Vec::new(),
        output_columns: Vec::new(),
        is_value_table: false,
        query,
    })
}

fn multi_level_aggregate_query() -> Statement {
    let grouped = ResolvedColumn::new(2, "t", "g", Type::Int64);
    let call = Expr::AggregateFunctionCall(Box::new(AggregateCall {
        hint_list: hint_named("call"),
        function: Function::Builtin(BuiltinFunction::ArrayAgg),
        written_alias: WrittenAlias::Canonical,
        args: vec![int64(1)],
        distinct: false,
        null_handling: NullHandlingModifier::DefaultNullHandling,
        where_expr: Some(Box::new(boolean(true))),
        order_by_item_list: vec![OrderByItem {
            column_ref: KeyColumnRef::local(grouped.clone()),
            is_descending: false,
            null_order: NullOrderMode::Unspecified,
            collation: Default::default(),
        }]
        .into_boxed_slice(),
        limit: Some(Box::new(int64(1))),
        multi_level: Some(Box::new(AggregateGrouping {
            group_by_list: vec![ComputedColumn {
                column: grouped,
                expr: int64(2),
            }],
            hint_list: hint_named("grouping"),
            aggregate_list: Vec::new(),
            having_expr: Some(Box::new(boolean(false))),
        })),
        having_modifier: Some(Box::new(AggregateHavingModifier {
            kind: AggregateHavingModifierKind::Max,
            expr: int64(1),
        })),
        ty: Type::Array(Arc::new(Type::Int64)),
        error_mode: ErrorMode::DefaultErrorMode,
        signature: CallSignature::each_argument_required(),
        collation_list: Default::default(),
    }));
    query_over(Scan::Project(ProjectScan {
        hint_list: Vec::new(),
        is_ordered: false,
        input: ScanSpine::new(Scan::SingleRow),
        exprs: vec![ComputedColumn {
            column: ResolvedColumn::new(1, "t", "agg", Type::Array(Arc::new(Type::Int64))),
            expr: call,
        }],
        column_list: Vec::new(),
        node_source: None,
    }))
}

#[test]
fn the_validator_walks_exactly_the_nodes_the_visitor_yields() {
    let statements = every_fixture()
        .chain(
            one_of_each_scan_variant()
                .into_iter()
                .map(|(_, scan, _)| query_over(scan)),
        )
        .chain([
            multi_level_aggregate_query(),
            query_over(Scan::Table(Box::new(TableScan {
                for_system_time_expr: Some(Box::new(int64(1))),
                ..table_scan_over(Vec::new())
            }))),
        ]);
    for statement in statements {
        let mut yielded: Vec<(&str, *const ())> = statement
            .descendants()
            .map(|node| (node.kind(), node.address()))
            .collect();
        let mut walked = validate::walked_nodes(&statement);
        yielded.sort_unstable();
        walked.sort_unstable();
        assert_eq!(
            walked,
            yielded,
            "the validator hand-walks some nodes to give each child its own visible columns, and \
             a child it forgets there is never validated:\n{}",
            statement.debug_string()
        );
    }
}

#[test]
fn the_walk_descends_into_graph_and_proto_variants() {
    let mut reached = Vec::new();
    for stmt in every_fixture() {
        for node in stmt.descendants() {
            let name = match node {
                Node::Scan(Scan::GraphPattern(_)) => "Scan::GraphPattern",
                Node::Scan(Scan::GraphNode(_)) => "Scan::GraphNode",
                Node::Scan(Scan::GraphEdge(_)) => "Scan::GraphEdge",
                Node::Scan(Scan::GraphPath(_)) => "Scan::GraphPath",
                Node::Expr(Expr::MakeProto { .. }) => "Expr::MakeProto",
                Node::Expr(Expr::GetProtoField { .. }) => "Expr::GetProtoField",
                Node::Expr(Expr::GraphGetElementProperty(_)) => "Expr::GraphGetElementProperty",
                Node::Expr(Expr::Parameter { .. }) => "Expr::Parameter",
                _ => continue,
            };
            if !reached.contains(&name) {
                reached.push(name);
            }
        }
    }
    reached.sort_unstable();
    assert_eq!(
        reached,
        [
            "Expr::GetProtoField",
            "Expr::GraphGetElementProperty",
            "Expr::MakeProto",
            "Expr::Parameter",
            "Scan::GraphEdge",
            "Scan::GraphNode",
            "Scan::GraphPath",
            "Scan::GraphPattern",
        ],
        "`Node::kind` is the *`Node`* variant — `Scan` for every scan and `Expr` for every \
         expression — so neither `the_walk_reaches_every_node_kind` nor \
         `descendants_mut_visits_the_same_nodes` can tell which `Scan`/`Expr` variant a \
         fixture builds. These variants exercise the hand-written `GraphLabelExpr` walker \
         as well as generated slots, and `Expr::Parameter` appears only as a graph pattern's \
         `filter_expr`. Each value must sit where the walk descends into it; constructing an \
         unreachable value is not enough"
    );
}

#[test]
fn the_graph_pattern_fixture_is_a_well_formed_tree() {
    let stmt = graph_pattern_fixture();
    assert_eq!(
        validate::validate(&stmt)
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>(),
        Vec::<String>::new(),
        "the rest of `every_fixture` only gives the walkers a shape and is not well-formed, \
         but this fixture's graph scans are the ones `collect_introductions` registers columns \
         for, so it is held to the validator's bar. Two analyzer facts make it well-formed: a \
         quantified path mints its own `$head` and `$tail` (`resolve_graph_path_subset`), and \
         its edge's property is one its element table defines. Its column lists are \
         walker scaffolding rather than analyzer shape: `quantify_graph_names` replaces each \
         element column with its ARRAY, where this fixture exposes both"
    );
}

#[test]
fn the_walk_reaches_every_node_kind() {
    let mut seen: Vec<&str> = Vec::new();
    for stmt in every_fixture() {
        let kinds: Vec<&str> = stmt.descendants().map(Node::kind).collect();
        seen.extend(kinds);
    }
    seen.sort_unstable();
    seen.dedup();
    let mut expected = Node::VARIANTS.to_vec();
    expected.sort_unstable();
    assert_eq!(seen, expected);
}

#[test]
fn visitable_names_the_matching_variant() {
    let stmt = one_of_everything();
    let Statement::Query(query) = &stmt else {
        unreachable!("the fixture is a query statement")
    };
    assert_eq!(stmt.as_node().kind(), "Statement");
    assert_eq!(query.as_node().kind(), "QueryStmt");
    assert_eq!(query.output_columns[0].as_node().kind(), "OutputColumn");
    assert_eq!(query.query.as_node().kind(), "Scan");

    let Scan::With(with) = &query.query else {
        unreachable!("the fixture's root scan is a WithScan")
    };
    assert_eq!(with.entries[0].as_node().kind(), "WithEntry");

    let item = query
        .query
        .descendants()
        .find(|n| n.kind() == "SetOperationItem")
        .expect("the fixture has a SetOperationScan");
    let Node::SetOperationItem(item) = item else {
        unreachable!()
    };
    assert_eq!(item.as_node().kind(), "SetOperationItem");

    let computed = query
        .query
        .descendants()
        .find(|n| n.kind() == "ComputedColumn")
        .expect("the fixture has a ProjectScan");
    let Node::ComputedColumn(computed) = computed else {
        unreachable!()
    };
    assert_eq!(computed.expr.as_node().kind(), "Expr");

    let item = query
        .query
        .descendants()
        .find(|n| n.kind() == "OrderByItem")
        .expect("the fixture has an OrderByScan");
    assert_eq!(item.kind(), "OrderByItem");

    let dml = one_of_every_dml_node();
    let [
        Statement::Insert(insert),
        Statement::Delete(delete),
        Statement::Update(update),
        Statement::Merge(merge),
        Statement::Truncate(truncate),
    ] = &dml[..]
    else {
        unreachable!("the fixture is one each of INSERT, DELETE, UPDATE, MERGE and TRUNCATE TABLE")
    };
    assert_eq!(insert.as_node().kind(), "InsertStmt");
    assert_eq!(delete.as_node().kind(), "DeleteStmt");
    assert_eq!(update.as_node().kind(), "UpdateStmt");
    assert_eq!(merge.as_node().kind(), "MergeStmt");
    assert_eq!(truncate.as_node().kind(), "TruncateStmt");
    assert_eq!(merge.when_clause_list[0].as_node().kind(), "MergeWhen");
    assert_eq!(insert.table_scan.as_node().kind(), "TableScan");
    assert_eq!(insert.source.row_list()[0].as_node().kind(), "InsertRow");
    assert_eq!(
        insert.source.row_list()[0].value_list[0].as_node().kind(),
        "DmlValue"
    );
    assert_eq!(
        delete
            .assert_rows_modified
            .as_ref()
            .expect("the fixture's DELETE has one")
            .as_node()
            .kind(),
        "AssertRowsModified"
    );
    assert_eq!(update.update_item_list[0].as_node().kind(), "UpdateItem");

    assert_eq!(
        delete
            .descendants()
            .filter_map(Node::base_table)
            .map(|t| t.table.name())
            .collect::<Vec<_>>(),
        ["t"]
    );
}

#[test]
fn the_walk_is_pre_order() {
    let scan = Scan::Filter(Box::new(FilterScan {
        input: ScanSpine::new(Scan::SingleRow),
        predicate: Expr::cast(int64(1), Type::Int64),
        column_list: Vec::new(),
    }));
    let seen: Vec<&str> = scan.descendants().map(Node::kind).collect();
    assert_eq!(seen, ["Scan", "Scan", "Expr", "Expr"]);
}

#[test]
fn the_walk_reaches_a_cast_formats_own_expressions() {
    let stmt = cast_with_a_format(string_literal("hex"), Some(string_literal("UTC")));
    assert_eq!(
        stmt.descendants().map(Node::kind).collect::<Vec<_>>(),
        [
            "Statement",
            "QueryStmt",
            "OutputColumn",
            "Scan",
            "Scan",
            "ComputedColumn",
            "Expr",
            "Expr",
            "Expr",
            "Expr",
        ],
        "a `CastFormat` is a flattened node — it mints no `Node` variant of its own, and its \
         format and AT TIME ZONE expressions are pushed as further children of the Cast, so a \
         pass that rewrites or counts expressions reaches them without knowing the struct exists"
    );
}

#[test]
fn yielded_nodes_outlive_the_walk() {
    let stmt = one_of_everything();
    let exprs: Vec<&Expr> = stmt.descendants().filter_map(Node::as_expr).collect();
    assert_eq!(
        exprs.len(),
        22,
        "twelve in the predicate — three of them the `GetProtoField(MakeProto(...))` pair and \
         the literal `MakeProtoField` holds, which is where the walk enters `MakeProtoField` \
         at all — the computed column and the `in_expr` under it, the pivot aggregate/FOR/value \
         expressions, the UNPIVOT label/argument, the analytic call, the limit and the offset"
    );
    assert_eq!(
        exprs
            .iter()
            .filter(|e| matches!(e, Expr::ColumnRef { .. }))
            .count(),
        2
    );
}

#[test]
fn skip_children_prunes_the_subtree() {
    let stmt = one_of_everything();

    let all = stmt.descendants().count();

    let mut walk = stmt.descendants();
    let mut kept = 0;
    while let Some(node) = walk.next() {
        kept += 1;
        if node.kind() == "WithEntry" {
            walk.skip_children();
        }
    }
    assert_eq!(kept, all - 1, "the entry's SingleRow subquery is skipped");

    let mut walk = stmt.descendants();
    assert!(walk.next().is_some());
    walk.skip_children();
    assert!(walk.next().is_none());
}

#[test]
fn the_walk_survives_a_deep_chain() {
    let scan = deep_chain(DEEP);
    assert_eq!(scan.descendants().count(), 2 * DEEP + 1);
    let walk: Descendants<'_> = Node::Scan(&scan).descendants();
    assert_eq!(walk.filter_map(Node::as_scan).count(), 2 * DEEP + 1);
}

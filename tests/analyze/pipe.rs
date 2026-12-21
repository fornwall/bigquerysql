use super::{analyzed, assert_outcomes_against, catalog, resolved};
use crate::sink::Sink;
use bigquerysql::analyze;

#[test]
fn pipe_call_written_arguments_cannot_resolve_input_columns() {
    use bigquerysql::{
        Column, SimpleCatalog, SimpleTable, Type,
        catalog::{
            SimpleTableValuedFunction, TableValuedFunctionArgument, TableValuedFunctionOutput,
            TableValuedFunctionResult, TableValuedFunctionSignature,
        },
    };
    let out = || vec![Column::new("out", Type::Int64)];
    let catalog = SimpleCatalog::new()
        .with_table(SimpleTable::new("t", vec![Column::new("x", Type::Int64)]))
        .with_table_valued_function(SimpleTableValuedFunction::new(
            ["relation_and_scalar"],
            vec![TableValuedFunctionSignature {
                arguments: vec![
                    TableValuedFunctionArgument::any_relation(),
                    TableValuedFunctionArgument::positional(Type::Int64),
                ],
                result: TableValuedFunctionResult::RelationWithSchema(out()),
            }],
            TableValuedFunctionOutput::Fixed(out()),
        ));
    assert_outcomes_against(
        &catalog,
        &[(
            "FROM t |> CALL relation_and_scalar(x)",
            "Unrecognized name: x at [1:36]",
        )],
    );
}

#[test]
fn pipe_window_appends_analytic_columns_to_the_input_table() {
    assert_eq!(
        resolved("FROM t |> WINDOW SUM(x) OVER (ORDER BY label) AS running").trim_end(),
        resolved("FROM t |> EXTEND SUM(x) OVER (ORDER BY label) AS running").trim_end(),
        "pipe WINDOW is a strict subset of pipe EXTEND",
    );
}

#[test]
fn pipe_window_warns_once_of_its_deprecation_at_the_operator() {
    let sql = "select 1 x\n|> window sum(x) OVER (), count(*) OVER () AS c\n";
    let raised = analyze(sql, &catalog())
        .unwrap_or_else(|e| panic!("`{sql}` should resolve: {e}"))
        .deprecation_warnings()
        .to_vec();
    let [warning] = raised.as_slice() else {
        panic!("one warning per pipe WINDOW operator: {raised:?}");
    };
    assert_eq!(warning.kind(), bigquerysql::DeprecationKind::PipeWindow);
    assert_eq!(
        warning.caret_string(sql),
        concat!(
            "The pipe WINDOW operator is deprecated; Use EXTEND instead at [2:1]\n",
            "|> window sum(x) OVER (), count(*) OVER () AS c\n",
            "^",
        ),
    );
}

#[test]
fn pipe_aggregate_resolves_group_aliases_ordering_and_rollup() {
    let actual = [
        resolved("FROM t |> AGGREGATE COUNT(*) AS c GROUP BY MOD(x, 2) AS parity"),
        resolved("FROM t |> AGGREGATE COUNT(*) AS c GROUP AND ORDER BY label"),
        resolved("FROM t |> AGGREGATE COUNT(*) AS c DESC GROUP BY label ASC"),
        resolved("FROM t |> AGGREGATE COUNT(*) AS c GROUP BY ROLLUP(label)"),
    ];
    assert_eq!(
        actual.map(|tree| tree.trim_end().to_owned()),
        [
            "\
QueryStmt
  output_columns:
    parity := $groupby.parity#4 [INT64]
    c := $aggregate.c#3 [INT64]
  AggregateScan [$groupby.parity#4, $aggregate.c#3]
    group_by: parity#4 := mod(ColumnRef(t.x#1) [INT64], Literal(Int64(2)) [INT64]) [INT64]
    aggregate: c#3 := $count_star() [INT64]
    TableScan(t) [t.x#1] column_index_list=[0]",
            "\
QueryStmt
  output_columns:
    label := $groupby.label#4 [STRING]
    c := $aggregate.c#3 [INT64]
  OrderByScan [$groupby.label#4, $aggregate.c#3]
    order_by: ColumnRef($groupby.label#4) [STRING] ASC
    AggregateScan [$groupby.label#4, $aggregate.c#3]
      group_by: label#4 := ColumnRef(t.label#2) [STRING]
      aggregate: c#3 := $count_star() [INT64]
      TableScan(t) [t.label#2] column_index_list=[1]",
            "\
QueryStmt
  output_columns:
    label := $groupby.label#4 [STRING]
    c := $aggregate.c#3 [INT64]
  OrderByScan [$groupby.label#4, $aggregate.c#3]
    order_by: ColumnRef($groupby.label#4) [STRING] ASC
    order_by: ColumnRef($aggregate.c#3) [INT64] DESC
    AggregateScan [$groupby.label#4, $aggregate.c#3]
      group_by: label#4 := ColumnRef(t.label#2) [STRING]
      aggregate: c#3 := $count_star() [INT64]
      TableScan(t) [t.label#2] column_index_list=[1]",
            "\
QueryStmt
  output_columns:
    label := $groupby.label#4 [STRING]
    c := $aggregate.c#3 [INT64]
  AggregateScan [$groupby.label#4, $aggregate.c#3]
    group_by: label#4 := ColumnRef(t.label#2) [STRING]
    aggregate: c#3 := $count_star() [INT64]
    grouping sets: ROLLUP (($groupby.label#4))
    TableScan(t) [t.label#2] column_index_list=[1]",
        ]
    );
}

#[test]
fn a_deep_pipe_chain_survives_a_small_stack() {
    const CYCLE: &str =
        " |> WHERE true |> SELECT COUNT(*) OVER () AS x |> ORDER BY 1 |> LIMIT 9 |> DISTINCT";
    const CYCLES: usize = 2_000;
    const SCANS_PER_CYCLE: usize = 6;
    const STACK: usize = 128 * 1024;

    let sql = format!("SELECT 1 AS x FROM t{}", CYCLE.repeat(CYCLES));
    let stmt = analyze(&sql, &catalog())
        .expect("a deep pipe chain analyzes")
        .into_statement();
    let links = CYCLES * SCANS_PER_CYCLE;

    std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(move || {
            let copy = stmt.clone();
            assert!(copy == stmt, "a clone of a deep pipe chain differs from it");
            let mut sink = Sink(0);
            std::fmt::write(&mut sink, format_args!("{stmt:?}")).expect("Debug renders");
            assert!(
                sink.0 > links * 20,
                "the rendering is truncated: {} bytes for {links} scans",
                sink.0
            );
            drop(copy);
            drop(stmt);
        })
        .expect("spawn")
        .join()
        .expect("each single-input scan in a pipe chain must be a spine, not a box");
}

#[test]
fn a_deep_pipe_set_operation_chain_survives_a_small_stack() {
    let depth = 2_000;
    let mut sql = String::from("SELECT 1");
    for _ in 0..depth {
        sql.push_str(" |> UNION ALL (SELECT 1)");
    }
    let statement = analyzed(&sql);
    // Each pipe operator resolves to one nested set-operation scan.
    assert_eq!(
        statement.debug_string().matches("SetOperationScan").count(),
        depth,
    );

    std::thread::Builder::new()
        .stack_size(128 * 1024)
        .spawn(move || {
            let copy = statement.clone();
            assert!(statement == copy, "the clone differs");
            let rendering = format!("{statement:?}");
            assert!(
                rendering.len() > depth * 50,
                "truncated: {} bytes for {depth} levels",
                rendering.len()
            );
            drop(copy);
            drop(statement);
        })
        .expect("spawn")
        .join()
        .expect("a deep pipe set-operation statement overflowed the stack");
}

#[test]
fn pipe_with_registers_ctes_for_the_suffix_without_exposing_its_input() {
    let dump = resolved(
        "SELECT 1 AS key |> WITH t AS (SELECT 1 AS key, 'v' AS value) \
         |> JOIN t USING (key)",
    );
    assert!(dump.contains("WithScan"), "{dump}");
    assert!(dump.contains("WithRefScan"), "{dump}");
    assert!(dump.contains("JoinScan(INNER)"), "{dump}");
    // The WITH wraps the complete pipe suffix.
    assert!(
        dump.find("WithScan") < dump.find("JoinScan(INNER)"),
        "{dump}"
    );

    let nested = resolved(
        "SELECT 1 AS input |> WITH t1 AS (SELECT 2 AS x) \
         |> WITH t2 AS (SELECT x + 1 AS y FROM t1) |> CROSS JOIN t2",
    );
    assert_eq!(nested.matches("WithScan").count(), 2, "{nested}");
    assert!(nested.contains("WithRefScan(t1)"), "{nested}");
    assert!(nested.contains("WithRefScan(t2)"), "{nested}");
}

#[test]
fn a_recursive_pipe_union_resolves_its_seed_first() {
    use bigquerysql::resolved::{Scan, visit::Node};

    for sql in [
        "WITH RECURSIVE t AS (SELECT 1 AS n |> UNION ALL (SELECT n + 1 AS n FROM t WHERE n < 3)) SELECT * FROM t",
        "WITH RECURSIVE t AS (SELECT 1 AS n |> UNION ALL (SELECT 2 AS n) |> UNION ALL (SELECT n + 1 AS n FROM t WHERE n < 3)) SELECT * FROM t",
        "WITH RECURSIVE t AS (SELECT 1 AS n UNION ALL SELECT 2 AS n |> UNION ALL (SELECT n + 1 AS n FROM t WHERE n < 3)) SELECT * FROM t",
        "WITH RECURSIVE t AS (SELECT 1 AS n |> ORDER BY n |> LIMIT 1 |> UNION ALL (SELECT n + 1 AS n FROM t WHERE n < 3)) SELECT * FROM t",
    ] {
        let stmt = analyzed(sql);
        let recursive = Node::Statement(&stmt)
            .descendants()
            .find_map(|node| match node.as_scan() {
                Some(Scan::Recursive(scan)) => Some(scan),
                _ => None,
            })
            .expect("the final pipe UNION resolves as a recursive scan");
        assert_eq!(recursive.column_list.len(), 1);
        assert_eq!(recursive.column_list[0].name.as_ref(), "n");
        assert_eq!(recursive.non_recursive_term.output_column_list.len(), 1);
        assert_eq!(recursive.recursive_term.output_column_list.len(), 1);
    }
}

#[test]
fn recursive_pipe_name_matching_reorders_to_the_seed_schema() {
    use bigquerysql::resolved::{NodeSource, Scan, visit::Node};

    for modifier in ["BY NAME", "STRICT CORRESPONDING"] {
        let sql = format!(
            "WITH RECURSIVE t AS (SELECT 1 AS n, 'seed' AS label |> UNION ALL {modifier} (SELECT CONCAT(label, '!') AS label, n + 1 AS n FROM t WHERE n < 3)) SELECT * FROM t ORDER BY n"
        );
        let stmt = analyzed(&sql);
        let recursive = Node::Statement(&stmt)
            .descendants()
            .find_map(|node| match node.as_scan() {
                Some(Scan::Recursive(scan)) => Some(scan),
                _ => None,
            })
            .expect("a recursive scan");
        let Scan::Project(reordered) = &*recursive.recursive_term.scan else {
            panic!("name matching must project the recursive columns into the seed's order")
        };
        assert_eq!(
            reordered.node_source,
            Some(NodeSource::SetOperationCorresponding)
        );
        assert_eq!(
            recursive
                .recursive_term
                .output_column_list
                .iter()
                .map(|column| column.name.as_ref())
                .collect::<Vec<_>>(),
            ["n", "label"]
        );
        for (seed, term) in recursive
            .column_list
            .iter()
            .zip(&recursive.recursive_term.output_column_list)
        {
            assert_eq!(seed.ty, term.ty);
        }
    }
}

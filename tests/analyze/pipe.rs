use super::{
    ACCEPTED_OUTRIGHT, analyzed, assert_replies_against, assert_service_replies,
    assert_unsupported, assert_upstream_replies, catalog, err, resolved,
};
use crate::sink::Sink;
use bigquerysql::{AnalysisKind, Error, analyze};

#[test]
fn a_standalone_subpipeline_is_unsupported() {
    assert_unsupported(&["|> WHERE true"]);
}

#[test]
fn pipe_call_passes_the_input_as_a_relation_argument() {
    assert_eq!(
        resolved("FROM t |> CALL pipe_relation() AS result |> SELECT result.found").trim_end(),
        "\
QueryStmt
  output_columns:
    found := pipe_relation.found#3 [BOOL]
  ProjectScan [pipe_relation.found#3]
    TvfScan(pipe_relation AS result) [pipe_relation.found#3] column_index_list=[0]
      argument: relation [t.x#1, t.label#2]
        TableScan(t) [t.x#1, t.label#2] column_index_list=[0, 1]",
    );

    assert_upstream_replies(&[(
        "FROM t |> CALL pipe_relation(INPUT TABLE)",
        "ERROR: INPUT TABLE arguments are not supported [at 1:30]",
    )]);
}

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
    assert_replies_against(
        &catalog,
        &[(
            "FROM t |> CALL relation_and_scalar(x)",
            "ERROR: Unrecognized name: x [at 1:36]",
        )],
        Error::upstream_string,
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
            "The pipe WINDOW operator is deprecated; Use EXTEND instead [at 2:1]\n",
            "|> window sum(x) OVER (), count(*) OVER () AS c\n",
            "^",
        ),
    );
}

#[test]
fn pipe_window_items_need_a_window_function_and_no_aggregate() {
    assert_upstream_replies(&[
        (
            "FROM t |> WINDOW x",
            "ERROR: Pipe WINDOW expression must include a window function call (with an OVER \
                 clause) [at 1:18]",
        ),
        (
            "FROM t |> WINDOW (SELECT x)",
            "ERROR: Pipe WINDOW expression must include a window function call (with an OVER \
                 clause) [at 1:18]",
        ),
        (
            "FROM t |> WINDOW COUNT(*) OVER () AS c, x AS k",
            "ERROR: Pipe WINDOW expression must include a window function call (with an OVER \
                 clause) [at 1:41]",
        ),
        (
            "FROM t |> WINDOW SUM(x)",
            "ERROR: Aggregate function SUM not allowed in pipe WINDOW [at 1:18]",
        ),
        (
            "FROM t |> WINDOW COUNT(*) OVER () + 1 + SUM(x)",
            "ERROR: Aggregate function SUM not allowed in pipe WINDOW [at 1:41]",
        ),
        (
            "FROM t |> WINDOW SUM(SUM(x)) OVER ()",
            "ERROR: Aggregate function SUM not allowed in pipe WINDOW [at 1:22]",
        ),
        (
            "FROM t |> WINDOW COUNT(*) OVER (ORDER BY 1 + SUM(x))",
            "ERROR: Aggregate function SUM not allowed in Window ORDER BY [at 1:46]",
        ),
    ]);
}

#[test]
fn pipe_aggregate_rejections_match_upstream() {
    assert_upstream_replies(&[
        (
            "FROM t |> AGGREGATE x GROUP BY label",
            "ERROR: Pipe AGGREGATE cannot include non-aggregate expressions [at 1:21]",
        ),
        (
            "FROM t |> AGGREGATE SUM(x) OVER () AS s GROUP BY label",
            "ERROR: Analytic function not allowed in pipe AGGREGATE [at 1:21]",
        ),
        (
            "FROM t |> AGGREGATE",
            "ERROR: Pipe AGGREGATE cannot have both an empty aggregate list and an empty \
                 GROUP BY [at 1:11]",
        ),
        (
            "SELECT STRUCT(1 AS a) AS s |> AGGREGATE COUNT(*) GROUP AND ORDER BY s",
            "ERROR: ORDER BY does not support expressions of type STRUCT<a INT64> [at 1:69]",
        ),
        (
            "SELECT 1 AS x |> AGGREGATE ANY_VALUE(STRUCT(x AS a)) AS s ASC",
            "ERROR: ORDER BY does not support expressions of type STRUCT<a INT64> [at 1:28]",
        ),
    ]);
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

// BigQuery leaves each feature disabled, so the upstream gate error answers.
#[test]
fn pipe_operators_bigquery_lacks_are_refused() {
    assert_upstream_replies(&[
        (
            "FROM t |> ASSERT x > 0",
            "ERROR: Pipe ASSERT not supported [at 1:8]",
        ),
        (
            "FROM t |> DESCRIBE",
            "ERROR: Pipe DESCRIBE not supported [at 1:8]",
        ),
        (
            "FROM t |> STATIC_DESCRIBE",
            "ERROR: Pipe STATIC_DESCRIBE not supported [at 1:8]",
        ),
        ("FROM t |> LOG", "ERROR: Pipe LOG not supported [at 1:8]"),
        (
            "FROM t |> IF x > 0 THEN (|> WHERE true)",
            "ERROR: Pipe IF not supported [at 1:8]",
        ),
        (
            "FROM t |> FORK (|> WHERE x > 0)",
            "ERROR: Pipe FORK not supported [at 1:8]",
        ),
        (
            "FROM t |> TEE (|> WHERE x > 0)",
            "ERROR: Pipe TEE not supported [at 1:8]",
        ),
        (
            "FROM t |> FINISH",
            "ERROR: Pipe FINISH not supported [at 1:8]",
        ),
        (
            "FROM t |> EXPORT DATA OPTIONS(uri='gs://x/y', format='CSV')",
            "ERROR: Pipe EXPORT DATA not supported [at 1:8]",
        ),
        (
            "FROM t |> CREATE TABLE t2",
            "ERROR: Pipe CREATE TABLE not supported [at 1:8]",
        ),
        (
            "FROM t |> INSERT INTO t2",
            "ERROR: Pipe INSERT not supported [at 1:8]",
        ),
        (
            "FROM t |> RECURSIVE UNION ALL (|> WHERE x < 5)",
            "ERROR: Pipe RECURSIVE UNION is not supported [at 1:8]",
        ),
        (
            "FROM t |> AGGREGATE WITH DIFFERENTIAL_PRIVACY COUNT(*) GROUP BY x",
            "ERROR: AGGREGATE WITH DIFFERENTIAL_PRIVACY is not supported [at 1:21]",
        ),
    ]);
}

// No feature enables a modifier other than DIFFERENTIAL_PRIVACY.
#[test]
fn pipe_aggregate_with_anonymization_is_always_refused() {
    let sql = "FROM t |> AGGREGATE WITH ANONYMIZATION COUNT(*)";
    assert_upstream_replies(&[(
        sql,
        "ERROR: AGGREGATE WITH ANONYMIZATION is not supported [at 1:21]",
    )]);
    assert_eq!(
        err(sql).analysis_kind(),
        Some(AnalysisKind::FeatureNotEnabled)
    );
}

#[test]
fn pipe_drop_rename_and_set_refuse_the_names_upstream_refuses() {
    assert_upstream_replies(&[
        (
            "FROM t |> DROP nope",
            "ERROR: Column name in pipe DROP not found in input table: nope [at 1:16]",
        ),
        (
            "FROM t |> SET nope = 1",
            "ERROR: Column name in pipe SET not found in input table: nope [at 1:15]",
        ),
        (
            "FROM t |> RENAME nope AS k",
            "ERROR: Column name in pipe RENAME not found in input table: nope [at 1:18]",
        ),
        (
            "FROM t |> DROP x, x",
            "ERROR: Duplicate column name in pipe DROP: x [at 1:19]",
        ),
        (
            "FROM t |> SET x = 1, x = 2",
            "ERROR: Duplicate column name in pipe SET: x [at 1:22]",
        ),
        (
            "FROM t |> RENAME x AS a, x AS b",
            "ERROR: Duplicate column name in pipe RENAME: x [at 1:26]",
        ),
        (
            "FROM t |> DROP x, label",
            "ERROR: Pipe DROP dropped all columns in the input table [at 1:8]",
        ),
        (
            "FROM t |> SELECT SUM(x)",
            "ERROR: Aggregate function SUM not allowed in pipe SELECT [at 1:18]",
        ),
        (
            "FROM t |> EXTEND SUM(x) AS s",
            "ERROR: Aggregate function SUM not allowed in pipe EXTEND [at 1:18]",
        ),
        (
            "FROM t |> WHERE SUM(x) > 0",
            "ERROR: Aggregate function SUM not allowed in pipe WHERE clause [at 1:17]",
        ),
        (
            "FROM t |> WHERE x",
            "ERROR: WHERE clause should return type BOOL, but returns INT64 [at 1:17]",
        ),
        (
            "FROM t |> SELECT WITH ANONYMIZATION x",
            "ERROR: Pipe SELECT does not support SELECT WITH [at 1:18]",
        ),
    ]);
}

#[test]
fn a_pipe_set_column_must_name_one_column_of_the_input_table() {
    // pipe SET and pipe RENAME name the matching *column*, not the identifier as written; pipe DROP
    // does not
    assert_upstream_replies(&[
        (
            "FROM t AS a CROSS JOIN t AS b |> SET x = 5",
            "ERROR: Column name in pipe SET exists more than once in input table: x [at 1:38]",
        ),
        (
            "FROM t AS a CROSS JOIN t AS b |> RENAME x AS k",
            "ERROR: Column name in pipe RENAME exists more than once in input table: x [at 1:41]",
        ),
    ]);
}

#[test]
fn an_ungrouped_reference_under_pipe_aggregate_is_spelled_not_aggregated() {
    // `not aggregated` replaces the default wording under a pipe AGGREGATE and nowhere else.
    assert_service_replies(&[(
        "FROM UNNEST([STRUCT(1 AS x, 'a' AS label)]) AS t \
         |> AGGREGATE IF(SUM(x) > 0, t, t) GROUP BY label",
        "AGGREGATE list expression references table alias t which is not aggregated at [1:78]",
    )]);
    assert_upstream_replies(&[
        (
            "SELECT 1 x, 2 y, 3 z |> AGGREGATE sum(x)+y GROUP BY z",
            "ERROR: AGGREGATE list expression references column y which is not aggregated \
                 [at 1:42]",
        ),
        (
            "SELECT x, label FROM t GROUP BY x",
            "ERROR: SELECT list expression references column label which is neither grouped nor \
                 aggregated [at 1:11]",
        ),
    ]);
}

#[test]
fn a_pipe_target_naming_a_table_alias_is_refused() {
    assert_upstream_replies(&[
        (
            "FROM t AS kv |> DROP kv",
            "ERROR: Name in pipe DROP is a table alias; DROP can only drop columns: kv [at 1:22]",
        ),
        (
            "FROM t AS kv |> RENAME kv AS xxx",
            "ERROR: Name in pipe RENAME is a table alias; RENAME can only rename columns: kv \
                 [at 1:24]",
        ),
        (
            "FROM t AS kv |> SET kv = 5",
            "ERROR: Name in pipe SET is a table alias; SET can only update columns: kv [at 1:21]",
        ),
    ]);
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

// The pipe form names branch 0 `pipe input table` and branch n `pipe argument query n`, and
// accepts every column-match and propagation modifier the standard form has.
#[test]
fn a_pipe_set_operation_names_its_input_and_arguments() {
    assert_service_replies(&[
        (
            "FROM (SELECT 1 AS x, 2 AS y) |> UNION ALL (SELECT 1)",
            "Queries in UNION ALL have mismatched column count; pipe input table has 2 columns, \
                 pipe argument query 1 has 1 column at [1:44]",
        ),
        (
            "SELECT 1 AS a |> UNION ALL BY NAME (SELECT 2 AS b)",
            "BY NAME requires all input queries to have identical column names, but pipe input \
                 table has [a] and pipe argument query 1 has [b] at [1:18]",
        ),
        (
            "FROM (SELECT 1 AS x) |> UNION ALL (SELECT 'a')",
            "Column 1 in UNION ALL has incompatible types: INT64, STRING at [1:36]",
        ),
        (
            "FROM (SELECT 1 AS x, 2 AS y) |> EXCEPT ALL (SELECT 1, 2)",
            "EXCEPT ALL is not supported. Only EXCEPT DISTINCT is supported.",
        ),
        (
            "FROM (SELECT 1 AS x, 2 AS y) |> INTERSECT ALL (SELECT 1, 2)",
            "INTERSECT ALL is not supported. Only INTERSECT DISTINCT is supported.",
        ),
        (
            "FROM (SELECT 1 AS x) |> UNION ALL TABLE sq_scratch.sweep",
            "TABLE statements are not supported at [1:35]",
        ),
        (
            "FROM (SELECT 1 AS x, 2 AS y) |> UNION ALL CORRESPONDING (SELECT 1 AS x, 2 AS y)",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "FROM (SELECT 1 AS x, 2 AS y) |> UNION ALL CORRESPONDING BY (x) \
             (SELECT 1 AS x, 2 AS y)",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "FROM (SELECT 1 AS x, 2 AS y) |> FULL UNION ALL BY NAME (SELECT 1 AS x, 3 AS z)",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "FROM (SELECT 1 AS x, 2 AS y) |> LEFT UNION ALL BY NAME (SELECT 1 AS x, 3 AS z)",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "FROM (SELECT 1 AS x) |> UNION DISTINCT BY NAME ON (x) (SELECT 1 AS x)",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "FROM (SELECT 1 AS x) |> UNION ALL (SELECT 1 AS x), (SELECT 2 AS y)",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "FROM (SELECT AS STRUCT 1 a, 2 b) |> UNION ALL (SELECT AS STRUCT 3 c, 4 d)",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "FROM (SELECT 1 AS x) |> UNION ALL (SELECT 2 AS y) |> UNION ALL (SELECT 3 AS z)",
            ACCEPTED_OUTRIGHT,
        ),
    ]);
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

    assert_upstream_replies(&[(
        "SELECT 1 AS x |> WITH t AS (SELECT x) |> SELECT x",
        "ERROR: Unrecognized name: x [at 1:36]",
    )]);
}

#[test]
fn a_recursive_pipe_query_must_end_in_a_union() {
    assert_service_replies(&[(
        "WITH RECURSIVE t AS (SELECT 1 AS n |> INTERSECT ALL \
         (SELECT n + 1 FROM t WHERE n < 3)) SELECT * FROM t",
        "Recursive query does not have the form <non-recursive-term> UNION [ALL|DISTINCT] \
         <recursive-term> or the pipe form <non-recursive-term> |> UNION [ALL|DISTINCT] \
         <recursive-term> at [1:21]",
    )]);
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

// The resolver's refusal precedes BigQuery's nested WITH restriction.
#[test]
fn recursive_pipe_seed_with_names_expire_before_the_recursive_term() {
    assert_service_replies(&[(
        "WITH RECURSIVE t AS (SELECT 1 AS n |> WITH seed AS (SELECT 2 AS n) |> UNION ALL BY NAME (SELECT t.n + seed.n AS n FROM t, seed WHERE t.n < 3)) SELECT * FROM t",
        "Table not found: seed at [1:123]",
    )]);
}

// TOP_LEVEL_TABLE_STATEMENTS is off for BigQuery, so this is a positioned refusal.
#[test]
fn a_table_statement_is_refused_at_its_position() {
    assert_service_replies(&[
        (
            "TABLE sq_scratch.sweep",
            "TABLE statements are not supported at [1:1]",
        ),
        (
            "SELECT * FROM (TABLE sq_scratch.sweep)",
            "TABLE statements are not supported at [1:16]",
        ),
        (
            "FROM (SELECT 1 AS x) |> UNION ALL (TABLE sq_scratch.sweep)",
            "TABLE statements are not supported at [1:36]",
        ),
        (
            "SELECT 1 UNION ALL (TABLE sq_scratch.sweep)",
            "TABLE statements are not supported at [1:21]",
        ),
    ]);
}

#[test]
fn wide_pipe_drop_rename_and_set_lists_resolve_in_linear_time() {
    let list = |count: usize, item: &dyn Fn(usize) -> String| {
        (0..count).map(item).collect::<Vec<_>>().join(", ")
    };
    let operators: [(&str, &dyn Fn(usize) -> String); 3] = [
        ("DROP", &|i| format!("c{i}")),
        ("RENAME", &|i| format!("c{i} AS r{i}")),
        ("SET", &|i| format!("c{i} = 1")),
    ];
    for (operator, item) in operators {
        super::assert_analysis_grows_linearly(operator, 4_000, |width| {
            format!(
                "SELECT {} |> {operator} {}",
                list(width, &|i| format!("{i} AS c{i}")),
                list(width / 2, item)
            )
        });
    }
}

use super::support::{
    analyzed, assert_service_replies_with_evidence, catalog, graph_table, outer_linear,
    rejected_against,
};
use bigquerysql::analyze;
use bigquerysql::resolved as r;

fn inner_linear(statement: &r::Statement) -> &r::GraphLinearScan {
    let outer = outer_linear(statement);
    assert_eq!(outer.scan_list.len(), 1);
    let r::Scan::GraphLinear(inner) = &outer.scan_list[0] else {
        panic!("the operation block contains one inner graph linear scan");
    };
    inner
}

#[test]
fn scalar_return_builds_the_two_linear_levels_and_forces_a_graph_table_column() {
    let statement = analyzed("GRAPH g RETURN 1 AS x");
    assert_eq!(
        statement.debug_string(),
        "\
QueryStmt
  output_columns:
    x := $graph_table.x#1 [INT64]
  GraphTableScan(g) [$graph_table.x#1]
    GraphLinearScan [$graph_table.x#1]
      GraphLinearScan [$graph_table.x#1]
        ProjectScan [$graph_table.x#1]
          x#1 := Literal(Int64(1)) [INT64]
          SingleRowScan
"
    );
    let table = graph_table(&statement);
    assert_eq!(table.property_graph.full_name(), "g");
    assert!(table.shape_expr_list.is_empty());
    assert_eq!(table.column_list.len(), 1);
    assert_eq!(table.column_list[0].table_name.as_ref(), "$graph_table");
    assert_eq!(table.column_list[0].name.as_ref(), "x");

    let inner = inner_linear(&statement);
    assert_eq!(inner.scan_list.len(), 1);
    let r::Scan::Project(project) = &inner.scan_list[0] else {
        panic!("RETURN resolves to a projection");
    };
    assert!(matches!(&*project.input, r::Scan::SingleRow));
    assert_eq!(project.exprs.len(), 1);
    assert!(matches!(
        project.exprs[0].expr,
        r::Expr::Literal {
            value: r::Value::Int64(1),
            ..
        }
    ));
}

#[test]
fn let_filter_and_return_are_linked_by_graph_reference_scans() {
    let statement = analyzed("GRAPH g LET x = 1 FILTER WHERE x > 0 RETURN x + 1 AS y");
    let table = graph_table(&statement);
    let inner = inner_linear(&statement);
    assert_eq!(inner.scan_list.len(), 3);

    let r::Scan::Project(let_scan) = &inner.scan_list[0] else {
        panic!("LET resolves to ProjectScan");
    };
    assert!(matches!(&*let_scan.input, r::Scan::SingleRow));
    let r::Scan::Filter(filter_scan) = &inner.scan_list[1] else {
        panic!("FILTER resolves to FilterScan");
    };
    assert!(matches!(&*filter_scan.input, r::Scan::GraphRef(_)));
    let r::Scan::Project(return_scan) = &inner.scan_list[2] else {
        panic!("RETURN resolves to ProjectScan");
    };
    assert!(matches!(&*return_scan.input, r::Scan::GraphRef(_)));
    assert_eq!(table.column_list[0].name.as_ref(), "y");
}

#[test]
fn graph_table_is_a_regular_from_operand_after_linear_resolution() {
    let statement = analyzed("SELECT x FROM GRAPH_TABLE(g RETURN 1 AS x)");
    let dump = statement.debug_string();
    assert!(dump.contains("GraphTableScan(g) [$graph_table.x#"));
    assert!(dump.contains("GraphLinearScan [$graph_table.x#"));
}

#[test]
fn return_ordering_and_page_suffixes_stack_inside_one_operator() {
    let statement = analyzed("GRAPH g RETURN 2 AS x ORDER BY x DESC OFFSET 0 LIMIT 1");
    let r::Scan::LimitOffset(limit) = &inner_linear(&statement).scan_list[0] else {
        panic!("RETURN's page clause wraps the operator");
    };
    assert!(matches!(
        limit.limit,
        r::Expr::Literal {
            value: r::Value::Int64(1),
            ..
        }
    ));
    assert!(matches!(
        limit.offset,
        Some(r::Expr::Literal {
            value: r::Value::Int64(0),
            ..
        })
    ));
    let r::Scan::OrderBy(order) = &*limit.input else {
        panic!("ORDER BY sits below the page clause");
    };
    assert!(order.items[0].is_descending);
    assert!(matches!(&*order.input, r::Scan::Project(_)));
}

#[test]
fn filter_type_checking_uses_upstreams_where_clause_wording() {
    let error = analyze("GRAPH g FILTER 1 RETURN 1 AS x", &catalog())
        .expect_err("an INT64 predicate is not a filter");
    assert_eq!(
        error.upstream_string(),
        "ERROR: WHERE clause should return type BOOL, but returns INT64 [at 1:16]"
    );
}

#[test]
fn a_return_operator_publishes_its_columns_through_the_graph_table_producer() {
    for (sql, columns, present, absent) in [
        ("GRAPH g LET n = 1 RETURN *", &["n"][..], &[][..], &[][..]),
        (
            "GRAPH g MATCH (n) RETURN COUNT(*) AS count",
            &["count"],
            &["AggregateScan", "$graph_table.count"],
            &["$aggregate.count"],
        ),
        (
            "GRAPH g LET k = 1 RETURN k AS key, COUNT(*) AS count GROUP BY k",
            &["k", "count"],
            &["AggregateScan", "group_by:"],
            &[],
        ),
        (
            "GRAPH g LET k = 1 RETURN k AS key, COUNT(*) AS count GROUP BY ALL",
            &["key", "count"],
            &["AggregateScan", "group_by: key#"],
            &[],
        ),
        (
            "GRAPH g LET k = 1 RETURN DISTINCT k",
            &["k"],
            &["AggregateScan"],
            &["$distinct"],
        ),
        (
            "GRAPH g LET k = 1 RETURN DISTINCT *",
            &["k"],
            &["AggregateScan"],
            &[],
        ),
        (
            "GRAPH g LET k = 1 RETURN *, 2 AS two",
            &["k", "two"],
            &[],
            &[],
        ),
        (
            "GRAPH g LET k = 2 RETURN 1 AS one ORDER BY k",
            &["one"],
            &["OrderByScan"],
            &[],
        ),
    ] {
        let statement = analyzed(sql);
        let table = graph_table(&statement);
        assert_eq!(
            table
                .column_list
                .iter()
                .map(|column| column.name.as_ref())
                .collect::<Vec<_>>(),
            columns,
            "{sql}"
        );
        assert!(
            table
                .column_list
                .iter()
                .all(|column| column.table_name.as_ref() == "$graph_table"),
            "{sql}"
        );
        let dump = statement.debug_string();
        for needle in present {
            assert!(dump.contains(needle), "{sql} lacks {needle}:\n{dump}");
        }
        for needle in absent {
            assert!(!dump.contains(needle), "{sql} carries {needle}:\n{dump}");
        }
    }
}

#[test]
fn semantic_graph_input_does_not_make_an_ordinary_fromless_star_valid() {
    let error =
        analyze("SELECT *", &catalog()).expect_err("ordinary SELECT still has no semantic input");
    assert_eq!(error.message(), "SELECT * must have a FROM clause");
}

#[test]
fn valid_graph_scalar_analytics_remain_unported_after_semantic_validation() {
    assert_service_replies_with_evidence(
        &[
            (
                "GRAPH g LET x = ROW_NUMBER() OVER () RETURN x",
                "unsupported: analytic expression resolution in GQL LET",
            ),
            (
                "GRAPH g LET x = ROW_NUMBER() RETURN x",
                "Analytic function ROW_NUMBER cannot be called without an OVER clause at [1:17]",
            ),
            (
                "GRAPH g LET k = 1 ORDER BY SUM(k) OVER () RETURN k",
                "unsupported: analytic expression resolution in GQL standalone ORDER BY",
            ),
        ],
        "BigQuery dry runs over sq_scratch.ggraph_20261021_audit on 2026-10-21 accept \
         window calls in LET and reject analytic calls without OVER, and dry runs over \
         sq_scratch.zz_w2ev_g on 2026-10-29 accept one in a standalone ORDER BY; the \
         unimplemented graph analytic scan must preserve argument and modifier validation",
    );
}

#[test]
fn graph_elements_without_a_common_supertype_are_listed_by_debug_string() {
    for sql in [
        "GRAPH g MATCH (a)-[e]->(b) RETURN [a, e] AS x",
        "GRAPH g MATCH (a)-[e]->(b) RETURN [e, a] AS x",
    ] {
        assert_eq!(
            rejected_against(&catalog(), sql).message(),
            "Array elements of types {GRAPH_EDGE(g)<>, GRAPH_NODE(g)<>} do not have a common \
             supertype",
            "real_bigquery lists the edge before the node whichever is written first (dry runs \
             over a two-table property graph in sq_scratch, 2026-10-14), for `{sql}`",
        );
    }
}

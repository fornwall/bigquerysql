use super::support::{analyzed, assert_outcomes, catalog};
use bigquerysql::analyze;
use bigquerysql::resolved as r;

fn sql_project(statement: &r::Statement) -> &r::ProjectScan {
    let r::Statement::Query(query) = statement else {
        panic!("query statement")
    };
    let r::Scan::Project(project) = &query.query else {
        panic!("outer SQL SELECT is a ProjectScan")
    };
    project
}

fn only_subquery_expr(statement: &r::Statement) -> &r::SubqueryExpr {
    let project = sql_project(statement);
    let r::Expr::SubqueryExpr(subquery) = &project.exprs[0].expr else {
        panic!("SELECT item is a SubqueryExpr")
    };
    subquery
}

#[test]
fn value_array_and_in_use_the_existing_subquery_kinds() {
    let value = analyzed("SELECT VALUE { GRAPH g RETURN 1 AS one } AS value");
    let value = only_subquery_expr(&value);
    assert_eq!(value.subquery_type, r::SubqueryType::Scalar);
    assert_eq!(value.ty, bigquerysql::Type::Int64);
    assert!(matches!(&*value.subquery, r::Scan::GraphTable(_)));

    let array = analyzed("SELECT ARRAY { GRAPH g RETURN 1 AS one } AS values");
    let array = only_subquery_expr(&array);
    assert_eq!(array.subquery_type, r::SubqueryType::Array);
    assert_eq!(
        array.ty,
        bigquerysql::Type::Array(std::sync::Arc::new(bigquerysql::Type::Int64))
    );

    let in_query = analyzed("SELECT 1 IN { GRAPH g RETURN 1 AS one } AS found");
    let in_query = only_subquery_expr(&in_query);
    assert_eq!(in_query.subquery_type, r::SubqueryType::In);
    assert!(in_query.in_expr.is_some());
    assert_eq!(in_query.ty, bigquerysql::Type::Bool);

    let exists = analyzed("SELECT EXISTS { GRAPH g RETURN 1 AS one } AS found");
    let exists = only_subquery_expr(&exists);
    assert_eq!(exists.subquery_type, r::SubqueryType::Exists);
    assert_eq!(exists.ty, bigquerysql::Type::Bool);
}

#[test]
fn a_graph_subquery_leaves_the_enclosing_selects_star_expansion_in_place() {
    for sql in [
        "SELECT IF(TRUE, ANY_VALUE(STRUCT(x AS a, 2 AS b)), NULL).*, \
         VALUE { GRAPH g RETURN 1 AS one } AS v FROM UNNEST([1]) AS x",
        "SELECT IF(TRUE, ANY_VALUE(STRUCT(x AS a, 2 AS b)) OVER (), NULL).*, \
         VALUE { GRAPH g RETURN 1 AS one } AS v FROM UNNEST([1]) AS x",
    ] {
        analyzed(sql);
    }
}

#[test]
fn abbreviated_exists_bodies_project_literal_true() {
    for sql in [
        "SELECT EXISTS { GRAPH g (n) } AS found",
        "SELECT EXISTS { GRAPH g MATCH (n) } AS found",
    ] {
        let statement = analyzed(sql);
        let exists = only_subquery_expr(&statement);
        assert_eq!(exists.subquery_type, r::SubqueryType::Exists);
        assert_eq!(exists.ty, bigquerysql::Type::Bool);
        assert!(
            statement.debug_string().contains("literal_true"),
            "abbreviated EXISTS projects its synthetic result:\n{}",
            statement.debug_string()
        );
    }
}

#[test]
fn inherited_graph_context_is_correlated_and_requires_match_first() {
    let statement = analyzed("GRAPH g LET x = 1 RETURN VALUE { MATCH (n) RETURN x AS y } AS value");
    let dump = statement.debug_string();
    assert!(dump.contains("SubqueryExpr"));
    assert!(dump.contains("parameter_list: $graph_table.x#1"), "{dump}");
    assert!(dump.matches("GraphTableScan(g)").count() >= 2, "{dump}");

    let sql = "GRAPH g RETURN VALUE { RETURN 1 AS y } AS value";
    let error =
        analyze(sql, &catalog()).expect_err("a graph-less expression body must begin with MATCH");
    assert_eq!(
        error.message(),
        "Match should be the first operator when the graph reference is omitted"
    );
}

#[test]
fn inline_call_builds_a_lateral_graph_call_with_only_captured_parameters() {
    let statement = analyzed("GRAPH g LET x = 1 CALL (x) { RETURN x + 1 AS y } RETURN y AS result");
    let r::Statement::Query(query) = &statement else {
        panic!("query statement")
    };
    let r::Scan::GraphTable(table) = &query.query else {
        panic!("graph query root")
    };
    let r::Scan::GraphLinear(outer) = &*table.input_scan else {
        panic!("outer graph linear scan")
    };
    let r::Scan::GraphLinear(inner) = &outer.scan_list[0] else {
        panic!("inner graph linear scan")
    };
    let r::Scan::GraphCall(call) = &inner.scan_list[1] else {
        panic!("second operator is GraphCallScan")
    };
    assert_eq!(call.parameter_list.len(), 1);
    assert_eq!(call.parameter_list[0].column.name.as_ref(), "x");
    assert!(!call.parameter_list[0].is_correlated);
    assert!(matches!(&*call.input_scan, r::Scan::GraphRef(_)));
    assert!(matches!(&*call.subquery, r::Scan::GraphTable(_)));
}

#[test]
fn inline_call_can_capture_a_column_correlated_from_enclosing_sql() {
    let statement = analyzed(
        "SELECT VALUE { GRAPH g CALL (outer_x) { RETURN outer_x AS y } RETURN y AS y } AS result \
         FROM (SELECT 1 AS outer_x)",
    );
    let dump = statement.debug_string();
    assert!(dump.contains("parameters: ["), "{dump}");
    assert!(dump.contains("(correlated)"), "{dump}");
    assert!(
        dump.contains("parameter_list: $subquery1.outer_x#1"),
        "{dump}"
    );
}

#[test]
fn inline_call_keeps_a_window_key_naming_a_capture_correlated() {
    let statement = analyzed(
        "GRAPH g LET k = 1 CALL (k) { MATCH (n) RETURN COUNT(*) OVER (PARTITION BY k) AS c } \
         RETURN c",
    );
    let dump = statement.debug_string();
    assert!(
        dump.contains("group PARTITION BY $graph_table.k#1 (correlated)"),
        "{dump}"
    );
}

#[test]
fn an_inline_call_subquery_rejects_invalid_shapes() {
    assert_outcomes(&[
        (
            "GRAPH g CALL { RETURN 1 AS one } RETURN 1 AS result",
            "CALL with a subquery requires a name capture list at [1:14]",
        ),
        (
            "GRAPH g CALL PER () { RETURN 1 AS one } RETURN 1 AS result",
            "CALL PER on a subquery is not supported at [1:21]",
        ),
        (
            "GRAPH g CALL () { GRAPH g RETURN 1 AS one } RETURN 1 AS result",
            "CALL subquery cannot specify a graph reference at [1:25]",
        ),
    ]);
}

use super::upstream;

#[test]
fn an_aliased_query_keeps_distinct_qualified_and_unqualified_star_expansions() {
    let prefix = "(FROM (SELECT AS VALUE STRUCT(1 AS x, 2 AS y)) a JOIN (SELECT 1 AS x) b USING(x)) AS q ORDER BY q.a.y |> SELECT ";
    assert_eq!(
        upstream(&format!("{prefix}*"))
            .lines()
            .take(5)
            .collect::<Vec<_>>(),
        [
            "QueryStmt",
            "+-output_column_list=",
            "| +-$join_left.x#3 AS x [INT64]",
            "| +-$pipe_select.y#5 AS y [INT64]",
            "+-query=",
        ],
    );
    assert_eq!(
        upstream(&format!("{prefix}q.*"))
            .lines()
            .take(6)
            .collect::<Vec<_>>(),
        [
            "QueryStmt",
            "+-output_column_list=",
            "| +-$join_left.x#3 AS x [INT64]",
            "| +-$pipe_select.x#5 AS x [INT64]",
            "| +-$pipe_select.y#6 AS y [INT64]",
            "+-query=",
        ],
    );
}

#[test]
fn aliased_from_query_ordering_retains_pseudo_columns_without_projecting_them() {
    assert_eq!(
        upstream("(FROM PassthroughTableWithPseudoColumn) AS q ORDER BY q._PSEUDO"),
        "\
QueryStmt
+-output_column_list=
| +-PassthroughTableWithPseudoColumn.b#1 AS b [INT64]
+-query=
  +-OrderByScan
    +-column_list=PassthroughTableWithPseudoColumn.[b#1, _PSEUDO#2]
    +-is_ordered=TRUE
    +-input_scan=
    | +-TableScan(column_list=PassthroughTableWithPseudoColumn.[b#1, _PSEUDO#2], table=PassthroughTableWithPseudoColumn, column_index_list=[0, 1])
    +-order_by_item_list=
      +-OrderByItem
        +-column_ref=
          +-ColumnRef(type=INT64, column=PassthroughTableWithPseudoColumn._PSEUDO#2)
",
    );
}

#[test]
fn parenthesized_ordering_projects_computed_keys_above_the_inner_query() {
    assert_eq!(
        upstream("(SELECT Key AS x FROM KeyValue) ORDER BY x + 1"),
        "\
QueryStmt
+-output_column_list=
| +-KeyValue.Key#1 AS x [INT64]
+-query=
  +-OrderByScan
    +-column_list=[KeyValue.Key#1]
    +-is_ordered=TRUE
    +-input_scan=
    | +-ProjectScan
    |   +-column_list=[KeyValue.Key#1, $orderby.$orderbycol1#3]
    |   +-expr_list=
    |   | +-$orderbycol1#3 :=
    |   |   +-FunctionCall(GoogleSQL:$add(INT64, INT64) -> INT64)
    |   |     +-ColumnRef(type=INT64, column=KeyValue.Key#1)
    |   |     +-Literal(type=INT64, value=1)
    |   +-input_scan=
    |     +-ProjectScan
    |       +-column_list=[KeyValue.Key#1]
    |       +-input_scan=
    |         +-TableScan(column_list=[KeyValue.Key#1], table=KeyValue, column_index_list=[0])
    +-order_by_item_list=
      +-OrderByItem
        +-column_ref=
          +-ColumnRef(type=INT64, column=$orderby.$orderbycol1#3)
",
    );
}

#[test]
fn parenthesized_limits_keep_each_ordering_at_its_own_level() {
    assert_eq!(
        upstream("(SELECT Key AS x FROM KeyValue ORDER BY x LIMIT 2) ORDER BY x DESC LIMIT 1"),
        "\
QueryStmt
+-output_column_list=
| +-KeyValue.Key#1 AS x [INT64]
+-query=
  +-LimitOffsetScan
    +-column_list=[KeyValue.Key#1]
    +-is_ordered=TRUE
    +-input_scan=
    | +-OrderByScan
    |   +-column_list=[KeyValue.Key#1]
    |   +-is_ordered=TRUE
    |   +-input_scan=
    |   | +-LimitOffsetScan
    |   |   +-column_list=[KeyValue.Key#1]
    |   |   +-is_ordered=TRUE
    |   |   +-input_scan=
    |   |   | +-OrderByScan
    |   |   |   +-column_list=[KeyValue.Key#1]
    |   |   |   +-is_ordered=TRUE
    |   |   |   +-input_scan=
    |   |   |   | +-TableScan(column_list=[KeyValue.Key#1], table=KeyValue, column_index_list=[0])
    |   |   |   +-order_by_item_list=
    |   |   |     +-OrderByItem
    |   |   |       +-column_ref=
    |   |   |         +-ColumnRef(type=INT64, column=KeyValue.Key#1)
    |   |   +-limit=
    |   |     +-Literal(type=INT64, value=2)
    |   +-order_by_item_list=
    |     +-OrderByItem
    |       +-column_ref=
    |       | +-ColumnRef(type=INT64, column=KeyValue.Key#1)
    |       +-is_descending=TRUE
    +-limit=
      +-Literal(type=INT64, value=1)
",
    );
}

#[test]
fn outer_ordering_keeps_analytic_columns_in_the_order_scan() {
    assert_eq!(
        upstream("(SELECT Key AS x FROM KeyValue) ORDER BY ROW_NUMBER() OVER (ORDER BY x DESC)"),
        "\
QueryStmt
+-output_column_list=
| +-KeyValue.Key#1 AS x [INT64]
+-query=
  +-OrderByScan
    +-column_list=[KeyValue.Key#1, $analytic.$analytic1#3]
    +-is_ordered=TRUE
    +-input_scan=
    | +-AnalyticScan
    |   +-column_list=[KeyValue.Key#1, $analytic.$analytic1#3]
    |   +-input_scan=
    |   | +-ProjectScan
    |   |   +-column_list=[KeyValue.Key#1]
    |   |   +-input_scan=
    |   |     +-TableScan(column_list=[KeyValue.Key#1], table=KeyValue, column_index_list=[0])
    |   +-function_group_list=
    |     +-AnalyticFunctionGroup
    |       +-order_by=
    |       | +-WindowOrdering
    |       |   +-order_by_item_list=
    |       |     +-OrderByItem
    |       |       +-column_ref=
    |       |       | +-ColumnRef(type=INT64, column=KeyValue.Key#1)
    |       |       +-is_descending=TRUE
    |       +-analytic_function_list=
    |         +-$analytic1#3 := AnalyticFunctionCall(GoogleSQL:row_number() -> INT64)
    +-order_by_item_list=
      +-OrderByItem
        +-column_ref=
          +-ColumnRef(type=INT64, column=$analytic.$analytic1#3)
",
    );
}

#[test]
fn aliased_value_table_ordering_uses_the_range_variable_and_retains_the_value_name() {
    assert_eq!(
        upstream("(SELECT AS VALUE STRUCT(1 AS x, 2 AS y)) AS q ORDER BY q.x"),
        "\
QueryStmt
+-output_column_list=
| +-q.$col1#1 AS `$value` [STRUCT<x INT64, y INT64>]
+-is_value_table=TRUE
+-query=
  +-OrderByScan
    +-column_list=[q.$col1#1]
    +-is_ordered=TRUE
    +-input_scan=
    | +-ProjectScan
    |   +-column_list=[q.$col1#1, $orderby.$orderbycol1#2]
    |   +-expr_list=
    |   | +-$orderbycol1#2 :=
    |   |   +-GetStructField
    |   |     +-type=INT64
    |   |     +-expr=
    |   |     | +-ColumnRef(type=STRUCT<x INT64, y INT64>, column=q.$col1#1)
    |   |     +-field_idx=0
    |   +-input_scan=
    |     +-ProjectScan
    |       +-column_list=[q.$col1#1]
    |       +-expr_list=
    |       | +-$col1#1 := Literal(type=STRUCT<x INT64, y INT64>, value={x:1, y:2})
    |       +-input_scan=
    |         +-SingleRowScan
    +-order_by_item_list=
      +-OrderByItem
        +-column_ref=
          +-ColumnRef(type=INT64, column=$orderby.$orderbycol1#2)
",
    );
}

#[test]
fn parentheses_preserve_an_inner_query_range_variable() {
    assert_eq!(
        upstream("((SELECT 1 AS x) AS q) ORDER BY q.x"),
        "\
QueryStmt
+-output_column_list=
| +-q.x#1 AS x [INT64]
+-query=
  +-OrderByScan
    +-column_list=[q.x#1]
    +-is_ordered=TRUE
    +-input_scan=
    | +-ProjectScan
    |   +-column_list=[q.x#1]
    |   +-expr_list=
    |   | +-x#1 := Literal(type=INT64, value=1)
    |   +-input_scan=
    |     +-SingleRowScan
    +-order_by_item_list=
      +-OrderByItem
        +-column_ref=
          +-ColumnRef(type=INT64, column=q.x#1)
",
    );
}

#[test]
fn outer_ordering_computes_correlated_keys_inside_the_array_subquery() {
    assert_eq!(
        upstream(
            "SELECT ARRAY((SELECT x FROM UNNEST([1,2]) x) ORDER BY x + outer_x LIMIT 1) FROM UNNEST([3]) outer_x"
        ),
        "\
QueryStmt
+-output_column_list=
| +-$query.$col1#4 AS `$col1` [ARRAY<INT64>]
+-query=
  +-ProjectScan
    +-column_list=[$query.$col1#4]
    +-expr_list=
    | +-$col1#4 :=
    |   +-SubqueryExpr
    |     +-type=ARRAY<INT64>
    |     +-subquery_type=ARRAY
    |     +-parameter_list=
    |     | +-ColumnRef(type=INT64, column=$array.outer_x#1)
    |     +-subquery=
    |       +-LimitOffsetScan
    |         +-column_list=[$array.x#2]
    |         +-is_ordered=TRUE
    |         +-input_scan=
    |         | +-OrderByScan
    |         |   +-column_list=[$array.x#2]
    |         |   +-is_ordered=TRUE
    |         |   +-input_scan=
    |         |   | +-ProjectScan
    |         |   |   +-column_list=[$array.x#2, $orderby.$orderbycol1#3]
    |         |   |   +-expr_list=
    |         |   |   | +-$orderbycol1#3 :=
    |         |   |   |   +-FunctionCall(GoogleSQL:$add(INT64, INT64) -> INT64)
    |         |   |   |     +-ColumnRef(type=INT64, column=$array.x#2)
    |         |   |   |     +-ColumnRef(type=INT64, column=$array.outer_x#1, is_correlated=TRUE)
    |         |   |   +-input_scan=
    |         |   |     +-ProjectScan
    |         |   |       +-column_list=[$array.x#2]
    |         |   |       +-input_scan=
    |         |   |         +-ArrayScan
    |         |   |           +-column_list=[$array.x#2]
    |         |   |           +-array_expr_list=
    |         |   |           | +-Literal(type=ARRAY<INT64>, value=[1, 2])
    |         |   |           +-element_column_list=[$array.x#2]
    |         |   +-order_by_item_list=
    |         |     +-OrderByItem
    |         |       +-column_ref=
    |         |         +-ColumnRef(type=INT64, column=$orderby.$orderbycol1#3)
    |         +-limit=
    |           +-Literal(type=INT64, value=1)
    +-input_scan=
      +-ArrayScan
        +-column_list=[$array.outer_x#1]
        +-array_expr_list=
        | +-Literal(type=ARRAY<INT64>, value=[3])
        +-element_column_list=[$array.outer_x#1]
",
    );
}

#[test]
fn set_operation_outer_analytics_precede_computed_sort_keys() {
    assert_eq!(
        upstream("SELECT 1 AS x UNION ALL SELECT 2 ORDER BY ROW_NUMBER() OVER (ORDER BY x) + 1"),
        "\
QueryStmt
+-output_column_list=
| +-$union_all.x#3 AS x [INT64]
+-query=
  +-OrderByScan
    +-column_list=[$union_all.x#3, $analytic.$analytic1#4]
    +-is_ordered=TRUE
    +-input_scan=
    | +-ProjectScan
    |   +-column_list=[$union_all.x#3, $analytic.$analytic1#4, $orderby.$orderbycol1#5]
    |   +-expr_list=
    |   | +-$orderbycol1#5 :=
    |   |   +-FunctionCall(GoogleSQL:$add(INT64, INT64) -> INT64)
    |   |     +-ColumnRef(type=INT64, column=$analytic.$analytic1#4)
    |   |     +-Literal(type=INT64, value=1)
    |   +-input_scan=
    |     +-AnalyticScan
    |       +-column_list=[$union_all.x#3, $analytic.$analytic1#4]
    |       +-input_scan=
    |       | +-SetOperationScan
    |       |   +-column_list=[$union_all.x#3]
    |       |   +-op_type=UNION_ALL
    |       |   +-input_item_list=
    |       |     +-SetOperationItem
    |       |     | +-scan=
    |       |     | | +-ProjectScan
    |       |     | |   +-column_list=[$union_all1.x#1]
    |       |     | |   +-expr_list=
    |       |     | |   | +-x#1 := Literal(type=INT64, value=1)
    |       |     | |   +-input_scan=
    |       |     | |     +-SingleRowScan
    |       |     | +-output_column_list=[$union_all1.x#1]
    |       |     +-SetOperationItem
    |       |       +-scan=
    |       |       | +-ProjectScan
    |       |       |   +-column_list=[$union_all2.$col1#2]
    |       |       |   +-expr_list=
    |       |       |   | +-$col1#2 := Literal(type=INT64, value=2)
    |       |       |   +-input_scan=
    |       |       |     +-SingleRowScan
    |       |       +-output_column_list=[$union_all2.$col1#2]
    |       +-function_group_list=
    |         +-AnalyticFunctionGroup
    |           +-order_by=
    |           | +-WindowOrdering
    |           |   +-order_by_item_list=
    |           |     +-OrderByItem
    |           |       +-column_ref=
    |           |         +-ColumnRef(type=INT64, column=$union_all.x#3)
    |           +-analytic_function_list=
    |             +-$analytic1#4 := AnalyticFunctionCall(GoogleSQL:row_number() -> INT64)
    +-order_by_item_list=
      +-OrderByItem
        +-column_ref=
          +-ColumnRef(type=INT64, column=$orderby.$orderbycol1#5)
",
    );
}

#[test]
fn outer_sort_key_projection_preserves_the_inner_ordering_metadata() {
    assert_eq!(
        upstream(
            "SELECT ARRAY(((SELECT 1 AS x) ORDER BY x LIMIT 1) ORDER BY x + outer_x LIMIT 1) FROM UNNEST([3]) outer_x"
        ),
        "\
QueryStmt
+-output_column_list=
| +-$query.$col1#4 AS `$col1` [ARRAY<INT64>]
+-query=
  +-ProjectScan
    +-column_list=[$query.$col1#4]
    +-expr_list=
    | +-$col1#4 :=
    |   +-SubqueryExpr
    |     +-type=ARRAY<INT64>
    |     +-subquery_type=ARRAY
    |     +-parameter_list=
    |     | +-ColumnRef(type=INT64, column=$array.outer_x#1)
    |     +-subquery=
    |       +-LimitOffsetScan
    |         +-column_list=[$expr_subquery.x#2]
    |         +-is_ordered=TRUE
    |         +-input_scan=
    |         | +-OrderByScan
    |         |   +-column_list=[$expr_subquery.x#2]
    |         |   +-is_ordered=TRUE
    |         |   +-input_scan=
    |         |   | +-ProjectScan
    |         |   |   +-column_list=[$expr_subquery.x#2, $orderby.$orderbycol1#3]
    |         |   |   +-is_ordered=TRUE
    |         |   |   +-expr_list=
    |         |   |   | +-$orderbycol1#3 :=
    |         |   |   |   +-FunctionCall(GoogleSQL:$add(INT64, INT64) -> INT64)
    |         |   |   |     +-ColumnRef(type=INT64, column=$expr_subquery.x#2)
    |         |   |   |     +-ColumnRef(type=INT64, column=$array.outer_x#1, is_correlated=TRUE)
    |         |   |   +-input_scan=
    |         |   |     +-LimitOffsetScan
    |         |   |       +-column_list=[$expr_subquery.x#2]
    |         |   |       +-is_ordered=TRUE
    |         |   |       +-input_scan=
    |         |   |       | +-OrderByScan
    |         |   |       |   +-column_list=[$expr_subquery.x#2]
    |         |   |       |   +-is_ordered=TRUE
    |         |   |       |   +-input_scan=
    |         |   |       |   | +-ProjectScan
    |         |   |       |   |   +-column_list=[$expr_subquery.x#2]
    |         |   |       |   |   +-expr_list=
    |         |   |       |   |   | +-x#2 := Literal(type=INT64, value=1)
    |         |   |       |   |   +-input_scan=
    |         |   |       |   |     +-SingleRowScan
    |         |   |       |   +-order_by_item_list=
    |         |   |       |     +-OrderByItem
    |         |   |       |       +-column_ref=
    |         |   |       |         +-ColumnRef(type=INT64, column=$expr_subquery.x#2)
    |         |   |       +-limit=
    |         |   |         +-Literal(type=INT64, value=1)
    |         |   +-order_by_item_list=
    |         |     +-OrderByItem
    |         |       +-column_ref=
    |         |         +-ColumnRef(type=INT64, column=$orderby.$orderbycol1#3)
    |         +-limit=
    |           +-Literal(type=INT64, value=1)
    +-input_scan=
      +-ArrayScan
        +-column_list=[$array.outer_x#1]
        +-array_expr_list=
        | +-Literal(type=ARRAY<INT64>, value=[3])
        +-element_column_list=[$array.outer_x#1]
",
    );
}

#[test]
fn aliased_ordered_queries_keep_their_range_variable_and_ordering_in_pipes() {
    assert_eq!(
        upstream("(SELECT 1 AS x) AS q ORDER BY q.x LIMIT 1 |> SELECT q.x"),
        "\
QueryStmt
+-output_column_list=
| +-q.x#1 AS x [INT64]
+-query=
  +-ProjectScan
    +-column_list=[q.x#1]
    +-is_ordered=TRUE
    +-input_scan=
      +-LimitOffsetScan
        +-column_list=[q.x#1]
        +-is_ordered=TRUE
        +-input_scan=
        | +-OrderByScan
        |   +-column_list=[q.x#1]
        |   +-is_ordered=TRUE
        |   +-input_scan=
        |   | +-ProjectScan
        |   |   +-column_list=[q.x#1]
        |   |   +-expr_list=
        |   |   | +-x#1 := Literal(type=INT64, value=1)
        |   |   +-input_scan=
        |   |     +-SingleRowScan
        |   +-order_by_item_list=
        |     +-OrderByItem
        |       +-column_ref=
        |         +-ColumnRef(type=INT64, column=q.x#1)
        +-limit=
          +-Literal(type=INT64, value=1)
",
    );
}

#[test]
fn outer_analytic_ordering_allocates_window_columns_before_sort_keys() {
    assert_eq!(
        upstream("(SELECT 1 AS x) ORDER BY SUM(x) OVER (PARTITION BY x + 1 ORDER BY x * 2) + 1"),
        "\
QueryStmt
+-output_column_list=
| +-$query.x#1 AS x [INT64]
+-query=
  +-OrderByScan
    +-column_list=[$query.x#1, $analytic.$analytic1#2]
    +-is_ordered=TRUE
    +-input_scan=
    | +-ProjectScan
    |   +-column_list=[$query.x#1, $analytic.$analytic1#2, $orderby.$orderbycol1#5]
    |   +-expr_list=
    |   | +-$orderbycol1#5 :=
    |   |   +-FunctionCall(GoogleSQL:$add(INT64, INT64) -> INT64)
    |   |     +-ColumnRef(type=INT64, column=$analytic.$analytic1#2)
    |   |     +-Literal(type=INT64, value=1)
    |   +-input_scan=
    |     +-AnalyticScan
    |       +-column_list=[$query.x#1, $analytic.$analytic1#2]
    |       +-input_scan=
    |       | +-ProjectScan
    |       |   +-column_list=[$query.x#1, $partitionby.$partitionbycol1#3, $orderby.$orderbycol1#4]
    |       |   +-expr_list=
    |       |   | +-$partitionbycol1#3 :=
    |       |   | | +-FunctionCall(GoogleSQL:$add(INT64, INT64) -> INT64)
    |       |   | |   +-ColumnRef(type=INT64, column=$query.x#1)
    |       |   | |   +-Literal(type=INT64, value=1)
    |       |   | +-$orderbycol1#4 :=
    |       |   |   +-FunctionCall(GoogleSQL:$multiply(INT64, INT64) -> INT64)
    |       |   |     +-ColumnRef(type=INT64, column=$query.x#1)
    |       |   |     +-Literal(type=INT64, value=2)
    |       |   +-input_scan=
    |       |     +-ProjectScan
    |       |       +-column_list=[$query.x#1]
    |       |       +-expr_list=
    |       |       | +-x#1 := Literal(type=INT64, value=1)
    |       |       +-input_scan=
    |       |         +-SingleRowScan
    |       +-function_group_list=
    |         +-AnalyticFunctionGroup
    |           +-partition_by=
    |           | +-WindowPartitioning
    |           |   +-partition_by_list=
    |           |     +-ColumnRef(type=INT64, column=$partitionby.$partitionbycol1#3)
    |           +-order_by=
    |           | +-WindowOrdering
    |           |   +-order_by_item_list=
    |           |     +-OrderByItem
    |           |       +-column_ref=
    |           |         +-ColumnRef(type=INT64, column=$orderby.$orderbycol1#4)
    |           +-analytic_function_list=
    |             +-$analytic1#2 :=
    |               +-AnalyticFunctionCall(GoogleSQL:sum(INT64) -> INT64)
    |                 +-ColumnRef(type=INT64, column=$query.x#1)
    |                 +-window_frame=
    |                   +-WindowFrame(frame_unit=RANGE)
    |                     +-start_expr=
    |                     | +-WindowFrameExpr(boundary_type=UNBOUNDED PRECEDING)
    |                     +-end_expr=
    |                       +-WindowFrameExpr(boundary_type=CURRENT ROW)
    +-order_by_item_list=
      +-OrderByItem
        +-column_ref=
          +-ColumnRef(type=INT64, column=$orderby.$orderbycol1#5)
",
    );
}

use super::upstream;
#[test]
fn hint_lists_render_in_reference_fields() {
    assert_eq!(
        upstream("@{h1=4} DELETE FROM KeyValue WHERE true"),
        "\
DeleteStmt
+-hint_list=
| +-h1 := Literal(type=INT64, value=4)
+-table_scan=
| +-TableScan(table=KeyValue)
+-where_expr=
  +-Literal(type=BOOL, value=true)
",
    );
    assert_eq!(
        upstream("CREATE VIEW v AS SELECT @{ key=1, db1.key='x', `db2`.key=y } 123 AS x"),
        "\
CreateViewStmt
+-name_path=v
+-output_column_list=
| +-$view.x#1 AS x [INT64]
+-query=
| +-ProjectScan
|   +-column_list=[$view.x#1]
|   +-hint_list=
|   | +-key := Literal(type=INT64, value=1)
|   | +-db1.key := Literal(type=STRING, value=\"x\")
|   | +-db2.key := Literal(type=STRING, value=\"y\")
|   +-input_scan=
|     +-ProjectScan
|       +-column_list=[$view.x#1]
|       +-expr_list=
|       | +-x#1 := Literal(type=INT64, value=123)
|       +-input_scan=
|         +-SingleRowScan
+-sql=\"SELECT @{ key=1, db1.key='x', `db2`.key=y } 123 AS x\"
+-column_definition_list=
  +-ColumnDefinition(name=\"x\", type=INT64, column=v.x#2)
",
    );
    assert_eq!(
        upstream(
            "CREATE VIEW v AS SELECT 1 AS x FROM KeyValue @{hint=kv1}, KeyValue @{hint=kv2} AS \
             kv2, KeyValue @3 AS kv3"
        ),
        "\
CreateViewStmt
+-name_path=v
+-output_column_list=
| +-$view.x#7 AS x [INT64]
+-query=
| +-ProjectScan
|   +-column_list=[$view.x#7]
|   +-expr_list=
|   | +-x#7 := Literal(type=INT64, value=1)
|   +-input_scan=
|     +-JoinScan
|       +-left_scan=
|       | +-JoinScan
|       |   +-left_scan=
|       |   | +-TableScan
|       |   |   +-hint_list=
|       |   |   | +-hint := Literal(type=STRING, value=\"kv1\")
|       |   |   +-table=KeyValue
|       |   +-right_scan=
|       |     +-TableScan
|       |       +-hint_list=
|       |       | +-hint := Literal(type=STRING, value=\"kv2\")
|       |       +-table=KeyValue
|       |       +-alias=\"kv2\"
|       +-right_scan=
|         +-TableScan
|           +-hint_list=
|           | +-num_shards := Literal(type=INT64, value=3)
|           +-table=KeyValue
|           +-alias=\"kv3\"
+-sql=\"SELECT 1 AS x FROM KeyValue @{hint=kv1}, KeyValue @{hint=kv2} AS kv2, KeyValue @3 AS kv3\"
+-column_definition_list=
  +-ColumnDefinition(name=\"x\", type=INT64, column=v.x#8)
",
    );
    assert_eq!(
        upstream(
            "CREATE VIEW v AS SELECT SUM(x) OVER (PARTITION @123 @{a=1, b=2} BY label ORDER @567 \
             @{c=3, d=4} BY x) AS y FROM t"
        ),
        "\
CreateViewStmt
+-name_path=v
+-output_column_list=
| +-$analytic.y#3 AS y [INT64]
+-query=
| +-ProjectScan
|   +-column_list=[$analytic.y#3]
|   +-input_scan=
|     +-AnalyticScan
|       +-column_list=[t.x#1, t.label#2, $analytic.y#3]
|       +-input_scan=
|       | +-TableScan(column_list=t.[x#1, label#2], table=t, column_index_list=[0, 1])
|       +-function_group_list=
|         +-AnalyticFunctionGroup
|           +-partition_by=
|           | +-WindowPartitioning
|           |   +-partition_by_list=
|           |   | +-ColumnRef(type=STRING, column=t.label#2)
|           |   +-hint_list=
|           |     +-num_shards := Literal(type=INT64, value=123)
|           |     +-a := Literal(type=INT64, value=1)
|           |     +-b := Literal(type=INT64, value=2)
|           +-order_by=
|           | +-WindowOrdering
|           |   +-order_by_item_list=
|           |   | +-OrderByItem
|           |   |   +-column_ref=
|           |   |     +-ColumnRef(type=INT64, column=t.x#1)
|           |   +-hint_list=
|           |     +-num_shards := Literal(type=INT64, value=567)
|           |     +-c := Literal(type=INT64, value=3)
|           |     +-d := Literal(type=INT64, value=4)
|           +-analytic_function_list=
|             +-y#3 :=
|               +-AnalyticFunctionCall(GoogleSQL:sum(INT64) -> INT64)
|                 +-ColumnRef(type=INT64, column=t.x#1)
|                 +-window_frame=
|                   +-WindowFrame(frame_unit=RANGE)
|                     +-start_expr=
|                     | +-WindowFrameExpr(boundary_type=UNBOUNDED PRECEDING)
|                     +-end_expr=
|                       +-WindowFrameExpr(boundary_type=CURRENT ROW)
+-sql=\"SELECT SUM(x) OVER (PARTITION @123 @{a=1, b=2} BY label ORDER @567 @{c=3, d=4} BY x) AS y FROM t\"
+-column_definition_list=
  +-ColumnDefinition(name=\"y\", type=INT64, column=v.y#4)
",
    );
    assert_eq!(
        upstream("SELECT 1 IN @{a=1} (SELECT 1)"),
        "\
QueryStmt
+-output_column_list=
| +-$query.$col1#2 AS `$col1` [BOOL]
+-query=
  +-ProjectScan
    +-column_list=[$query.$col1#2]
    +-expr_list=
    | +-$col1#2 :=
    |   +-SubqueryExpr
    |     +-type=BOOL
    |     +-subquery_type=IN
    |     +-in_expr=
    |     | +-Literal(type=INT64, value=1)
    |     +-subquery=
    |     | +-ProjectScan
    |     |   +-column_list=[$expr_subquery.$col1#1]
    |     |   +-expr_list=
    |     |   | +-$col1#1 := Literal(type=INT64, value=1)
    |     |   +-input_scan=
    |     |     +-SingleRowScan
    |     +-hint_list=
    |       +-a := Literal(type=INT64, value=1)
    +-input_scan=
      +-SingleRowScan
",
    );
    assert_eq!(
        upstream("SELECT LENGTH(label) @{a=1} FROM t"),
        "\
QueryStmt
+-output_column_list=
| +-$query.$col1#3 AS `$col1` [INT64]
+-query=
  +-ProjectScan
    +-column_list=[$query.$col1#3]
    +-expr_list=
    | +-$col1#3 :=
    |   +-FunctionCall(GoogleSQL:length(STRING) -> INT64)
    |     +-ColumnRef(type=STRING, column=t.label#2)
    |     +-hint_list=
    |       +-a := Literal(type=INT64, value=1)
    +-input_scan=
      +-TableScan(column_list=[t.label#2], table=t, column_index_list=[1])
",
    );
    assert_eq!(
        upstream("WITH w AS (SELECT 1 AS x) SELECT * FROM w @{a=1}"),
        "\
QueryStmt
+-output_column_list=
| +-w.x#2 AS x [INT64]
+-query=
  +-WithScan
    +-column_list=[w.x#2]
    +-with_entry_list=
    | +-WithEntry
    |   +-with_query_name=\"w\"
    |   +-with_subquery=
    |     +-ProjectScan
    |       +-column_list=[w.x#1]
    |       +-expr_list=
    |       | +-x#1 := Literal(type=INT64, value=1)
    |       +-input_scan=
    |         +-SingleRowScan
    +-query=
      +-ProjectScan
        +-column_list=[w.x#2]
        +-input_scan=
          +-WithRefScan
            +-column_list=[w.x#2]
            +-hint_list=
            | +-a := Literal(type=INT64, value=1)
            +-with_query_name=\"w\"
",
    );
}

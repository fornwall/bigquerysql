use super::upstream;

#[test]
fn aggregate_where_follows_distinct_and_null_handling_and_keeps_filter_columns() {
    assert_eq!(
        upstream("SELECT ARRAY_AGG(DISTINCT Key IGNORE NULLS WHERE Value = 'yes') FROM KeyValue"),
        "\
QueryStmt
+-output_column_list=
| +-$aggregate.$agg1#3 AS `$col1` [ARRAY<INT64>]
+-query=
  +-ProjectScan
    +-column_list=[$aggregate.$agg1#3]
    +-input_scan=
      +-AggregateScan
        +-column_list=[$aggregate.$agg1#3]
        +-input_scan=
        | +-TableScan(column_list=KeyValue.[Key#1, Value#2], table=KeyValue, column_index_list=[0, 1])
        +-aggregate_list=
          +-$agg1#3 :=
            +-AggregateFunctionCall(GoogleSQL:array_agg(INT64) -> ARRAY<INT64>)
              +-ColumnRef(type=INT64, column=KeyValue.Key#1)
              +-distinct=TRUE
              +-null_handling_modifier=IGNORE_NULLS
              +-where_expr=
                +-FunctionCall(GoogleSQL:$equal(STRING, STRING) -> BOOL)
                  +-ColumnRef(type=STRING, column=KeyValue.Value#2)
                  +-Literal(type=STRING, value=\"yes\")
",
    );
}

#[test]
fn ordered_limit_aggregates_match_upstream_and_keep_sort_only_columns() {
    assert_eq!(
        upstream(
            "SELECT ARRAY_AGG(Key IGNORE NULLS ORDER BY Value DESC LIMIT 1) AS a FROM KeyValue"
        ),
        "\
QueryStmt
+-output_column_list=
| +-$aggregate.a#3 AS a [ARRAY<INT64>]
+-query=
  +-ProjectScan
    +-column_list=[$aggregate.a#3]
    +-input_scan=
      +-AggregateScan
        +-column_list=[$aggregate.a#3]
        +-input_scan=
        | +-TableScan(column_list=KeyValue.[Key#1, Value#2], table=KeyValue, column_index_list=[0, 1])
        +-aggregate_list=
          +-a#3 :=
            +-AggregateFunctionCall(GoogleSQL:array_agg(INT64) -> ARRAY<INT64>)
              +-ColumnRef(type=INT64, column=KeyValue.Key#1)
              +-null_handling_modifier=IGNORE_NULLS
              +-order_by_item_list=
              | +-OrderByItem
              |   +-column_ref=
              |   | +-ColumnRef(type=STRING, column=KeyValue.Value#2)
              |   +-is_descending=TRUE
              +-limit=
                +-Literal(type=INT64, value=1)
",
    );
    assert_eq!(
        upstream("SELECT ARRAY_AGG(Key + 1 ORDER BY Key + 1) AS a FROM KeyValue"),
        "\
QueryStmt
+-output_column_list=
| +-$aggregate.a#4 AS a [ARRAY<INT64>]
+-query=
  +-ProjectScan
    +-column_list=[$aggregate.a#4]
    +-input_scan=
      +-AggregateScan
        +-column_list=[$aggregate.a#4]
        +-input_scan=
        | +-ProjectScan
        |   +-column_list=[KeyValue.Key#1, $orderby.$orderbycol1#3]
        |   +-expr_list=
        |   | +-$orderbycol1#3 :=
        |   |   +-FunctionCall(GoogleSQL:$add(INT64, INT64) -> INT64)
        |   |     +-ColumnRef(type=INT64, column=KeyValue.Key#1)
        |   |     +-Literal(type=INT64, value=1)
        |   +-input_scan=
        |     +-TableScan(column_list=[KeyValue.Key#1], table=KeyValue, column_index_list=[0])
        +-aggregate_list=
          +-a#4 :=
            +-AggregateFunctionCall(GoogleSQL:array_agg(INT64) -> ARRAY<INT64>)
              +-ColumnRef(type=INT64, column=$orderby.$orderbycol1#3)
              +-order_by_item_list=
                +-OrderByItem
                  +-column_ref=
                    +-ColumnRef(type=INT64, column=$orderby.$orderbycol1#3)
",
    );
    assert_eq!(
        upstream("SELECT STRING_AGG(Value ORDER BY Key LIMIT 2) AS s FROM KeyValue"),
        "\
QueryStmt
+-output_column_list=
| +-$aggregate.s#3 AS s [STRING]
+-query=
  +-ProjectScan
    +-column_list=[$aggregate.s#3]
    +-input_scan=
      +-AggregateScan
        +-column_list=[$aggregate.s#3]
        +-input_scan=
        | +-TableScan(column_list=KeyValue.[Key#1, Value#2], table=KeyValue, column_index_list=[0, 1])
        +-aggregate_list=
          +-s#3 :=
            +-AggregateFunctionCall(GoogleSQL:string_agg(STRING) -> STRING)
              +-ColumnRef(type=STRING, column=KeyValue.Value#2)
              +-order_by_item_list=
              | +-OrderByItem
              |   +-column_ref=
              |     +-ColumnRef(type=INT64, column=KeyValue.Key#1)
              +-limit=
                +-Literal(type=INT64, value=2)
",
    );
}

#[test]
fn local_aggregate_keys_hints_inner_calls_and_having_match_upstream() {
    assert_eq!(
        upstream(
            "CREATE VIEW sq_scratch.multilevel_renderer (value) AS SELECT SUM(SUM(x) GROUP @{abc=1} BY x HAVING COUNT(*) > 0) FROM UNNEST([1,2]) x"
        ),
        r#"CreateViewStmt
+-name_path=sq_scratch.multilevel_renderer
+-output_column_list=
| +-$aggregate.$agg1#5 AS value [INT64]
+-has_explicit_columns=TRUE
+-query=
| +-ProjectScan
|   +-column_list=[$aggregate.$agg1#5]
|   +-input_scan=
|     +-AggregateScan
|       +-column_list=[$aggregate.$agg1#5]
|       +-input_scan=
|       | +-ArrayScan
|       |   +-column_list=[$array.x#1]
|       |   +-array_expr_list=
|       |   | +-Literal(type=ARRAY<INT64>, value=[1, 2])
|       |   +-element_column_list=[$array.x#1]
|       +-aggregate_list=
|         +-$agg1#5 :=
|           +-AggregateFunctionCall(GoogleSQL:sum(INT64) -> INT64)
|             +-ColumnRef(type=INT64, column=$aggregate.$agg1#3)
|             +-group_by_list=
|             | +-$groupbymod#2 := ColumnRef(type=INT64, column=$array.x#1)
|             +-group_by_hint_list=
|             | +-abc := Literal(type=INT64, value=1)
|             +-group_by_aggregate_list=
|             | +-$agg1#3 :=
|             | | +-AggregateFunctionCall(GoogleSQL:sum(INT64) -> INT64)
|             | |   +-ColumnRef(type=INT64, column=$array.x#1)
|             | +-$agg2#4 := AggregateFunctionCall(GoogleSQL:$count_star() -> INT64)
|             +-having_expr=
|               +-FunctionCall(GoogleSQL:$greater(INT64, INT64) -> BOOL)
|                 +-ColumnRef(type=INT64, column=$aggregate.$agg2#4)
|                 +-Literal(type=INT64, value=0)
+-sql="SELECT SUM(SUM(x) GROUP @{abc=1} BY x HAVING COUNT(*) > 0) FROM UNNEST([1,2]) x"
+-column_definition_list=
  +-ColumnDefinition(name="value", type=INT64, column=sq_scratch.multilevel_renderer.$col1#6)
"#,
    );
}

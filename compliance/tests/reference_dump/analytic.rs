use super::upstream;
#[test]
fn analytic_nodes_render_aliases_and_unframed_percentiles() {
    assert_eq!(
        upstream("SELECT Key, ROW_NUMBER() OVER (ORDER BY Value) AS r FROM KeyValue QUALIFY r = 1"),
        "\
QueryStmt
+-output_column_list=
| +-KeyValue.Key#1 AS Key [INT64]
| +-$analytic.r#3 AS r [INT64]
+-query=
  +-ProjectScan
    +-column_list=[KeyValue.Key#1, $analytic.r#3]
    +-input_scan=
      +-FilterScan
        +-column_list=[KeyValue.Key#1, KeyValue.Value#2, $analytic.r#3]
        +-input_scan=
        | +-AnalyticScan
        |   +-column_list=[KeyValue.Key#1, KeyValue.Value#2, $analytic.r#3]
        |   +-input_scan=
        |   | +-TableScan(column_list=KeyValue.[Key#1, Value#2], table=KeyValue, \
column_index_list=[0, 1])
        |   +-function_group_list=
        |     +-AnalyticFunctionGroup
        |       +-order_by=
        |       | +-WindowOrdering
        |       |   +-order_by_item_list=
        |       |     +-OrderByItem
        |       |       +-column_ref=
        |       |         +-ColumnRef(type=STRING, column=KeyValue.Value#2)
        |       +-analytic_function_list=
        |         +-r#3 := AnalyticFunctionCall(GoogleSQL:row_number() -> INT64)
        +-filter_expr=
          +-FunctionCall(GoogleSQL:$equal(INT64, INT64) -> BOOL)
            +-ColumnRef(type=INT64, column=$analytic.r#3)
            +-Literal(type=INT64, value=1)
",
    );
    assert_eq!(
        upstream("SELECT PERCENTILE_CONT(Key, 0.5) OVER () FROM KeyValue"),
        "\
QueryStmt
+-output_column_list=
| +-$analytic.$analytic1#3 AS `$col1` [DOUBLE]
+-query=
  +-ProjectScan
    +-column_list=[$analytic.$analytic1#3]
    +-input_scan=
      +-AnalyticScan
        +-column_list=[KeyValue.Key#1, $analytic.$analytic1#3]
        +-input_scan=
        | +-TableScan(column_list=[KeyValue.Key#1], table=KeyValue, column_index_list=[0])
        +-function_group_list=
          +-AnalyticFunctionGroup
            +-analytic_function_list=
              +-$analytic1#3 :=
                +-AnalyticFunctionCall(GoogleSQL:percentile_cont(DOUBLE, DOUBLE) -> DOUBLE)
                  +-Cast(INT64 -> DOUBLE)
                  | +-ColumnRef(type=INT64, column=KeyValue.Key#1)
                  +-Literal(type=DOUBLE, value=0.5)
",
    );
}

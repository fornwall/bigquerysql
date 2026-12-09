use super::{upstream, upstream_dump, upstream_in_a_script};
use bigquerysql::Type;

#[test]
fn an_unfilled_optional_parameter_is_in_the_signature_and_has_no_child() {
    assert_eq!(
        upstream("SELECT CURRENT_DATETIME"),
        "\
QueryStmt
+-output_column_list=
| +-$query.$col1#1 AS `$col1` [DATETIME]
+-query=
  +-ProjectScan
    +-column_list=[$query.$col1#1]
    +-expr_list=
    | +-$col1#1 := FunctionCall(GoogleSQL:current_datetime(optional(0) STRING) -> DATETIME)
    +-input_scan=
      +-SingleRowScan
",
    );
    assert_eq!(
        upstream("SELECT LAG(Key) OVER (ORDER BY Key) FROM KeyValue"),
        "\
QueryStmt
+-output_column_list=
| +-$analytic.$analytic1#3 AS `$col1` [INT64]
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
            +-order_by=
            | +-WindowOrdering
            |   +-order_by_item_list=
            |     +-OrderByItem
            |       +-column_ref=
            |         +-ColumnRef(type=INT64, column=KeyValue.Key#1)
            +-analytic_function_list=
              +-$analytic1#3 :=
                +-AnalyticFunctionCall(GoogleSQL:lag(INT64, optional(0) INT64, optional(0) INT64) -> INT64)
                  +-ColumnRef(type=INT64, column=KeyValue.Key#1)
",
    );
}

#[test]
fn analytic_nodes_use_reference_field_layout() {
    assert_eq!(
        upstream("SELECT ROW_NUMBER() OVER () FROM KeyValue"),
        "\
QueryStmt
+-output_column_list=
| +-$analytic.$analytic1#3 AS `$col1` [INT64]
+-query=
  +-ProjectScan
    +-column_list=[$analytic.$analytic1#3]
    +-input_scan=
      +-AnalyticScan
        +-column_list=[$analytic.$analytic1#3]
        +-input_scan=
        | +-TableScan(table=KeyValue)
        +-function_group_list=
          +-AnalyticFunctionGroup
            +-analytic_function_list=
              +-$analytic1#3 := AnalyticFunctionCall(GoogleSQL:row_number() -> INT64)
",
    );
    assert_eq!(
        upstream("SELECT SUM(Key) OVER () FROM KeyValue"),
        "\
QueryStmt
+-output_column_list=
| +-$analytic.$analytic1#3 AS `$col1` [INT64]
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
                +-AnalyticFunctionCall(GoogleSQL:sum(INT64) -> INT64)
                  +-ColumnRef(type=INT64, column=KeyValue.Key#1)
                  +-window_frame=
                    +-WindowFrame(frame_unit=ROWS)
                      +-start_expr=
                      | +-WindowFrameExpr(boundary_type=UNBOUNDED PRECEDING)
                      +-end_expr=
                        +-WindowFrameExpr(boundary_type=UNBOUNDED FOLLOWING)
",
    );
    assert_eq!(
        upstream("SELECT SUM(Key) OVER (ORDER BY Value) FROM KeyValue"),
        "\
QueryStmt
+-output_column_list=
| +-$analytic.$analytic1#3 AS `$col1` [INT64]
+-query=
  +-ProjectScan
    +-column_list=[$analytic.$analytic1#3]
    +-input_scan=
      +-AnalyticScan
        +-column_list=[KeyValue.Key#1, KeyValue.Value#2, $analytic.$analytic1#3]
        +-input_scan=
        | +-TableScan(column_list=KeyValue.[Key#1, Value#2], table=KeyValue, column_index_list=[0, 1])
        +-function_group_list=
          +-AnalyticFunctionGroup
            +-order_by=
            | +-WindowOrdering
            |   +-order_by_item_list=
            |     +-OrderByItem
            |       +-column_ref=
            |         +-ColumnRef(type=STRING, column=KeyValue.Value#2)
            +-analytic_function_list=
              +-$analytic1#3 :=
                +-AnalyticFunctionCall(GoogleSQL:sum(INT64) -> INT64)
                  +-ColumnRef(type=INT64, column=KeyValue.Key#1)
                  +-window_frame=
                    +-WindowFrame(frame_unit=RANGE)
                      +-start_expr=
                      | +-WindowFrameExpr(boundary_type=UNBOUNDED PRECEDING)
                      +-end_expr=
                        +-WindowFrameExpr(boundary_type=CURRENT ROW)
",
    );
    assert_eq!(
        upstream("SELECT SUM(Key) OVER (PARTITION BY Value ORDER BY Key ROWS BETWEEN 1 PRECEDING AND CURRENT ROW) FROM KeyValue"),
        "\
QueryStmt
+-output_column_list=
| +-$analytic.$analytic1#3 AS `$col1` [INT64]
+-query=
  +-ProjectScan
    +-column_list=[$analytic.$analytic1#3]
    +-input_scan=
      +-AnalyticScan
        +-column_list=[KeyValue.Key#1, KeyValue.Value#2, $analytic.$analytic1#3]
        +-input_scan=
        | +-TableScan(column_list=KeyValue.[Key#1, Value#2], table=KeyValue, column_index_list=[0, 1])
        +-function_group_list=
          +-AnalyticFunctionGroup
            +-partition_by=
            | +-WindowPartitioning
            |   +-partition_by_list=
            |     +-ColumnRef(type=STRING, column=KeyValue.Value#2)
            +-order_by=
            | +-WindowOrdering
            |   +-order_by_item_list=
            |     +-OrderByItem
            |       +-column_ref=
            |         +-ColumnRef(type=INT64, column=KeyValue.Key#1)
            +-analytic_function_list=
              +-$analytic1#3 :=
                +-AnalyticFunctionCall(GoogleSQL:sum(INT64) -> INT64)
                  +-ColumnRef(type=INT64, column=KeyValue.Key#1)
                  +-window_frame=
                    +-WindowFrame(frame_unit=ROWS)
                      +-start_expr=
                      | +-WindowFrameExpr(boundary_type=OFFSET PRECEDING)
                      |   +-Literal(type=INT64, value=1)
                      +-end_expr=
                        +-WindowFrameExpr(boundary_type=CURRENT ROW)
",
    );
    assert_eq!(
        upstream("SELECT SUM(Key) OVER w, COUNT(*) OVER w FROM KeyValue WINDOW w AS (PARTITION BY Value)"),
        "\
QueryStmt
+-output_column_list=
| +-$analytic.$analytic1#3 AS `$col1` [INT64]
| +-$analytic.$analytic2#4 AS `$col2` [INT64]
+-query=
  +-ProjectScan
    +-column_list=$analytic.[$analytic1#3, $analytic2#4]
    +-input_scan=
      +-AnalyticScan
        +-column_list=[KeyValue.Key#1, KeyValue.Value#2, $analytic.$analytic1#3, $analytic.$analytic2#4]
        +-input_scan=
        | +-TableScan(column_list=KeyValue.[Key#1, Value#2], table=KeyValue, column_index_list=[0, 1])
        +-function_group_list=
          +-AnalyticFunctionGroup
            +-partition_by=
            | +-WindowPartitioning
            |   +-partition_by_list=
            |     +-ColumnRef(type=STRING, column=KeyValue.Value#2)
            +-analytic_function_list=
              +-$analytic1#3 :=
              | +-AnalyticFunctionCall(GoogleSQL:sum(INT64) -> INT64)
              |   +-ColumnRef(type=INT64, column=KeyValue.Key#1)
              |   +-window_frame=
              |     +-WindowFrame(frame_unit=ROWS)
              |       +-start_expr=
              |       | +-WindowFrameExpr(boundary_type=UNBOUNDED PRECEDING)
              |       +-end_expr=
              |         +-WindowFrameExpr(boundary_type=UNBOUNDED FOLLOWING)
              +-$analytic2#4 :=
                +-AnalyticFunctionCall(GoogleSQL:$count_star() -> INT64)
                  +-window_frame=
                    +-WindowFrame(frame_unit=ROWS)
                      +-start_expr=
                      | +-WindowFrameExpr(boundary_type=UNBOUNDED PRECEDING)
                      +-end_expr=
                        +-WindowFrameExpr(boundary_type=UNBOUNDED FOLLOWING)
",
    );
    assert_eq!(
        upstream("SELECT SUM(Key) OVER (PARTITION BY Value), SUM(Key) OVER (ORDER BY Value) FROM KeyValue"),
        "\
QueryStmt
+-output_column_list=
| +-$analytic.$analytic1#3 AS `$col1` [INT64]
| +-$analytic.$analytic2#4 AS `$col2` [INT64]
+-query=
  +-ProjectScan
    +-column_list=$analytic.[$analytic1#3, $analytic2#4]
    +-input_scan=
      +-AnalyticScan
        +-column_list=[KeyValue.Key#1, KeyValue.Value#2, $analytic.$analytic1#3, $analytic.$analytic2#4]
        +-input_scan=
        | +-TableScan(column_list=KeyValue.[Key#1, Value#2], table=KeyValue, column_index_list=[0, 1])
        +-function_group_list=
          +-AnalyticFunctionGroup
          | +-partition_by=
          | | +-WindowPartitioning
          | |   +-partition_by_list=
          | |     +-ColumnRef(type=STRING, column=KeyValue.Value#2)
          | +-analytic_function_list=
          |   +-$analytic1#3 :=
          |     +-AnalyticFunctionCall(GoogleSQL:sum(INT64) -> INT64)
          |       +-ColumnRef(type=INT64, column=KeyValue.Key#1)
          |       +-window_frame=
          |         +-WindowFrame(frame_unit=ROWS)
          |           +-start_expr=
          |           | +-WindowFrameExpr(boundary_type=UNBOUNDED PRECEDING)
          |           +-end_expr=
          |             +-WindowFrameExpr(boundary_type=UNBOUNDED FOLLOWING)
          +-AnalyticFunctionGroup
            +-order_by=
            | +-WindowOrdering
            |   +-order_by_item_list=
            |     +-OrderByItem
            |       +-column_ref=
            |         +-ColumnRef(type=STRING, column=KeyValue.Value#2)
            +-analytic_function_list=
              +-$analytic2#4 :=
                +-AnalyticFunctionCall(GoogleSQL:sum(INT64) -> INT64)
                  +-ColumnRef(type=INT64, column=KeyValue.Key#1)
                  +-window_frame=
                    +-WindowFrame(frame_unit=RANGE)
                      +-start_expr=
                      | +-WindowFrameExpr(boundary_type=UNBOUNDED PRECEDING)
                      +-end_expr=
                        +-WindowFrameExpr(boundary_type=CURRENT ROW)
",
    );
    assert_eq!(
        upstream("SELECT Key FROM KeyValue QUALIFY ROW_NUMBER() OVER (ORDER BY Value) = 1"),
        "\
QueryStmt
+-output_column_list=
| +-KeyValue.Key#1 AS Key [INT64]
+-query=
  +-ProjectScan
    +-column_list=[KeyValue.Key#1]
    +-input_scan=
      +-FilterScan
        +-column_list=[KeyValue.Key#1, KeyValue.Value#2, $analytic.$analytic1#4]
        +-input_scan=
        | +-AnalyticScan
        |   +-column_list=[KeyValue.Key#1, KeyValue.Value#2, $analytic.$analytic1#4]
        |   +-input_scan=
        |   | +-TableScan(column_list=KeyValue.[Key#1, Value#2], table=KeyValue, column_index_list=[0, 1])
        |   +-function_group_list=
        |     +-AnalyticFunctionGroup
        |       +-order_by=
        |       | +-WindowOrdering
        |       |   +-order_by_item_list=
        |       |     +-OrderByItem
        |       |       +-column_ref=
        |       |         +-ColumnRef(type=STRING, column=KeyValue.Value#2)
        |       +-analytic_function_list=
        |         +-$analytic1#4 := AnalyticFunctionCall(GoogleSQL:row_number() -> INT64)
        +-filter_expr=
          +-FunctionCall(GoogleSQL:$equal(INT64, INT64) -> BOOL)
            +-ColumnRef(type=INT64, column=$analytic.$analytic1#4)
            +-Literal(type=INT64, value=1)
",
    );
    assert_eq!(
        upstream("SELECT SUM(Key) OVER (PARTITION BY Key + 1 ORDER BY Key * 2) FROM KeyValue"),
        "\
QueryStmt
+-output_column_list=
| +-$analytic.$analytic1#3 AS `$col1` [INT64]
+-query=
  +-ProjectScan
    +-column_list=[$analytic.$analytic1#3]
    +-input_scan=
      +-AnalyticScan
        +-column_list=[KeyValue.Key#1, $analytic.$analytic1#3]
        +-input_scan=
        | +-ProjectScan
        |   +-column_list=[KeyValue.Key#1, $partitionby.$partitionbycol1#4, $orderby.$orderbycol1#5]
        |   +-expr_list=
        |   | +-$partitionbycol1#4 :=
        |   | | +-FunctionCall(GoogleSQL:$add(INT64, INT64) -> INT64)
        |   | |   +-ColumnRef(type=INT64, column=KeyValue.Key#1)
        |   | |   +-Literal(type=INT64, value=1)
        |   | +-$orderbycol1#5 :=
        |   |   +-FunctionCall(GoogleSQL:$multiply(INT64, INT64) -> INT64)
        |   |     +-ColumnRef(type=INT64, column=KeyValue.Key#1)
        |   |     +-Literal(type=INT64, value=2)
        |   +-input_scan=
        |     +-TableScan(column_list=[KeyValue.Key#1], table=KeyValue, column_index_list=[0])
        +-function_group_list=
          +-AnalyticFunctionGroup
            +-partition_by=
            | +-WindowPartitioning
            |   +-partition_by_list=
            |     +-ColumnRef(type=INT64, column=$partitionby.$partitionbycol1#4)
            +-order_by=
            | +-WindowOrdering
            |   +-order_by_item_list=
            |     +-OrderByItem
            |       +-column_ref=
            |         +-ColumnRef(type=INT64, column=$orderby.$orderbycol1#5)
            +-analytic_function_list=
              +-$analytic1#3 :=
                +-AnalyticFunctionCall(GoogleSQL:sum(INT64) -> INT64)
                  +-ColumnRef(type=INT64, column=KeyValue.Key#1)
                  +-window_frame=
                    +-WindowFrame(frame_unit=RANGE)
                      +-start_expr=
                      | +-WindowFrameExpr(boundary_type=UNBOUNDED PRECEDING)
                      +-end_expr=
                        +-WindowFrameExpr(boundary_type=CURRENT ROW)
",
    );
    assert_eq!(
        upstream("SELECT FIRST_VALUE(Key IGNORE NULLS) OVER (ORDER BY Value) FROM KeyValue"),
        "\
QueryStmt
+-output_column_list=
| +-$analytic.$analytic1#3 AS `$col1` [INT64]
+-query=
  +-ProjectScan
    +-column_list=[$analytic.$analytic1#3]
    +-input_scan=
      +-AnalyticScan
        +-column_list=[KeyValue.Key#1, KeyValue.Value#2, $analytic.$analytic1#3]
        +-input_scan=
        | +-TableScan(column_list=KeyValue.[Key#1, Value#2], table=KeyValue, column_index_list=[0, 1])
        +-function_group_list=
          +-AnalyticFunctionGroup
            +-order_by=
            | +-WindowOrdering
            |   +-order_by_item_list=
            |     +-OrderByItem
            |       +-column_ref=
            |         +-ColumnRef(type=STRING, column=KeyValue.Value#2)
            +-analytic_function_list=
              +-$analytic1#3 :=
                +-AnalyticFunctionCall(GoogleSQL:first_value(INT64) -> INT64)
                  +-ColumnRef(type=INT64, column=KeyValue.Key#1)
                  +-null_handling_modifier=IGNORE_NULLS
                  +-window_frame=
                    +-WindowFrame(frame_unit=RANGE)
                      +-start_expr=
                      | +-WindowFrameExpr(boundary_type=UNBOUNDED PRECEDING)
                      +-end_expr=
                        +-WindowFrameExpr(boundary_type=CURRENT ROW)
",
    );
    assert_eq!(
        upstream("SELECT COUNT(DISTINCT Key) OVER (PARTITION BY Value) FROM KeyValue"),
        "\
QueryStmt
+-output_column_list=
| +-$analytic.$analytic1#3 AS `$col1` [INT64]
+-query=
  +-ProjectScan
    +-column_list=[$analytic.$analytic1#3]
    +-input_scan=
      +-AnalyticScan
        +-column_list=[KeyValue.Key#1, KeyValue.Value#2, $analytic.$analytic1#3]
        +-input_scan=
        | +-TableScan(column_list=KeyValue.[Key#1, Value#2], table=KeyValue, column_index_list=[0, 1])
        +-function_group_list=
          +-AnalyticFunctionGroup
            +-partition_by=
            | +-WindowPartitioning
            |   +-partition_by_list=
            |     +-ColumnRef(type=STRING, column=KeyValue.Value#2)
            +-analytic_function_list=
              +-$analytic1#3 :=
                +-AnalyticFunctionCall(GoogleSQL:count(INT64) -> INT64)
                  +-ColumnRef(type=INT64, column=KeyValue.Key#1)
                  +-distinct=TRUE
                  +-window_frame=
                    +-WindowFrame(frame_unit=ROWS)
                      +-start_expr=
                      | +-WindowFrameExpr(boundary_type=UNBOUNDED PRECEDING)
                      +-end_expr=
                        +-WindowFrameExpr(boundary_type=UNBOUNDED FOLLOWING)
",
    );
    assert_eq!(
        upstream("SELECT SUM(Key) OVER () + 1 FROM KeyValue"),
        "\
QueryStmt
+-output_column_list=
| +-$query.$col1#4 AS `$col1` [INT64]
+-query=
  +-ProjectScan
    +-column_list=[$query.$col1#4]
    +-expr_list=
    | +-$col1#4 :=
    |   +-FunctionCall(GoogleSQL:$add(INT64, INT64) -> INT64)
    |     +-ColumnRef(type=INT64, column=$analytic.$analytic1#3)
    |     +-Literal(type=INT64, value=1)
    +-input_scan=
      +-AnalyticScan
        +-column_list=[KeyValue.Key#1, $analytic.$analytic1#3]
        +-input_scan=
        | +-TableScan(column_list=[KeyValue.Key#1], table=KeyValue, column_index_list=[0])
        +-function_group_list=
          +-AnalyticFunctionGroup
            +-analytic_function_list=
              +-$analytic1#3 :=
                +-AnalyticFunctionCall(GoogleSQL:sum(INT64) -> INT64)
                  +-ColumnRef(type=INT64, column=KeyValue.Key#1)
                  +-window_frame=
                    +-WindowFrame(frame_unit=ROWS)
                      +-start_expr=
                      | +-WindowFrameExpr(boundary_type=UNBOUNDED PRECEDING)
                      +-end_expr=
                        +-WindowFrameExpr(boundary_type=UNBOUNDED FOLLOWING)
",
    );
}

#[test]
fn upstream_format_matches_the_reference_implementation() {
    assert_eq!(
        upstream("SELECT 1 + 2 AS x"),
        "\
QueryStmt
+-output_column_list=
| +-$query.x#1 AS x [INT64]
+-query=
  +-ProjectScan
    +-column_list=[$query.x#1]
    +-expr_list=
    | +-x#1 :=
    |   +-FunctionCall(GoogleSQL:$add(INT64, INT64) -> INT64)
    |     +-Literal(type=INT64, value=1)
    |     +-Literal(type=INT64, value=2)
    +-input_scan=
      +-SingleRowScan
",
    );
    assert_eq!(
        upstream("SELECT 1"),
        "\
QueryStmt
+-output_column_list=
| +-$query.$col1#1 AS `$col1` [INT64]
+-query=
  +-ProjectScan
    +-column_list=[$query.$col1#1]
    +-expr_list=
    | +-$col1#1 := Literal(type=INT64, value=1)
    +-input_scan=
      +-SingleRowScan
",
    );
    assert_eq!(
        upstream("SELECT CAST(Key AS STRING) AS a FROM KeyValue"),
        "\
QueryStmt
+-output_column_list=
| +-$query.a#3 AS a [STRING]
+-query=
  +-ProjectScan
    +-column_list=[$query.a#3]
    +-expr_list=
    | +-a#3 :=
    |   +-Cast(INT64 -> STRING)
    |     +-ColumnRef(type=INT64, column=KeyValue.Key#1)
    +-input_scan=
      +-TableScan(column_list=[KeyValue.Key#1], table=KeyValue, column_index_list=[0])
",
    );
    assert_eq!(
        upstream("SELECT STRUCT(Key AS a, Value AS b).b AS f FROM KeyValue"),
        "\
QueryStmt
+-output_column_list=
| +-$query.f#3 AS f [STRING]
+-query=
  +-ProjectScan
    +-column_list=[$query.f#3]
    +-expr_list=
    | +-f#3 :=
    |   +-GetStructField
    |     +-type=STRING
    |     +-expr=
    |     | +-MakeStruct
    |     |   +-type=STRUCT<a INT64, b STRING>
    |     |   +-field_list=
    |     |     +-ColumnRef(type=INT64, column=KeyValue.Key#1)
    |     |     +-ColumnRef(type=STRING, column=KeyValue.Value#2)
    |     +-field_idx=1
    +-input_scan=
      +-TableScan(column_list=KeyValue.[Key#1, Value#2], table=KeyValue, column_index_list=[0, 1])
",
    );
    assert_eq!(
        upstream(r#"SELECT b"a\nb" AS v, 'q"q' AS w, NULL AS n, CAST(NULL AS STRING) AS m"#),
        "\
QueryStmt
+-output_column_list=
| +-$query.v#1 AS v [BYTES]
| +-$query.w#2 AS w [STRING]
| +-$query.n#3 AS n [INT64]
| +-$query.m#4 AS m [STRING]
+-query=
  +-ProjectScan
    +-column_list=$query.[v#1, w#2, n#3, m#4]
    +-expr_list=
    | +-v#1 := Literal(type=BYTES, value=b\"a\\x0ab\")
    | +-w#2 := Literal(type=STRING, value='q\"q')
    | +-n#3 := Literal(type=INT64, value=NULL)
    | +-m#4 := Literal(type=STRING, value=NULL, has_explicit_type=TRUE)
    +-input_scan=
      +-SingleRowScan
",
    );
}

#[test]
fn upstream_format_matches_the_reference_implementation_for_the_new_fields() {
    assert_eq!(
        upstream("SELECT DATE '2014-01-01' AS d"),
        "\
QueryStmt
+-output_column_list=
| +-$query.d#1 AS d [DATE]
+-query=
  +-ProjectScan
    +-column_list=[$query.d#1]
    +-expr_list=
    | +-d#1 := Literal(type=DATE, value=2014-01-01, has_explicit_type=TRUE)
    +-input_scan=
      +-SingleRowScan
",
    );
    assert_eq!(
        upstream("SELECT DATE '2014-1-1' AS d"),
        upstream("SELECT DATE '2014-01-01' AS d")
    );
    assert!(
        upstream("SELECT SAFE.SUBSTR('abc', 1) AS s").contains(
            "+-FunctionCall({SAFE_ERROR_MODE} GoogleSQL:substr(STRING, INT64, optional(0) INT64) -> STRING)"
        )
    );
    assert_eq!(
        upstream("SELECT CAST(1 AS FLOAT64) AS f"),
        "\
QueryStmt
+-output_column_list=
| +-$query.f#1 AS f [DOUBLE]
+-query=
  +-ProjectScan
    +-column_list=[$query.f#1]
    +-expr_list=
    | +-f#1 := Literal(type=DOUBLE, value=1, has_explicit_type=TRUE)
    +-input_scan=
      +-SingleRowScan
",
    );
    assert_eq!(
        upstream("SELECT CAST([] AS ARRAY<STRING>) AS a"),
        "\
QueryStmt
+-output_column_list=
| +-$query.a#1 AS a [ARRAY<STRING>]
+-query=
  +-ProjectScan
    +-column_list=[$query.a#1]
    +-expr_list=
    | +-a#1 := Literal(type=ARRAY<STRING>, value=[], has_explicit_type=TRUE)
    +-input_scan=
      +-SingleRowScan
",
    );
    assert_eq!(
        upstream("SELECT CAST(STRUCT(Key) AS STRUCT<x INT64>) AS s FROM KeyValue"),
        "\
QueryStmt
+-output_column_list=
| +-$query.s#3 AS s [STRUCT<x INT64>]
+-query=
  +-ProjectScan
    +-column_list=[$query.s#3]
    +-expr_list=
    | +-s#3 :=
    |   +-MakeStruct
    |     +-type=STRUCT<x INT64>
    |     +-field_list=
    |       +-ColumnRef(type=INT64, column=KeyValue.Key#1)
    +-input_scan=
      +-TableScan(column_list=[KeyValue.Key#1], table=KeyValue, column_index_list=[0])
",
    );
}

#[test]
fn upstream_format_matches_the_reference_implementation_over_the_scan_stack() {
    assert_eq!(
        upstream("SELECT Key, Value FROM KeyValue WHERE Key > 5 ORDER BY Value DESC LIMIT 3 OFFSET 1"),
        "\
QueryStmt
+-output_column_list=
| +-KeyValue.Key#1 AS Key [INT64]
| +-KeyValue.Value#2 AS Value [STRING]
+-query=
  +-LimitOffsetScan
    +-column_list=KeyValue.[Key#1, Value#2]
    +-is_ordered=TRUE
    +-input_scan=
    | +-OrderByScan
    |   +-column_list=KeyValue.[Key#1, Value#2]
    |   +-is_ordered=TRUE
    |   +-input_scan=
    |   | +-FilterScan
    |   |   +-column_list=KeyValue.[Key#1, Value#2]
    |   |   +-input_scan=
    |   |   | +-TableScan(column_list=KeyValue.[Key#1, Value#2], table=KeyValue, column_index_list=[0, 1])
    |   |   +-filter_expr=
    |   |     +-FunctionCall(GoogleSQL:$greater(INT64, INT64) -> BOOL)
    |   |       +-ColumnRef(type=INT64, column=KeyValue.Key#1)
    |   |       +-Literal(type=INT64, value=5)
    |   +-order_by_item_list=
    |     +-OrderByItem
    |       +-column_ref=
    |       | +-ColumnRef(type=STRING, column=KeyValue.Value#2)
    |       +-is_descending=TRUE
    +-limit=
    | +-Literal(type=INT64, value=3)
    +-offset=
      +-Literal(type=INT64, value=1)
",
    );
    assert_eq!(
        upstream("SELECT Key FROM KeyValue AS u ORDER BY Value NULLS FIRST"),
        "\
QueryStmt
+-output_column_list=
| +-KeyValue.Key#1 AS Key [INT64]
+-query=
  +-OrderByScan
    +-column_list=[KeyValue.Key#1]
    +-is_ordered=TRUE
    +-input_scan=
    | +-TableScan(column_list=KeyValue.[Key#1, Value#2], table=KeyValue, column_index_list=[0, 1], alias=\"u\")
    +-order_by_item_list=
      +-OrderByItem
        +-column_ref=
        | +-ColumnRef(type=STRING, column=KeyValue.Value#2)
        +-null_order=NULLS_FIRST
",
    );
    assert_eq!(
        upstream("SELECT Key + 2 AS foo FROM KeyValue ORDER BY Key + foo"),
        "\
QueryStmt
+-output_column_list=
| +-$query.foo#3 AS foo [INT64]
+-query=
  +-OrderByScan
    +-column_list=[$query.foo#3]
    +-is_ordered=TRUE
    +-input_scan=
    | +-ProjectScan
    |   +-column_list=[KeyValue.Key#1, $query.foo#3, $orderby.$orderbycol1#4]
    |   +-expr_list=
    |   | +-$orderbycol1#4 :=
    |   |   +-FunctionCall(GoogleSQL:$add(INT64, INT64) -> INT64)
    |   |     +-ColumnRef(type=INT64, column=KeyValue.Key#1)
    |   |     +-ColumnRef(type=INT64, column=$query.foo#3)
    |   +-input_scan=
    |     +-ProjectScan
    |       +-column_list=[KeyValue.Key#1, $query.foo#3]
    |       +-expr_list=
    |       | +-foo#3 :=
    |       |   +-FunctionCall(GoogleSQL:$add(INT64, INT64) -> INT64)
    |       |     +-ColumnRef(type=INT64, column=KeyValue.Key#1)
    |       |     +-Literal(type=INT64, value=2)
    |       +-input_scan=
    |         +-TableScan(column_list=[KeyValue.Key#1], table=KeyValue, column_index_list=[0])
    +-order_by_item_list=
      +-OrderByItem
        +-column_ref=
          +-ColumnRef(type=INT64, column=$orderby.$orderbycol1#4)
",
    );
    assert_eq!(
        upstream("select key+1 as k2 from KeyValue order by 1"),
        "\
QueryStmt
+-output_column_list=
| +-$query.k2#3 AS k2 [INT64]
+-query=
  +-OrderByScan
    +-column_list=[$query.k2#3]
    +-is_ordered=TRUE
    +-input_scan=
    | +-ProjectScan
    |   +-column_list=[KeyValue.Key#1, $query.k2#3]
    |   +-expr_list=
    |   | +-k2#3 :=
    |   |   +-FunctionCall(GoogleSQL:$add(INT64, INT64) -> INT64)
    |   |     +-ColumnRef(type=INT64, column=KeyValue.Key#1)
    |   |     +-Literal(type=INT64, value=1)
    |   +-input_scan=
    |     +-TableScan(column_list=[KeyValue.Key#1], table=KeyValue, column_index_list=[0])
    +-order_by_item_list=
      +-OrderByItem
        +-column_ref=
          +-ColumnRef(type=INT64, column=$query.k2#3)
",
    );
    assert_eq!(
        upstream("select * from KeyValue order by 2, 1"),
        "\
QueryStmt
+-output_column_list=
| +-KeyValue.Key#1 AS Key [INT64]
| +-KeyValue.Value#2 AS Value [STRING]
+-query=
  +-OrderByScan
    +-column_list=KeyValue.[Key#1, Value#2]
    +-is_ordered=TRUE
    +-input_scan=
    | +-TableScan(column_list=KeyValue.[Key#1, Value#2], table=KeyValue, column_index_list=[0, 1])
    +-order_by_item_list=
      +-OrderByItem
      | +-column_ref=
      |   +-ColumnRef(type=STRING, column=KeyValue.Value#2)
      +-OrderByItem
        +-column_ref=
          +-ColumnRef(type=INT64, column=KeyValue.Key#1)
",
    );
    assert_eq!(
        upstream("select key, sum(key) s from KeyValue group by 1 order by 2"),
        "\
QueryStmt
+-output_column_list=
| +-$groupby.key#4 AS key [INT64]
| +-$aggregate.s#3 AS s [INT64]
+-query=
  +-OrderByScan
    +-column_list=[$groupby.key#4, $aggregate.s#3]
    +-is_ordered=TRUE
    +-input_scan=
    | +-AggregateScan
    |   +-column_list=[$groupby.key#4, $aggregate.s#3]
    |   +-input_scan=
    |   | +-TableScan(column_list=[KeyValue.Key#1], table=KeyValue, column_index_list=[0])
    |   +-group_by_list=
    |   | +-key#4 := ColumnRef(type=INT64, column=KeyValue.Key#1)
    |   +-aggregate_list=
    |     +-s#3 :=
    |       +-AggregateFunctionCall(GoogleSQL:sum(INT64) -> INT64)
    |         +-ColumnRef(type=INT64, column=KeyValue.Key#1)
    +-order_by_item_list=
      +-OrderByItem
        +-column_ref=
          +-ColumnRef(type=INT64, column=$aggregate.s#3)
",
    );
}

#[test]
fn upstream_format_matches_the_reference_implementation_over_aggregation() {
    assert_eq!(
        upstream("SELECT COUNT(*) FROM KeyValue"),
        "\
QueryStmt
+-output_column_list=
| +-$aggregate.$agg1#3 AS `$col1` [INT64]
+-query=
  +-ProjectScan
    +-column_list=[$aggregate.$agg1#3]
    +-input_scan=
      +-AggregateScan
        +-column_list=[$aggregate.$agg1#3]
        +-input_scan=
        | +-TableScan(table=KeyValue)
        +-aggregate_list=
          +-$agg1#3 := AggregateFunctionCall(GoogleSQL:$count_star() -> INT64)
",
    );
    assert_eq!(
        upstream("SELECT Key, COUNT(*) FROM KeyValue GROUP BY Key"),
        "\
QueryStmt
+-output_column_list=
| +-$groupby.Key#4 AS Key [INT64]
| +-$aggregate.$agg1#3 AS `$col2` [INT64]
+-query=
  +-ProjectScan
    +-column_list=[$groupby.Key#4, $aggregate.$agg1#3]
    +-input_scan=
      +-AggregateScan
        +-column_list=[$groupby.Key#4, $aggregate.$agg1#3]
        +-input_scan=
        | +-TableScan(column_list=[KeyValue.Key#1], table=KeyValue, column_index_list=[0])
        +-group_by_list=
        | +-Key#4 := ColumnRef(type=INT64, column=KeyValue.Key#1)
        +-aggregate_list=
          +-$agg1#3 := AggregateFunctionCall(GoogleSQL:$count_star() -> INT64)
",
    );
    assert_eq!(
        upstream("SELECT SUM(Key), Key FROM KeyValue GROUP BY Key"),
        "\
QueryStmt
+-output_column_list=
| +-$aggregate.$agg1#3 AS `$col1` [INT64]
| +-$groupby.Key#4 AS Key [INT64]
+-query=
  +-ProjectScan
    +-column_list=[$aggregate.$agg1#3, $groupby.Key#4]
    +-input_scan=
      +-AggregateScan
        +-column_list=[$groupby.Key#4, $aggregate.$agg1#3]
        +-input_scan=
        | +-TableScan(column_list=[KeyValue.Key#1], table=KeyValue, column_index_list=[0])
        +-group_by_list=
        | +-Key#4 := ColumnRef(type=INT64, column=KeyValue.Key#1)
        +-aggregate_list=
          +-$agg1#3 :=
            +-AggregateFunctionCall(GoogleSQL:sum(INT64) -> INT64)
              +-ColumnRef(type=INT64, column=KeyValue.Key#1)
",
    );
    assert_eq!(
        upstream("SELECT Key + COUNT(*) FROM KeyValue GROUP BY Key"),
        "\
QueryStmt
+-output_column_list=
| +-$query.$col1#5 AS `$col1` [INT64]
+-query=
  +-ProjectScan
    +-column_list=[$query.$col1#5]
    +-expr_list=
    | +-$col1#5 :=
    |   +-FunctionCall(GoogleSQL:$add(INT64, INT64) -> INT64)
    |     +-ColumnRef(type=INT64, column=$groupby.Key#4)
    |     +-ColumnRef(type=INT64, column=$aggregate.$agg1#3)
    +-input_scan=
      +-AggregateScan
        +-column_list=[$groupby.Key#4, $aggregate.$agg1#3]
        +-input_scan=
        | +-TableScan(column_list=[KeyValue.Key#1], table=KeyValue, column_index_list=[0])
        +-group_by_list=
        | +-Key#4 := ColumnRef(type=INT64, column=KeyValue.Key#1)
        +-aggregate_list=
          +-$agg1#3 := AggregateFunctionCall(GoogleSQL:$count_star() -> INT64)
",
    );
    assert_eq!(
        upstream("SELECT Key + 1 FROM KeyValue GROUP BY Key + 1"),
        "\
QueryStmt
+-output_column_list=
| +-$groupby.$groupbycol1#3 AS `$col1` [INT64]
+-query=
  +-ProjectScan
    +-column_list=[$groupby.$groupbycol1#3]
    +-input_scan=
      +-AggregateScan
        +-column_list=[$groupby.$groupbycol1#3]
        +-input_scan=
        | +-TableScan(column_list=[KeyValue.Key#1], table=KeyValue, column_index_list=[0])
        +-group_by_list=
          +-$groupbycol1#3 :=
            +-FunctionCall(GoogleSQL:$add(INT64, INT64) -> INT64)
              +-ColumnRef(type=INT64, column=KeyValue.Key#1)
              +-Literal(type=INT64, value=1)
",
    );
    assert_eq!(
        upstream("SELECT Key, COUNT(*) FROM KeyValue GROUP BY Key HAVING COUNT(*) > 1"),
        "\
QueryStmt
+-output_column_list=
| +-$groupby.Key#4 AS Key [INT64]
| +-$aggregate.$agg1#3 AS `$col2` [INT64]
+-query=
  +-ProjectScan
    +-column_list=[$groupby.Key#4, $aggregate.$agg1#3]
    +-input_scan=
      +-FilterScan
        +-column_list=[$groupby.Key#4, $aggregate.$agg1#3, $aggregate.$agg2#5]
        +-input_scan=
        | +-AggregateScan
        |   +-column_list=[$groupby.Key#4, $aggregate.$agg1#3, $aggregate.$agg2#5]
        |   +-input_scan=
        |   | +-TableScan(column_list=[KeyValue.Key#1], table=KeyValue, column_index_list=[0])
        |   +-group_by_list=
        |   | +-Key#4 := ColumnRef(type=INT64, column=KeyValue.Key#1)
        |   +-aggregate_list=
        |     +-$agg1#3 := AggregateFunctionCall(GoogleSQL:$count_star() -> INT64)
        |     +-$agg2#5 := AggregateFunctionCall(GoogleSQL:$count_star() -> INT64)
        +-filter_expr=
          +-FunctionCall(GoogleSQL:$greater(INT64, INT64) -> BOOL)
            +-ColumnRef(type=INT64, column=$aggregate.$agg2#5)
            +-Literal(type=INT64, value=1)
",
    );
    assert_eq!(
        upstream("SELECT 1 FROM KeyValue GROUP BY Key HAVING COUNT(*) > 0"),
        "\
QueryStmt
+-output_column_list=
| +-$query.$col1#4 AS `$col1` [INT64]
+-query=
  +-ProjectScan
    +-column_list=[$query.$col1#4]
    +-input_scan=
      +-FilterScan
        +-column_list=[$query.$col1#4, $aggregate.$agg1#5]
        +-input_scan=
        | +-ProjectScan
        |   +-column_list=[$query.$col1#4, $aggregate.$agg1#5]
        |   +-expr_list=
        |   | +-$col1#4 := Literal(type=INT64, value=1)
        |   +-input_scan=
        |     +-AggregateScan
        |       +-column_list=[$aggregate.$agg1#5]
        |       +-input_scan=
        |       | +-TableScan(column_list=[KeyValue.Key#1], table=KeyValue, column_index_list=[0])
        |       +-group_by_list=
        |       | +-Key#3 := ColumnRef(type=INT64, column=KeyValue.Key#1)
        |       +-aggregate_list=
        |         +-$agg1#5 := AggregateFunctionCall(GoogleSQL:$count_star() -> INT64)
        +-filter_expr=
          +-FunctionCall(GoogleSQL:$greater(INT64, INT64) -> BOOL)
            +-ColumnRef(type=INT64, column=$aggregate.$agg1#5)
            +-Literal(type=INT64, value=0)
",
    );
    assert_eq!(
        upstream("SELECT AVG(Key) AS a, MIN(Value) AS b, COUNT(DISTINCT Key) AS c FROM KeyValue"),
        "\
QueryStmt
+-output_column_list=
| +-$aggregate.a#3 AS a [DOUBLE]
| +-$aggregate.b#4 AS b [STRING]
| +-$aggregate.c#5 AS c [INT64]
+-query=
  +-ProjectScan
    +-column_list=$aggregate.[a#3, b#4, c#5]
    +-input_scan=
      +-AggregateScan
        +-column_list=$aggregate.[a#3, b#4, c#5]
        +-input_scan=
        | +-TableScan(column_list=KeyValue.[Key#1, Value#2], table=KeyValue, column_index_list=[0, 1])
        +-aggregate_list=
          +-a#3 :=
          | +-AggregateFunctionCall(GoogleSQL:avg(INT64) -> DOUBLE)
          |   +-ColumnRef(type=INT64, column=KeyValue.Key#1)
          +-b#4 :=
          | +-AggregateFunctionCall(GoogleSQL:min(STRING) -> STRING)
          |   +-ColumnRef(type=STRING, column=KeyValue.Value#2)
          +-c#5 :=
            +-AggregateFunctionCall(GoogleSQL:count(INT64) -> INT64)
              +-ColumnRef(type=INT64, column=KeyValue.Key#1)
              +-distinct=TRUE
",
    );
    assert_eq!(
        upstream("SELECT Key, COUNT(*) AS n FROM KeyValue GROUP BY Key ORDER BY n DESC"),
        "\
QueryStmt
+-output_column_list=
| +-$groupby.Key#4 AS Key [INT64]
| +-$aggregate.n#3 AS n [INT64]
+-query=
  +-OrderByScan
    +-column_list=[$groupby.Key#4, $aggregate.n#3]
    +-is_ordered=TRUE
    +-input_scan=
    | +-AggregateScan
    |   +-column_list=[$groupby.Key#4, $aggregate.n#3]
    |   +-input_scan=
    |   | +-TableScan(column_list=[KeyValue.Key#1], table=KeyValue, column_index_list=[0])
    |   +-group_by_list=
    |   | +-Key#4 := ColumnRef(type=INT64, column=KeyValue.Key#1)
    |   +-aggregate_list=
    |     +-n#3 := AggregateFunctionCall(GoogleSQL:$count_star() -> INT64)
    +-order_by_item_list=
      +-OrderByItem
        +-column_ref=
        | +-ColumnRef(type=INT64, column=$aggregate.n#3)
        +-is_descending=TRUE
",
    );
    assert_eq!(
        upstream("SELECT COUNT(*) FROM (SELECT Key FROM KeyValue GROUP BY Key)"),
        "\
QueryStmt
+-output_column_list=
| +-$aggregate.$agg1#4 AS `$col1` [INT64]
+-query=
  +-ProjectScan
    +-column_list=[$aggregate.$agg1#4]
    +-input_scan=
      +-AggregateScan
        +-column_list=[$aggregate.$agg1#4]
        +-input_scan=
        | +-ProjectScan
        |   +-column_list=[$groupby.Key#3]
        |   +-input_scan=
        |     +-AggregateScan
        |       +-column_list=[$groupby.Key#3]
        |       +-input_scan=
        |       | +-TableScan(column_list=[KeyValue.Key#1], table=KeyValue, column_index_list=[0])
        |       +-group_by_list=
        |         +-Key#3 := ColumnRef(type=INT64, column=KeyValue.Key#1)
        +-aggregate_list=
          +-$agg1#4 := AggregateFunctionCall(GoogleSQL:$count_star() -> INT64)
",
    );
    assert_eq!(
        upstream(
            "SELECT SUM(Key) FROM KeyValue WHERE Key > 1 GROUP BY Value \
             HAVING SUM(Key) > 0 ORDER BY Value LIMIT 2"
        ),
        "\
QueryStmt
+-output_column_list=
| +-$aggregate.$agg1#3 AS `$col1` [INT64]
+-query=
  +-LimitOffsetScan
    +-column_list=[$aggregate.$agg1#3]
    +-is_ordered=TRUE
    +-input_scan=
    | +-OrderByScan
    |   +-column_list=[$aggregate.$agg1#3]
    |   +-is_ordered=TRUE
    |   +-input_scan=
    |   | +-FilterScan
    |   |   +-column_list=[$groupby.Value#4, $aggregate.$agg1#3, $aggregate.$agg2#5]
    |   |   +-input_scan=
    |   |   | +-AggregateScan
    |   |   |   +-column_list=[$groupby.Value#4, $aggregate.$agg1#3, $aggregate.$agg2#5]
    |   |   |   +-input_scan=
    |   |   |   | +-FilterScan
    |   |   |   |   +-column_list=KeyValue.[Key#1, Value#2]
    |   |   |   |   +-input_scan=
    |   |   |   |   | +-TableScan(column_list=KeyValue.[Key#1, Value#2], table=KeyValue, column_index_list=[0, 1])
    |   |   |   |   +-filter_expr=
    |   |   |   |     +-FunctionCall(GoogleSQL:$greater(INT64, INT64) -> BOOL)
    |   |   |   |       +-ColumnRef(type=INT64, column=KeyValue.Key#1)
    |   |   |   |       +-Literal(type=INT64, value=1)
    |   |   |   +-group_by_list=
    |   |   |   | +-Value#4 := ColumnRef(type=STRING, column=KeyValue.Value#2)
    |   |   |   +-aggregate_list=
    |   |   |     +-$agg1#3 :=
    |   |   |     | +-AggregateFunctionCall(GoogleSQL:sum(INT64) -> INT64)
    |   |   |     |   +-ColumnRef(type=INT64, column=KeyValue.Key#1)
    |   |   |     +-$agg2#5 :=
    |   |   |       +-AggregateFunctionCall(GoogleSQL:sum(INT64) -> INT64)
    |   |   |         +-ColumnRef(type=INT64, column=KeyValue.Key#1)
    |   |   +-filter_expr=
    |   |     +-FunctionCall(GoogleSQL:$greater(INT64, INT64) -> BOOL)
    |   |       +-ColumnRef(type=INT64, column=$aggregate.$agg2#5)
    |   |       +-Literal(type=INT64, value=0)
    |   +-order_by_item_list=
    |     +-OrderByItem
    |       +-column_ref=
    |         +-ColumnRef(type=STRING, column=$groupby.Value#4)
    +-limit=
      +-Literal(type=INT64, value=2)
",
    );
    assert_eq!(
        upstream("SELECT Key FROM KeyValue GROUP BY 1"),
        "\
QueryStmt
+-output_column_list=
| +-$groupby.Key#3 AS Key [INT64]
+-query=
  +-ProjectScan
    +-column_list=[$groupby.Key#3]
    +-input_scan=
      +-AggregateScan
        +-column_list=[$groupby.Key#3]
        +-input_scan=
        | +-TableScan(column_list=[KeyValue.Key#1], table=KeyValue, column_index_list=[0])
        +-group_by_list=
          +-Key#3 := ColumnRef(type=INT64, column=KeyValue.Key#1)
",
    );
}

#[test]
fn upstream_format_matches_the_reference_implementation_over_joins() {
    assert_eq!(
        upstream("SELECT kv1.Key, kv2.Value FROM KeyValue kv1 JOIN KeyValue kv2 ON kv1.Key = kv2.Key"),
        "\
QueryStmt
+-output_column_list=
| +-KeyValue.Key#1 AS Key [INT64]
| +-KeyValue.Value#4 AS Value [STRING]
+-query=
  +-ProjectScan
    +-column_list=KeyValue.[Key#1, Value#4]
    +-input_scan=
      +-JoinScan
        +-column_list=KeyValue.[Key#1, Key#3, Value#4]
        +-left_scan=
        | +-TableScan(column_list=[KeyValue.Key#1], table=KeyValue, column_index_list=[0], alias=\"kv1\")
        +-right_scan=
        | +-TableScan(column_list=KeyValue.[Key#3, Value#4], table=KeyValue, column_index_list=[0, 1], alias=\"kv2\")
        +-join_expr=
          +-FunctionCall(GoogleSQL:$equal(INT64, INT64) -> BOOL)
            +-ColumnRef(type=INT64, column=KeyValue.Key#1)
            +-ColumnRef(type=INT64, column=KeyValue.Key#3)
",
    );
    assert_eq!(
        upstream("SELECT * FROM KeyValue kv1 LEFT JOIN KeyValue kv2 ON TRUE"),
        "\
QueryStmt
+-output_column_list=
| +-KeyValue.Key#1 AS Key [INT64]
| +-KeyValue.Value#2 AS Value [STRING]
| +-KeyValue.Key#3 AS Key [INT64]
| +-KeyValue.Value#4 AS Value [STRING]
+-query=
  +-ProjectScan
    +-column_list=KeyValue.[Key#1, Value#2, Key#3, Value#4]
    +-input_scan=
      +-JoinScan
        +-column_list=KeyValue.[Key#1, Value#2, Key#3, Value#4]
        +-join_type=LEFT
        +-left_scan=
        | +-TableScan(column_list=KeyValue.[Key#1, Value#2], table=KeyValue, column_index_list=[0, 1], alias=\"kv1\")
        +-right_scan=
        | +-TableScan(column_list=KeyValue.[Key#3, Value#4], table=KeyValue, column_index_list=[0, 1], alias=\"kv2\")
        +-join_expr=
          +-Literal(type=BOOL, value=true)
",
    );
    assert_eq!(
        upstream("SELECT 1 FROM KeyValue kv1 CROSS JOIN (KeyValue kv2 CROSS JOIN KeyValue kv3)"),
        "\
QueryStmt
+-output_column_list=
| +-$query.$col1#7 AS `$col1` [INT64]
+-query=
  +-ProjectScan
    +-column_list=[$query.$col1#7]
    +-expr_list=
    | +-$col1#7 := Literal(type=INT64, value=1)
    +-input_scan=
      +-JoinScan
        +-left_scan=
        | +-TableScan(table=KeyValue, alias=\"kv1\")
        +-right_scan=
          +-JoinScan
            +-left_scan=
            | +-TableScan(table=KeyValue, alias=\"kv2\")
            +-right_scan=
              +-TableScan(table=KeyValue, alias=\"kv3\")
",
    );
    assert_eq!(
        upstream(
            "SELECT 1 FROM KeyValue a JOIN KeyValue b JOIN KeyValue c \
             ON b.Key = c.Key ON a.Key = b.Key"
        ),
        "\
QueryStmt
+-output_column_list=
| +-$query.$col1#7 AS `$col1` [INT64]
+-query=
  +-ProjectScan
    +-column_list=[$query.$col1#7]
    +-expr_list=
    | +-$col1#7 := Literal(type=INT64, value=1)
    +-input_scan=
      +-JoinScan
        +-column_list=KeyValue.[Key#1, Key#3, Key#5]
        +-left_scan=
        | +-TableScan(column_list=[KeyValue.Key#1], table=KeyValue, column_index_list=[0], alias=\"a\")
        +-right_scan=
        | +-JoinScan
        |   +-column_list=KeyValue.[Key#3, Key#5]
        |   +-left_scan=
        |   | +-TableScan(column_list=[KeyValue.Key#3], table=KeyValue, column_index_list=[0], alias=\"b\")
        |   +-right_scan=
        |   | +-TableScan(column_list=[KeyValue.Key#5], table=KeyValue, column_index_list=[0], alias=\"c\")
        |   +-join_expr=
        |     +-FunctionCall(GoogleSQL:$equal(INT64, INT64) -> BOOL)
        |       +-ColumnRef(type=INT64, column=KeyValue.Key#3)
        |       +-ColumnRef(type=INT64, column=KeyValue.Key#5)
        +-join_expr=
          +-FunctionCall(GoogleSQL:$equal(INT64, INT64) -> BOOL)
            +-ColumnRef(type=INT64, column=KeyValue.Key#1)
            +-ColumnRef(type=INT64, column=KeyValue.Key#3)
",
    );
    assert_eq!(
        upstream(
            "SELECT kv3.Value FROM KeyValue kv1, KeyValue kv2, KeyValue kv3 \
             WHERE kv1.Key = kv2.Key ORDER BY kv3.Value LIMIT 2"
        ),
        "\
QueryStmt
+-output_column_list=
| +-KeyValue.Value#6 AS Value [STRING]
+-query=
  +-LimitOffsetScan
    +-column_list=[KeyValue.Value#6]
    +-is_ordered=TRUE
    +-input_scan=
    | +-OrderByScan
    |   +-column_list=[KeyValue.Value#6]
    |   +-is_ordered=TRUE
    |   +-input_scan=
    |   | +-FilterScan
    |   |   +-column_list=KeyValue.[Key#1, Key#3, Value#6]
    |   |   +-input_scan=
    |   |   | +-JoinScan
    |   |   |   +-column_list=KeyValue.[Key#1, Key#3, Value#6]
    |   |   |   +-left_scan=
    |   |   |   | +-JoinScan
    |   |   |   |   +-column_list=KeyValue.[Key#1, Key#3]
    |   |   |   |   +-left_scan=
    |   |   |   |   | +-TableScan(column_list=[KeyValue.Key#1], table=KeyValue, column_index_list=[0], alias=\"kv1\")
    |   |   |   |   +-right_scan=
    |   |   |   |     +-TableScan(column_list=[KeyValue.Key#3], table=KeyValue, column_index_list=[0], alias=\"kv2\")
    |   |   |   +-right_scan=
    |   |   |     +-TableScan(column_list=[KeyValue.Value#6], table=KeyValue, column_index_list=[1], alias=\"kv3\")
    |   |   +-filter_expr=
    |   |     +-FunctionCall(GoogleSQL:$equal(INT64, INT64) -> BOOL)
    |   |       +-ColumnRef(type=INT64, column=KeyValue.Key#1)
    |   |       +-ColumnRef(type=INT64, column=KeyValue.Key#3)
    |   +-order_by_item_list=
    |     +-OrderByItem
    |       +-column_ref=
    |         +-ColumnRef(type=STRING, column=KeyValue.Value#6)
    +-limit=
      +-Literal(type=INT64, value=2)
",
    );
}

#[test]
fn upstream_format_matches_the_reference_implementation_over_table_subqueries() {
    assert_eq!(
        upstream("SELECT a FROM (SELECT 1 AS a) x"),
        "\
QueryStmt
+-output_column_list=
| +-x.a#1 AS a [INT64]
+-query=
  +-ProjectScan
    +-column_list=[x.a#1]
    +-input_scan=
      +-ProjectScan
        +-column_list=[x.a#1]
        +-expr_list=
        | +-a#1 := Literal(type=INT64, value=1)
        +-input_scan=
          +-SingleRowScan
",
    );
    assert_eq!(
        upstream("SELECT 1 FROM (SELECT 1 AS a) t, (SELECT 2 AS b)"),
        "\
QueryStmt
+-output_column_list=
| +-$query.$col1#3 AS `$col1` [INT64]
+-query=
  +-ProjectScan
    +-column_list=[$query.$col1#3]
    +-expr_list=
    | +-$col1#3 := Literal(type=INT64, value=1)
    +-input_scan=
      +-JoinScan
        +-column_list=[t.a#1, $subquery1.b#2]
        +-left_scan=
        | +-ProjectScan
        |   +-column_list=[t.a#1]
        |   +-expr_list=
        |   | +-a#1 := Literal(type=INT64, value=1)
        |   +-input_scan=
        |     +-SingleRowScan
        +-right_scan=
          +-ProjectScan
            +-column_list=[$subquery1.b#2]
            +-expr_list=
            | +-b#2 := Literal(type=INT64, value=2)
            +-input_scan=
              +-SingleRowScan
",
    );
    assert_eq!(
        upstream("SELECT 1 FROM (SELECT Key FROM KeyValue ORDER BY Key LIMIT 1)"),
        "\
QueryStmt
+-output_column_list=
| +-$query.$col1#3 AS `$col1` [INT64]
+-query=
  +-ProjectScan
    +-column_list=[$query.$col1#3]
    +-expr_list=
    | +-$col1#3 := Literal(type=INT64, value=1)
    +-input_scan=
      +-LimitOffsetScan
        +-column_list=[KeyValue.Key#1]
        +-input_scan=
        | +-OrderByScan
        |   +-column_list=[KeyValue.Key#1]
        |   +-is_ordered=TRUE
        |   +-input_scan=
        |   | +-TableScan(column_list=[KeyValue.Key#1], table=KeyValue, column_index_list=[0])
        |   +-order_by_item_list=
        |     +-OrderByItem
        |       +-column_ref=
        |         +-ColumnRef(type=INT64, column=KeyValue.Key#1)
        +-limit=
          +-Literal(type=INT64, value=1)
",
    );
    assert_eq!(
        upstream("SELECT k FROM (SELECT Key AS k FROM KeyValue) t WHERE t.k > 1"),
        "\
QueryStmt
+-output_column_list=
| +-KeyValue.Key#1 AS k [INT64]
+-query=
  +-ProjectScan
    +-column_list=[KeyValue.Key#1]
    +-input_scan=
      +-FilterScan
        +-column_list=[KeyValue.Key#1]
        +-input_scan=
        | +-ProjectScan
        |   +-column_list=[KeyValue.Key#1]
        |   +-input_scan=
        |     +-TableScan(column_list=[KeyValue.Key#1], table=KeyValue, column_index_list=[0])
        +-filter_expr=
          +-FunctionCall(GoogleSQL:$greater(INT64, INT64) -> BOOL)
            +-ColumnRef(type=INT64, column=KeyValue.Key#1)
            +-Literal(type=INT64, value=1)
",
    );
}

#[test]
fn upstream_format_matches_the_reference_implementation_over_tablesample() {
    assert_eq!(
        upstream("SELECT Value FROM KeyValue TABLESAMPLE SYSTEM (5 PERCENT)"),
        "\
QueryStmt
+-output_column_list=
| +-KeyValue.Value#2 AS Value [STRING]
+-query=
  +-ProjectScan
    +-column_list=[KeyValue.Value#2]
    +-input_scan=
      +-SampleScan
        +-column_list=[KeyValue.Value#2]
        +-input_scan=
        | +-TableScan(column_list=[KeyValue.Value#2], table=KeyValue, column_index_list=[1])
        +-method=\"system\"
        +-size=
        | +-Literal(type=INT64, value=5)
        +-unit=PERCENT
"
    );
}

#[test]
fn upstream_format_matches_the_reference_implementation_over_with_clauses() {
    assert_eq!(
        upstream("WITH q AS (SELECT Key, Value FROM KeyValue) SELECT Key FROM q"),
        "\
QueryStmt
+-output_column_list=
| +-q.Key#3 AS Key [INT64]
+-query=
  +-WithScan
    +-column_list=[q.Key#3]
    +-with_entry_list=
    | +-WithEntry
    |   +-with_query_name=\"q\"
    |   +-with_subquery=
    |     +-ProjectScan
    |       +-column_list=KeyValue.[Key#1, Value#2]
    |       +-input_scan=
    |         +-TableScan(column_list=KeyValue.[Key#1, Value#2], table=KeyValue, column_index_list=[0, 1])
    +-query=
      +-ProjectScan
        +-column_list=[q.Key#3]
        +-input_scan=
          +-WithRefScan(column_list=q.[Key#3, Value#4], with_query_name=\"q\")
",
    );
    assert_eq!(
        upstream("WITH q AS (SELECT 1 AS a) SELECT * FROM q x, q y"),
        "\
QueryStmt
+-output_column_list=
| +-q.a#2 AS a [INT64]
| +-q.a#3 AS a [INT64]
+-query=
  +-WithScan
    +-column_list=q.[a#2, a#3]
    +-with_entry_list=
    | +-WithEntry
    |   +-with_query_name=\"q\"
    |   +-with_subquery=
    |     +-ProjectScan
    |       +-column_list=[q.a#1]
    |       +-expr_list=
    |       | +-a#1 := Literal(type=INT64, value=1)
    |       +-input_scan=
    |         +-SingleRowScan
    +-query=
      +-ProjectScan
        +-column_list=q.[a#2, a#3]
        +-input_scan=
          +-JoinScan
            +-column_list=q.[a#2, a#3]
            +-left_scan=
            | +-WithRefScan(column_list=[q.a#2], with_query_name=\"q\")
            +-right_scan=
              +-WithRefScan(column_list=[q.a#3], with_query_name=\"q\")
",
    );
    assert_eq!(
        upstream("WITH q AS (SELECT Key FROM KeyValue), r AS (SELECT Key FROM q) SELECT * FROM r"),
        "\
QueryStmt
+-output_column_list=
| +-r.Key#4 AS Key [INT64]
+-query=
  +-WithScan
    +-column_list=[r.Key#4]
    +-with_entry_list=
    | +-WithEntry
    | | +-with_query_name=\"q\"
    | | +-with_subquery=
    | |   +-ProjectScan
    | |     +-column_list=[KeyValue.Key#1]
    | |     +-input_scan=
    | |       +-TableScan(column_list=[KeyValue.Key#1], table=KeyValue, column_index_list=[0])
    | +-WithEntry
    |   +-with_query_name=\"r\"
    |   +-with_subquery=
    |     +-ProjectScan
    |       +-column_list=[q.Key#3]
    |       +-input_scan=
    |         +-WithRefScan(column_list=[q.Key#3], with_query_name=\"q\")
    +-query=
      +-ProjectScan
        +-column_list=[r.Key#4]
        +-input_scan=
          +-WithRefScan(column_list=[r.Key#4], with_query_name=\"r\")
",
    );
    assert_eq!(
        upstream(
            "WITH q AS (SELECT 1 AS a) SELECT * FROM (WITH q AS (SELECT 2 AS b) SELECT * FROM q)"
        ),
        "\
QueryStmt
+-output_column_list=
| +-q_1.b#3 AS b [INT64]
+-query=
  +-WithScan
    +-column_list=[q_1.b#3]
    +-with_entry_list=
    | +-WithEntry
    |   +-with_query_name=\"q\"
    |   +-with_subquery=
    |     +-ProjectScan
    |       +-column_list=[q.a#1]
    |       +-expr_list=
    |       | +-a#1 := Literal(type=INT64, value=1)
    |       +-input_scan=
    |         +-SingleRowScan
    +-query=
      +-ProjectScan
        +-column_list=[q_1.b#3]
        +-input_scan=
          +-WithScan
            +-column_list=[q_1.b#3]
            +-with_entry_list=
            | +-WithEntry
            |   +-with_query_name=\"q_1\"
            |   +-with_subquery=
            |     +-ProjectScan
            |       +-column_list=[q.b#2]
            |       +-expr_list=
            |       | +-b#2 := Literal(type=INT64, value=2)
            |       +-input_scan=
            |         +-SingleRowScan
            +-query=
              +-ProjectScan
                +-column_list=[q_1.b#3]
                +-input_scan=
                  +-WithRefScan(column_list=[q_1.b#3], with_query_name=\"q_1\")
",
    );
    assert_eq!(
        upstream("WITH q AS (SELECT 1 AS a) SELECT * FROM q ORDER BY a"),
        "\
QueryStmt
+-output_column_list=
| +-q.a#2 AS a [INT64]
+-query=
  +-WithScan
    +-column_list=[q.a#2]
    +-is_ordered=TRUE
    +-with_entry_list=
    | +-WithEntry
    |   +-with_query_name=\"q\"
    |   +-with_subquery=
    |     +-ProjectScan
    |       +-column_list=[q.a#1]
    |       +-expr_list=
    |       | +-a#1 := Literal(type=INT64, value=1)
    |       +-input_scan=
    |         +-SingleRowScan
    +-query=
      +-OrderByScan
        +-column_list=[q.a#2]
        +-is_ordered=TRUE
        +-input_scan=
        | +-WithRefScan(column_list=[q.a#2], with_query_name=\"q\")
        +-order_by_item_list=
          +-OrderByItem
            +-column_ref=
              +-ColumnRef(type=INT64, column=q.a#2)
",
    );
    assert_eq!(
        upstream("SELECT * FROM (WITH q AS (SELECT 1 AS a) SELECT * FROM q ORDER BY a) t"),
        "\
QueryStmt
+-output_column_list=
| +-q.a#2 AS a [INT64]
+-query=
  +-ProjectScan
    +-column_list=[q.a#2]
    +-input_scan=
      +-WithScan
        +-column_list=[q.a#2]
        +-with_entry_list=
        | +-WithEntry
        |   +-with_query_name=\"q\"
        |   +-with_subquery=
        |     +-ProjectScan
        |       +-column_list=[q.a#1]
        |       +-expr_list=
        |       | +-a#1 := Literal(type=INT64, value=1)
        |       +-input_scan=
        |         +-SingleRowScan
        +-query=
          +-OrderByScan
            +-column_list=[q.a#2]
            +-is_ordered=TRUE
            +-input_scan=
            | +-WithRefScan(column_list=[q.a#2], with_query_name=\"q\")
            +-order_by_item_list=
              +-OrderByItem
                +-column_ref=
                  +-ColumnRef(type=INT64, column=q.a#2)
",
    );
    assert_eq!(
        upstream("WITH q AS (SELECT Key, Key FROM KeyValue) SELECT * FROM q"),
        "\
QueryStmt
+-output_column_list=
| +-q.Key#4 AS Key [INT64]
| +-q.Key#4 AS Key [INT64]
+-query=
  +-WithScan
    +-column_list=q.[Key#4, Key#4]
    +-with_entry_list=
    | +-WithEntry
    |   +-with_query_name=\"q\"
    |   +-with_subquery=
    |     +-ProjectScan
    |       +-column_list=KeyValue.[Key#1, Key#1]
    |       +-input_scan=
    |         +-TableScan(column_list=[KeyValue.Key#1], table=KeyValue, column_index_list=[0])
    +-query=
      +-ProjectScan
        +-column_list=q.[Key#4, Key#4]
        +-input_scan=
          +-WithRefScan(column_list=q.[Key#3, Key#4], with_query_name=\"q\")
",
    );
}

#[test]
fn upstream_format_renders_the_set_operation_and_subquery_nodes() {
    assert_eq!(
        upstream("SELECT 1 UNION ALL SELECT 2"),
        "\
QueryStmt
+-output_column_list=
| +-$union_all.$col1#3 AS `$col1` [INT64]
+-query=
  +-SetOperationScan
    +-column_list=[$union_all.$col1#3]
    +-op_type=UNION_ALL
    +-input_item_list=
      +-SetOperationItem
      | +-scan=
      | | +-ProjectScan
      | |   +-column_list=[$union_all1.$col1#1]
      | |   +-expr_list=
      | |   | +-$col1#1 := Literal(type=INT64, value=1)
      | |   +-input_scan=
      | |     +-SingleRowScan
      | +-output_column_list=[$union_all1.$col1#1]
      +-SetOperationItem
        +-scan=
        | +-ProjectScan
        |   +-column_list=[$union_all2.$col1#2]
        |   +-expr_list=
        |   | +-$col1#2 := Literal(type=INT64, value=2)
        |   +-input_scan=
        |     +-SingleRowScan
        +-output_column_list=[$union_all2.$col1#2]
",
    );
    assert_eq!(
        upstream("select key from KeyValue union all select key from KeyValue order by 1"),
        "\
QueryStmt
+-output_column_list=
| +-$union_all.key#5 AS key [INT64]
+-query=
  +-OrderByScan
    +-column_list=[$union_all.key#5]
    +-is_ordered=TRUE
    +-input_scan=
    | +-SetOperationScan
    |   +-column_list=[$union_all.key#5]
    |   +-op_type=UNION_ALL
    |   +-input_item_list=
    |     +-SetOperationItem
    |     | +-scan=
    |     | | +-ProjectScan
    |     | |   +-column_list=[KeyValue.Key#1]
    |     | |   +-input_scan=
    |     | |     +-TableScan(column_list=[KeyValue.Key#1], table=KeyValue, column_index_list=[0])
    |     | +-output_column_list=[KeyValue.Key#1]
    |     +-SetOperationItem
    |       +-scan=
    |       | +-ProjectScan
    |       |   +-column_list=[KeyValue.Key#3]
    |       |   +-input_scan=
    |       |     +-TableScan(column_list=[KeyValue.Key#3], table=KeyValue, column_index_list=[0])
    |       +-output_column_list=[KeyValue.Key#3]
    +-order_by_item_list=
      +-OrderByItem
        +-column_ref=
          +-ColumnRef(type=INT64, column=$union_all.key#5)
",
    );
    assert_eq!(
        upstream("SELECT (SELECT Key) FROM KeyValue"),
        "\
QueryStmt
+-output_column_list=
| +-$query.$col1#4 AS `$col1` [INT64]
+-query=
  +-ProjectScan
    +-column_list=[$query.$col1#4]
    +-expr_list=
    | +-$col1#4 :=
    |   +-SubqueryExpr
    |     +-type=INT64
    |     +-subquery_type=SCALAR
    |     +-parameter_list=
    |     | +-ColumnRef(type=INT64, column=KeyValue.Key#1)
    |     +-subquery=
    |       +-ProjectScan
    |         +-column_list=[$expr_subquery.Key#3]
    |         +-expr_list=
    |         | +-Key#3 := ColumnRef(type=INT64, column=KeyValue.Key#1, is_correlated=TRUE)
    |         +-input_scan=
    |           +-SingleRowScan
    +-input_scan=
      +-TableScan(column_list=[KeyValue.Key#1], table=KeyValue, column_index_list=[0])
",
    );
    assert_eq!(
        upstream("SELECT 1 IN (SELECT Key FROM KeyValue)"),
        "\
QueryStmt
+-output_column_list=
| +-$query.$col1#3 AS `$col1` [BOOL]
+-query=
  +-ProjectScan
    +-column_list=[$query.$col1#3]
    +-expr_list=
    | +-$col1#3 :=
    |   +-SubqueryExpr
    |     +-type=BOOL
    |     +-subquery_type=IN
    |     +-in_expr=
    |     | +-Literal(type=INT64, value=1)
    |     +-subquery=
    |       +-ProjectScan
    |         +-column_list=[KeyValue.Key#1]
    |         +-input_scan=
    |           +-TableScan(column_list=[KeyValue.Key#1], table=KeyValue, column_index_list=[0])
    +-input_scan=
      +-SingleRowScan
",
    );
}

#[test]
fn a_window_key_prints_the_is_correlated_its_tree_carries() {
    fn names_a_child(dump: &str, parent: &str, child: &str) -> bool {
        let bare: Vec<&str> = dump
            .lines()
            .map(|line| line.trim_start_matches([' ', '|', '+', '-']))
            .collect();
        bare.windows(2)
            .any(|pair| pair[0] == parent && pair[1] == child)
    }
    let correlated = "ColumnRef(type=INT64, column=o.x#1, is_correlated=TRUE)";
    for (sql, field) in [
        (
            "SELECT (SELECT COUNT(*) OVER (PARTITION BY o.x) FROM KeyValue LIMIT 1) \
             FROM (SELECT 1 AS x) o",
            "partition_by_list=",
        ),
        (
            "SELECT (SELECT COUNT(*) OVER (ORDER BY o.x) FROM KeyValue LIMIT 1) \
             FROM (SELECT 1 AS x) o",
            "column_ref=",
        ),
        (
            "SELECT (SELECT m FROM KeyValue MATCH_RECOGNIZE(ORDER BY o.x MEASURES MAX(Key) AS m \
             PATTERN (a) DEFINE a AS TRUE)) FROM (SELECT 1 AS x) o",
            "column_ref=",
        ),
    ] {
        let dump = upstream(sql);
        assert!(
            names_a_child(&dump, field, correlated),
            "`WindowPartitioning.partition_by_list` and `OrderByItem.column_ref` hold a \
             `ResolvedColumnRef` upstream and a `KeyColumnRef` here, whose own \
             `is_correlated` is what prints. `GroupingCall.group_by_column` stays a bare \
             column: it names a group-by output column of its own query level, and upstream \
             builds it `MakeColumnRef(column)` with no correlation argument at all \
             (`Resolver::AddColumnToGroupingListSecondPass`, the one site that builds a \
             `ResolvedGroupingCall`), so a bit there would print one upstream never sets.\n\
             {sql}\n{dump}",
        );
    }
}

#[test]
fn upstream_format_matches_the_reference_implementation_over_dml() {
    assert_eq!(
        upstream("insert into KeyValue (Key, Value) values (1, 'a')"),
        "\
InsertStmt
+-table_scan=
| +-TableScan(column_list=KeyValue.[Key#1, Value#2], table=KeyValue, column_index_list=[0, 1])
+-insert_column_list=KeyValue.[Key#1, Value#2]
+-row_list=
| +-InsertRow
|   +-value_list=
|     +-DMLValue
|     | +-value=
|     |   +-Literal(type=INT64, value=1)
|     +-DMLValue
|       +-value=
|         +-Literal(type=STRING, value=\"a\")
+-column_access_list=WRITE,WRITE
",
    );
    assert_eq!(
        upstream("insert into KeyValue (Key) values (default), (2)"),
        "\
InsertStmt
+-table_scan=
| +-TableScan(column_list=[KeyValue.Key#1], table=KeyValue, column_index_list=[0])
+-insert_column_list=[KeyValue.Key#1]
+-row_list=
| +-InsertRow
| | +-value_list=
| |   +-DMLValue
| |     +-value=
| |       +-DMLDefault(type=INT64)
| +-InsertRow
|   +-value_list=
|     +-DMLValue
|       +-value=
|         +-Literal(type=INT64, value=2)
+-column_access_list=WRITE
",
    );
    assert_eq!(
        upstream("insert into KeyValue (Key, Value) select Key, Value from KeyValue"),
        "\
InsertStmt
+-table_scan=
| +-TableScan(column_list=KeyValue.[Key#1, Value#2], table=KeyValue, column_index_list=[0, 1])
+-insert_column_list=KeyValue.[Key#1, Value#2]
+-query=
| +-ProjectScan
|   +-column_list=KeyValue.[Key#3, Value#4]
|   +-input_scan=
|     +-TableScan(column_list=KeyValue.[Key#3, Value#4], table=KeyValue, column_index_list=[0, 1])
+-query_output_column_list=KeyValue.[Key#3, Value#4]
+-column_access_list=WRITE,WRITE
",
    );
    assert_eq!(
        upstream("delete from KeyValue kv where kv.Key = 1"),
        "\
DeleteStmt
+-table_scan=
| +-TableScan(column_list=[KeyValue.Key#1], table=KeyValue, column_index_list=[0], alias=\"kv\")
+-column_access_list=READ
+-where_expr=
  +-FunctionCall(GoogleSQL:$equal(INT64, INT64) -> BOOL)
    +-ColumnRef(type=INT64, column=KeyValue.Key#1)
    +-Literal(type=INT64, value=1)
",
    );
    assert_eq!(
        upstream("delete from KeyValue where true"),
        "\
DeleteStmt
+-table_scan=
| +-TableScan(table=KeyValue)
+-where_expr=
  +-Literal(type=BOOL, value=true)
",
    );
    assert_eq!(
        upstream("update KeyValue set Value = 'a' where Key = 1"),
        "\
UpdateStmt
+-table_scan=
| +-TableScan(column_list=KeyValue.[Key#1, Value#2], table=KeyValue, column_index_list=[0, 1])
+-column_access_list=READ,WRITE
+-where_expr=
| +-FunctionCall(GoogleSQL:$equal(INT64, INT64) -> BOOL)
|   +-ColumnRef(type=INT64, column=KeyValue.Key#1)
|   +-Literal(type=INT64, value=1)
+-update_item_list=
  +-UpdateItem
    +-target=
    | +-ColumnRef(type=STRING, column=KeyValue.Value#2)
    +-set_value=
      +-DMLValue
        +-value=
          +-Literal(type=STRING, value=\"a\")
",
    );
    assert_eq!(
        upstream("update KeyValue set Value = default where true"),
        "\
UpdateStmt
+-table_scan=
| +-TableScan(column_list=[KeyValue.Value#2], table=KeyValue, column_index_list=[1])
+-column_access_list=WRITE
+-where_expr=
| +-Literal(type=BOOL, value=true)
+-update_item_list=
  +-UpdateItem
    +-target=
    | +-ColumnRef(type=STRING, column=KeyValue.Value#2)
    +-set_value=
      +-DMLValue
        +-value=
          +-DMLDefault(type=STRING)
",
    );
    assert_eq!(
        upstream("update KeyValue kv set kv.Value='a' from KeyValue kv2 where kv.Key = kv2.Key"),
        "\
UpdateStmt
+-table_scan=
| +-TableScan(column_list=KeyValue.[Key#1, Value#2], table=KeyValue, column_index_list=[0, 1], alias=\"kv\")
+-column_access_list=READ,WRITE
+-where_expr=
| +-FunctionCall(GoogleSQL:$equal(INT64, INT64) -> BOOL)
|   +-ColumnRef(type=INT64, column=KeyValue.Key#1)
|   +-ColumnRef(type=INT64, column=KeyValue.Key#3)
+-update_item_list=
| +-UpdateItem
|   +-target=
|   | +-ColumnRef(type=STRING, column=KeyValue.Value#2)
|   +-set_value=
|     +-DMLValue
|       +-value=
|         +-Literal(type=STRING, value=\"a\")
+-from_scan=
  +-TableScan(column_list=[KeyValue.Key#3], table=KeyValue, column_index_list=[0], alias=\"kv2\")
",
    );
    assert_eq!(
        upstream(
            "merge KeyValue T using KeyValue S on T.Key = S.Key \
             when matched then update set Value = S.Value \
             when not matched then insert (Key, Value) values (S.Key, S.Value)"
        ),
        "\
MergeStmt
+-table_scan=
| +-TableScan(column_list=KeyValue.[Key#1, Value#2], table=KeyValue, column_index_list=[0, 1], alias=\"T\")
+-column_access_list=READ_WRITE,WRITE
+-from_scan=
| +-TableScan(column_list=KeyValue.[Key#3, Value#4], table=KeyValue, column_index_list=[0, 1], alias=\"S\")
+-merge_expr=
| +-FunctionCall(GoogleSQL:$equal(INT64, INT64) -> BOOL)
|   +-ColumnRef(type=INT64, column=KeyValue.Key#1)
|   +-ColumnRef(type=INT64, column=KeyValue.Key#3)
+-when_clause_list=
  +-MergeWhen
  | +-match_type=MATCHED
  | +-action_type=UPDATE
  | +-update_item_list=
  |   +-UpdateItem
  |     +-target=
  |     | +-ColumnRef(type=STRING, column=KeyValue.Value#2)
  |     +-set_value=
  |       +-DMLValue
  |         +-value=
  |           +-ColumnRef(type=STRING, column=KeyValue.Value#4)
  +-MergeWhen
    +-match_type=NOT_MATCHED_BY_TARGET
    +-action_type=INSERT
    +-insert_column_list=KeyValue.[Key#1, Value#2]
    +-insert_row=
      +-InsertRow
        +-value_list=
          +-DMLValue
          | +-value=
          |   +-ColumnRef(type=INT64, column=KeyValue.Key#3)
          +-DMLValue
            +-value=
              +-ColumnRef(type=STRING, column=KeyValue.Value#4)
",
    );
}

#[test]
fn upstream_format_matches_the_reference_implementation_over_dml_subqueries() {
    assert_eq!(
        upstream("delete from KeyValue where Key in (select Key from KeyValue)"),
        "\
DeleteStmt
+-table_scan=
| +-TableScan(column_list=[KeyValue.Key#1], table=KeyValue, column_index_list=[0])
+-column_access_list=READ
+-where_expr=
  +-SubqueryExpr
    +-type=BOOL
    +-subquery_type=IN
    +-in_expr=
    | +-ColumnRef(type=INT64, column=KeyValue.Key#1)
    +-subquery=
      +-ProjectScan
        +-column_list=[KeyValue.Key#3]
        +-input_scan=
          +-TableScan(column_list=[KeyValue.Key#3], table=KeyValue, column_index_list=[0])
",
    );
    assert_eq!(
        upstream("update KeyValue set Value = (select Value from KeyValue limit 1) where true"),
        "\
UpdateStmt
+-table_scan=
| +-TableScan(column_list=[KeyValue.Value#2], table=KeyValue, column_index_list=[1])
+-column_access_list=WRITE
+-where_expr=
| +-Literal(type=BOOL, value=true)
+-update_item_list=
  +-UpdateItem
    +-target=
    | +-ColumnRef(type=STRING, column=KeyValue.Value#2)
    +-set_value=
      +-DMLValue
        +-value=
          +-SubqueryExpr
            +-type=STRING
            +-subquery_type=SCALAR
            +-subquery=
              +-LimitOffsetScan
                +-column_list=[KeyValue.Value#4]
                +-input_scan=
                | +-ProjectScan
                |   +-column_list=[KeyValue.Value#4]
                |   +-input_scan=
                |     +-TableScan(column_list=[KeyValue.Value#4], table=KeyValue, column_index_list=[1])
                +-limit=
                  +-Literal(type=INT64, value=1)
",
    );
    assert_eq!(
        upstream(
            "delete from KeyValue where exists(select 1 from KeyValue kv2 where kv2.Key = KeyValue.Key)"
        ),
        "\
DeleteStmt
+-table_scan=
| +-TableScan(column_list=[KeyValue.Key#1], table=KeyValue, column_index_list=[0])
+-column_access_list=READ
+-where_expr=
  +-SubqueryExpr
    +-type=BOOL
    +-subquery_type=EXISTS
    +-parameter_list=
    | +-ColumnRef(type=INT64, column=KeyValue.Key#1)
    +-subquery=
      +-ProjectScan
        +-column_list=[$expr_subquery.$col1#5]
        +-expr_list=
        | +-$col1#5 := Literal(type=INT64, value=1)
        +-input_scan=
          +-FilterScan
            +-column_list=[KeyValue.Key#3]
            +-input_scan=
            | +-TableScan(column_list=[KeyValue.Key#3], table=KeyValue, column_index_list=[0], alias=\"kv2\")
            +-filter_expr=
              +-FunctionCall(GoogleSQL:$equal(INT64, INT64) -> BOOL)
                +-ColumnRef(type=INT64, column=KeyValue.Key#3)
                +-ColumnRef(type=INT64, column=KeyValue.Key#1, is_correlated=TRUE)
",
    );
}

#[test]
fn upstream_format_matches_the_reference_implementation_over_ddl() {
    assert_eq!(
        upstream(
            "CREATE OR REPLACE TABLE t1 (x NUMERIC NOT NULL \
             OPTIONS(rounding_mode=\"ROUND_HALF_EVEN\")) OPTIONS(description=\"q\")"
        ),
        "\
CreateTableStmt
+-name_path=t1
+-create_mode=CREATE_OR_REPLACE
+-option_list=
| +-description := Literal(type=STRING, value=\"q\")
+-column_definition_list=
  +-ColumnDefinition
    +-name=\"x\"
    +-type=NUMERIC
    +-annotations=
    | +-ColumnAnnotations
    |   +-not_null=TRUE
    |   +-option_list=
    |     +-rounding_mode := Literal(type=STRING, value=\"ROUND_HALF_EVEN\")
    +-column=t1.x#1
",
    );
    assert_eq!(
        upstream_in_a_script(
            "CREATE OR REPLACE TEMP TABLE t1 (x NUMERIC NOT NULL \
             OPTIONS(rounding_mode=\"ROUND_HALF_EVEN\"))"
        ),
        "\
CreateTableStmt
+-name_path=t1
+-create_scope=CREATE_TEMP
+-create_mode=CREATE_OR_REPLACE
+-column_definition_list=
  +-ColumnDefinition
    +-name=\"x\"
    +-type=NUMERIC
    +-annotations=
    | +-ColumnAnnotations
    |   +-not_null=TRUE
    |   +-option_list=
    |     +-rounding_mode := Literal(type=STRING, value=\"ROUND_HALF_EVEN\")
    +-column=t1.x#1
",
    );
    assert_eq!(
        upstream(
            "CREATE TABLE t1 (a INT64, b STRING, d DATE, PRIMARY KEY (A) NOT ENFORCED, \
             FOREIGN KEY (a, b) REFERENCES KeyValue (Key, Value) NOT ENFORCED) PARTITION BY d"
        ),
        "\
CreateTableStmt
+-name_path=t1
+-column_definition_list=
| +-ColumnDefinition(name=\"a\", type=INT64, column=t1.a#1)
| +-ColumnDefinition(name=\"b\", type=STRING, column=t1.b#2)
| +-ColumnDefinition(name=\"d\", type=DATE, column=t1.d#3)
+-pseudo_column_list=t1.[_partitiondate#4, _partitiontime#5]
+-primary_key=
| +-PrimaryKey(column_offset_list=[0], unenforced=TRUE, column_name_list=[A])
+-foreign_key_list=
| +-ForeignKey(constraint_name=\"\", referencing_column_offset_list=[0, 1], referenced_table=KeyValue, referenced_column_offset_list=[0, 1], match_mode=SIMPLE, update_action=NO_ACTION, delete_action=NO_ACTION, enforced=FALSE, referencing_column_list=a.b)
+-partition_by_list=
  +-ColumnRef(type=DATE, column=t1.d#3)
",
    );
    assert_eq!(
        upstream("CREATE TABLE t1 (arr ARRAY<INT64>, s STRUCT<a INT64, b STRING>)"),
        "\
CreateTableStmt
+-name_path=t1
+-column_definition_list=
  +-ColumnDefinition(name=\"arr\", type=ARRAY<INT64>, column=t1.arr#1)
  +-ColumnDefinition(name=\"s\", type=STRUCT<a INT64, b STRING>, column=t1.s#2)
",
    );
    assert_eq!(
        upstream(
            "CREATE TABLE t1 (s STRUCT<a INT64, b STRING NOT NULL>, r ARRAY<STRUCT<c INT64 NOT \
             NULL>>)"
        ),
        "\
CreateTableStmt
+-name_path=t1
+-column_definition_list=
  +-ColumnDefinition
  | +-name=\"s\"
  | +-type=STRUCT<a INT64, b STRING>
  | +-annotations=
  | | +-ColumnAnnotations
  | |   +-child_list=
  | |     +-ColumnAnnotations
  | |     +-ColumnAnnotations(not_null=TRUE)
  | +-column=t1.s#1
  +-ColumnDefinition
    +-name=\"r\"
    +-type=ARRAY<STRUCT<c INT64>>
    +-annotations=
    | +-ColumnAnnotations
    |   +-child_list=
    |     +-ColumnAnnotations
    |       +-child_list=
    |         +-ColumnAnnotations(not_null=TRUE)
    +-column=t1.r#2
",
    );
    assert_eq!(
        upstream(
            "CREATE TABLE t1 (e STRUCT<>, n STRUCT<x STRUCT<y INT64 OPTIONS(description=\"d\")>>)"
        ),
        "\
CreateTableStmt
+-name_path=t1
+-column_definition_list=
  +-ColumnDefinition(name=\"e\", type=STRUCT<>, column=t1.e#1)
  +-ColumnDefinition
    +-name=\"n\"
    +-type=STRUCT<x STRUCT<y INT64>>
    +-annotations=
    | +-ColumnAnnotations
    |   +-child_list=
    |     +-ColumnAnnotations
    |       +-child_list=
    |         +-ColumnAnnotations
    |           +-option_list=
    |             +-description := Literal(type=STRING, value=\"d\")
    +-column=t1.n#2
",
    );
    assert_eq!(
        upstream("CREATE TABLE tt AS SELECT 1 a, 2 b"),
        "\
CreateTableAsSelectStmt
+-name_path=tt
+-column_definition_list=
| +-ColumnDefinition(name=\"a\", type=INT64, column=tt.a#3)
| +-ColumnDefinition(name=\"b\", type=INT64, column=tt.b#4)
+-output_column_list=
| +-$create_as.a#1 AS a [INT64]
| +-$create_as.b#2 AS b [INT64]
+-query=
  +-ProjectScan
    +-column_list=$create_as.[a#1, b#2]
    +-expr_list=
    | +-a#1 := Literal(type=INT64, value=1)
    | +-b#2 := Literal(type=INT64, value=2)
    +-input_scan=
      +-SingleRowScan
",
    );
}

#[test]
fn temporal_json_and_double_values_render_as_upstream_prints_them() {
    use bigquerysql::resolved::Value;
    use upstream_dump::value_string;

    const PICOS: i128 = 1_000_000_000_000;
    const D2020: i64 = 18_262;
    const D2016: i64 = 16_802;

    let render = |v: Value, ty: Type| value_string(&v, &ty);

    assert_eq!(render(Value::Date(18_262), Type::Date), "2020-01-01");
    assert_eq!(render(Value::Date(-719_162), Type::Date), "0001-01-01");
    assert_eq!(render(Value::Date(2_932_896), Type::Date), "9999-12-31");
    assert_eq!(render(Value::Date(0), Type::Date), "1970-01-01");

    let noon = (D2020 * 86_400 + 20 * 3600 + 34 * 60 + 56) as i128 * PICOS;
    assert_eq!(
        render(Value::Timestamp(noon), Type::Timestamp),
        "2020-01-01 20:34:56+00"
    );
    let base = (D2020 * 86_400 + 20 * 3600 + 34 * 60 + 56) as i128 * PICOS;
    assert_eq!(
        render(Value::Timestamp(base + 100_000_000_000), Type::Timestamp),
        "2020-01-01 20:34:56.100+00"
    );
    assert_eq!(
        render(Value::Timestamp(base + 123_456_000_000), Type::Timestamp),
        "2020-01-01 20:34:56.123456+00"
    );
    assert_eq!(
        render(Value::Timestamp(base + 123_456_789_000), Type::Timestamp),
        "2020-01-01 20:34:56.123456789+00"
    );
    assert_eq!(
        render(Value::Timestamp(-1_000_000), Type::Timestamp),
        "1969-12-31 23:59:59.999999+00"
    );
    assert_eq!(
        render(Value::Timestamp(-1_000), Type::Timestamp),
        "1969-12-31 23:59:59.999999999+00"
    );
    assert_eq!(
        render(Value::Timestamp(-2_208_988_800 * PICOS), Type::Timestamp),
        "1900-01-01 00:00:00+00"
    );
    assert_eq!(
        render(Value::Timestamp(-1), Type::Timestamp),
        "1969-12-31 23:59:59.999999999999+00"
    );
    assert_eq!(
        render(
            Value::Time(((12 * 3600 + 34 * 60 + 56) as u64) * 1_000_000_000),
            Type::Time
        ),
        "12:34:56"
    );
    assert_eq!(
        render(
            Value::Time(((12 * 3600 + 34 * 60 + 56) as u64) * 1_000_000_000 + 123_456_000),
            Type::Time
        ),
        "12:34:56.123456"
    );
    assert_eq!(render(Value::Time(0), Type::Time), "00:00:00");

    assert_eq!(
        render(
            Value::Datetime {
                days: i32::try_from(D2016).expect("in range"),
                nanos: ((3 * 3600 + 4 * 60 + 5) as u64) * 1_000_000_000 + 123_456_000,
            },
            Type::Datetime
        ),
        "2016-01-02 03:04:05.123456"
    );
    assert_eq!(
        render(
            Value::Interval {
                months: 14,
                days: 0,
                nanos: 0
            },
            Type::Interval
        ),
        "1-2 0 0:0:0"
    );
    assert_eq!(
        render(
            Value::Interval {
                months: -14,
                days: -3,
                nanos: -((4 * 3600) as i128) * 1_000_000_000,
            },
            Type::Interval
        ),
        "-1-2 -3 -4:0:0"
    );
    assert_eq!(
        render(
            Value::Interval {
                months: 0,
                days: 1,
                nanos: ((2 * 3600 + 3 * 60 + 4) as i128) * 1_000_000_000 + 5_000_006,
            },
            Type::Interval
        ),
        "0-0 1 2:3:4.005000006"
    );
    assert_eq!(
        render(
            Value::Json(r#"{"a":2,"b":1,"c":{"y":2,"z":1}}"#.to_string()),
            Type::Json
        ),
        r#"{"a":2,"b":1,"c":{"y":2,"z":1}}"#
    );
    for (double, upstream) in [
        (0.1, "0.1"),
        (1e16, "1e+16"),
        (123_456_789_012_345_680.0, "1.2345678901234568e+17"),
        (5e-324, "4.94065645841247e-324"),
        (f64::NAN, "nan"),
        (f64::NEG_INFINITY, "-inf"),
    ] {
        assert_eq!(render(Value::Float64(double), Type::Float64), upstream);
    }
}

#[test]
fn upstream_format_matches_the_reference_implementation_over_star_modifiers() {
    assert_eq!(
        upstream("SELECT * REPLACE (Key+1 AS Key) FROM KeyValue"),
        "\
QueryStmt
+-output_column_list=
| +-$query.Key#3 AS Key [INT64]
| +-KeyValue.Value#2 AS Value [STRING]
+-query=
  +-ProjectScan
    +-column_list=[$query.Key#3, KeyValue.Value#2]
    +-expr_list=
    | +-Key#3 :=
    |   +-FunctionCall(GoogleSQL:$add(INT64, INT64) -> INT64)
    |     +-ColumnRef(type=INT64, column=KeyValue.Key#1)
    |     +-Literal(type=INT64, value=1)
    +-input_scan=
      +-TableScan(column_list=KeyValue.[Key#1, Value#2], table=KeyValue, column_index_list=[0, 1])
",
    );
    assert_eq!(
        upstream("SELECT *, * EXCEPT (Key) FROM KeyValue"),
        "\
QueryStmt
+-output_column_list=
| +-KeyValue.Key#1 AS Key [INT64]
| +-KeyValue.Value#2 AS Value [STRING]
| +-KeyValue.Value#2 AS Value [STRING]
+-query=
  +-ProjectScan
    +-column_list=KeyValue.[Key#1, Value#2, Value#2]
    +-input_scan=
      +-TableScan(column_list=KeyValue.[Key#1, Value#2], table=KeyValue, column_index_list=[0, 1])
",
    );
}

#[test]
fn upstream_format_matches_the_reference_implementation_over_extract() {
    assert_eq!(
        upstream(
            "SELECT EXTRACT(DATE FROM CAST(NULL AS DATETIME)), \
             EXTRACT(WEEK(TUESDAY) FROM DATE '2020-01-01')"
        ),
        "\
QueryStmt
+-output_column_list=
| +-$query.$col1#1 AS `$col1` [DATE]
| +-$query.$col2#2 AS `$col2` [INT64]
+-query=
  +-ProjectScan
    +-column_list=$query.[$col1#1, $col2#2]
    +-expr_list=
    | +-$col1#1 :=
    | | +-FunctionCall(GoogleSQL:$extract_date(DATETIME) -> DATE)
    | |   +-Literal(type=DATETIME, value=NULL, has_explicit_type=TRUE)
    | +-$col2#2 :=
    |   +-FunctionCall(GoogleSQL:$extract(DATE, ENUM<googlesql.functions.DateTimestampPart>) -> INT64)
    |     +-Literal(type=DATE, value=2020-01-01, has_explicit_type=TRUE)
    |     +-Literal(type=ENUM<googlesql.functions.DateTimestampPart>, value=WEEK_TUESDAY)
    +-input_scan=
      +-SingleRowScan
",
    );
}

#[test]
fn upstream_format_matches_the_reference_implementation_over_struct_positional_access() {
    for sql in [
        "SELECT STRUCT(1 AS a, 2 AS b)[0]",
        "SELECT STRUCT(1 AS a, 2 AS b)[OFFSET(0)]",
        "SELECT STRUCT(1 AS a, 2 AS b)[ORDINAL(1)]",
        "SELECT STRUCT(1 AS a, 2 AS b)[SAFE_OFFSET(0)]",
    ] {
        assert_eq!(
            upstream(sql),
            "\
QueryStmt
+-output_column_list=
| +-$query.$col1#1 AS `$col1` [INT64]
+-query=
  +-ProjectScan
    +-column_list=[$query.$col1#1]
    +-expr_list=
    | +-$col1#1 :=
    |   +-GetStructField
    |     +-type=INT64
    |     +-expr=
    |     | +-Literal(type=STRUCT<a INT64, b INT64>, value={a:1, b:2})
    |     +-field_idx=0
    |     +-field_expr_is_positional=TRUE
    +-input_scan=
      +-SingleRowScan
",
            "{sql}"
        );
    }
    assert_eq!(
        upstream("SELECT [1,2,3][0]"),
        "\
QueryStmt
+-output_column_list=
| +-$query.$col1#1 AS `$col1` [INT64]
+-query=
  +-ProjectScan
    +-column_list=[$query.$col1#1]
    +-expr_list=
    | +-$col1#1 :=
    |   +-FunctionCall(GoogleSQL:$array_at_offset(ARRAY<INT64>, INT64) -> INT64)
    |     +-Literal(type=ARRAY<INT64>, value=[1, 2, 3])
    |     +-Literal(type=INT64, value=0)
    +-input_scan=
      +-SingleRowScan
",
    );
}

#[test]
fn upstream_format_matches_the_reference_implementation_over_the_other_ddl() {
    assert_eq!(
        upstream("DROP TABLE IF EXISTS a.b.t"),
        "DropStmt(object_type=\"TABLE\", is_if_exists=TRUE, name_path=a.b.t)\n",
    );
    assert_eq!(
        upstream("DROP SCHEMA ds CASCADE"),
        "DropStmt(object_type=\"SCHEMA\", is_if_exists=FALSE, name_path=ds, drop_mode=CASCADE)\n",
    );
    assert_eq!(
        upstream("DROP EXTERNAL TABLE t"),
        "DropStmt(object_type=\"EXTERNAL TABLE\", is_if_exists=FALSE, name_path=t)\n",
    );
    assert_eq!(
        upstream("CREATE SCHEMA IF NOT EXISTS ds"),
        "CreateSchemaStmt(name_path=ds, create_mode=CREATE_IF_NOT_EXISTS)\n",
    );
    assert_eq!(
        upstream("CREATE SCHEMA IF NOT EXISTS proj.ds3 OPTIONS(description = \"x\")"),
        "\
CreateSchemaStmt
+-name_path=proj.ds3
+-create_mode=CREATE_IF_NOT_EXISTS
+-option_list=
  +-description := Literal(type=STRING, value=\"x\")
",
    );
    assert_eq!(
        upstream("CREATE VIEW v OPTIONS(description=\"x\") AS SELECT 1 AS a"),
        "\
CreateViewStmt
+-name_path=v
+-option_list=
| +-description := Literal(type=STRING, value=\"x\")
+-output_column_list=
| +-$view.a#1 AS a [INT64]
+-query=
| +-ProjectScan
|   +-column_list=[$view.a#1]
|   +-expr_list=
|   | +-a#1 := Literal(type=INT64, value=1)
|   +-input_scan=
|     +-SingleRowScan
+-sql=\"SELECT 1 AS a\"
+-column_definition_list=
  +-ColumnDefinition(name=\"a\", type=INT64, column=v.a#2)
",
    );
    assert_eq!(
        upstream("CREATE VIEW v (col) AS SELECT Key FROM KeyValue"),
        "\
CreateViewStmt
+-name_path=v
+-output_column_list=
| +-KeyValue.Key#1 AS col [INT64]
+-has_explicit_columns=TRUE
+-query=
| +-ProjectScan
|   +-column_list=[KeyValue.Key#1]
|   +-input_scan=
|     +-TableScan(column_list=[KeyValue.Key#1], table=KeyValue, column_index_list=[0])
+-sql=\"SELECT Key FROM KeyValue\"
+-column_definition_list=
  +-ColumnDefinition(name=\"col\", type=INT64, column=v.Key#3)
",
    );
    assert_eq!(
        upstream("ALTER TABLE KeyValue SET OPTIONS(description=\"a\", friendly_name=\"b\")"),
        "\
AlterTableSetOptionsStmt
+-name_path=KeyValue
+-option_list=
  +-description := Literal(type=STRING, value=\"a\")
  +-friendly_name := Literal(type=STRING, value=\"b\")
",
    );
    assert_eq!(
        upstream("ALTER TABLE IF EXISTS nope SET OPTIONS()"),
        "AlterTableSetOptionsStmt(name_path=nope, is_if_exists=TRUE)\n",
    );
    assert_eq!(
        upstream("ALTER TABLE KeyValue DROP CONSTRAINT IF EXISTS c"),
        "\
AlterTableStmt
+-name_path=KeyValue
+-alter_action_list=
  +-DropConstraintAction(is_if_exists=TRUE, name=\"c\")
",
    );
    assert_eq!(
        upstream("ALTER TABLE KeyValue ADD PRIMARY KEY (Key) NOT ENFORCED"),
        "\
AlterTableStmt
+-name_path=KeyValue
+-alter_action_list=
  +-AddConstraintAction
    +-is_if_not_exists=FALSE
    +-constraint=
    | +-PrimaryKey(column_offset_list=[0], unenforced=TRUE, column_name_list=[Key])
    +-table=KeyValue
",
    );
    assert_eq!(
        upstream("ALTER TABLE KeyValue ADD FOREIGN KEY (Key) REFERENCES KeyValue(Key) NOT ENFORCED"),
        "\
AlterTableStmt
+-name_path=KeyValue
+-alter_action_list=
  +-AddConstraintAction
    +-is_if_not_exists=FALSE
    +-constraint=
    | +-ForeignKey(constraint_name=\"\", referencing_column_offset_list=[0], referenced_table=KeyValue, referenced_column_offset_list=[0], match_mode=SIMPLE, update_action=NO_ACTION, delete_action=NO_ACTION, enforced=FALSE, referencing_column_list=Key)
    +-table=KeyValue
",
    );
}

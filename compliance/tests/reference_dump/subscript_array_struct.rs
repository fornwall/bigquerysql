use super::upstream;

#[test]
fn not_in_unnest_wraps_the_in_array_call_in_a_not() {
    assert_eq!(
        upstream("SELECT 1 NOT IN UNNEST([1, 2])"),
        "\
QueryStmt
+-output_column_list=
| +-$query.$col1#1 AS `$col1` [BOOL]
+-query=
  +-ProjectScan
    +-column_list=[$query.$col1#1]
    +-expr_list=
    | +-$col1#1 :=
    |   +-FunctionCall(GoogleSQL:$not(BOOL) -> BOOL)
    |     +-FunctionCall(GoogleSQL:$in_array(INT64, ARRAY<INT64>) -> BOOL)
    |       +-Literal(type=INT64, value=1)
    |       +-Literal(type=ARRAY<INT64>, value=[1, 2])
    +-input_scan=
      +-SingleRowScan
",
    );
}

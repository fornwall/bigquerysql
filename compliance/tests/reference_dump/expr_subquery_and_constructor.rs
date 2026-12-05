use super::upstream;

#[test]
fn the_typed_constructors_render_their_values_the_way_upstream_prints_them() {
    assert_eq!(
        upstream("SELECT ARRAY<FLOAT64>[1, 2] AS a"),
        "\
QueryStmt
+-output_column_list=
| +-$query.a#1 AS a [ARRAY<DOUBLE>]
+-query=
  +-ProjectScan
    +-column_list=[$query.a#1]
    +-expr_list=
    | +-a#1 := Literal(type=ARRAY<DOUBLE>, value=[1, 2], has_explicit_type=TRUE)
    +-input_scan=
      +-SingleRowScan
",
    );
    assert_eq!(
        upstream("SELECT STRUCT<x INT64>(1) AS s"),
        "\
QueryStmt
+-output_column_list=
| +-$query.s#1 AS s [STRUCT<x INT64>]
+-query=
  +-ProjectScan
    +-column_list=[$query.s#1]
    +-expr_list=
    | +-s#1 := Literal(type=STRUCT<x INT64>, value={x:1}, has_explicit_type=TRUE)
    +-input_scan=
      +-SingleRowScan
",
    );
}

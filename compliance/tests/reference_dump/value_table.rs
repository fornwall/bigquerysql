use super::upstream;
#[test]
fn select_as_struct_projects_a_make_struct_over_the_select_list() {
    assert_eq!(
        upstream("SELECT AS STRUCT 1 AS a, 2 AS b"),
        "\
QueryStmt
+-output_column_list=
| +-$make_struct.$struct#3 AS `$struct` [STRUCT<a INT64, b INT64>]
+-is_value_table=TRUE
+-query=
  +-ProjectScan
    +-column_list=[$make_struct.$struct#3]
    +-expr_list=
    | +-$struct#3 :=
    |   +-MakeStruct
    |     +-type=STRUCT<a INT64, b INT64>
    |     +-field_list=
    |       +-ColumnRef(type=INT64, column=$query.a#1)
    |       +-ColumnRef(type=INT64, column=$query.b#2)
    +-input_scan=
      +-ProjectScan
        +-column_list=$query.[a#1, b#2]
        +-expr_list=
        | +-a#1 := Literal(type=INT64, value=1)
        | +-b#2 := Literal(type=INT64, value=2)
        +-input_scan=
          +-SingleRowScan
",
    );
}

#[test]
fn select_as_value_renames_the_output_column_and_computes_nothing() {
    assert_eq!(
        upstream("SELECT AS VALUE STRUCT(1 AS a)"),
        "\
QueryStmt
+-output_column_list=
| +-$query.$col1#1 AS `$value_column` [STRUCT<a INT64>]
+-is_value_table=TRUE
+-query=
  +-ProjectScan
    +-column_list=[$query.$col1#1]
    +-expr_list=
    | +-$col1#1 := Literal(type=STRUCT<a INT64>, value={a:1})
    +-input_scan=
      +-SingleRowScan
",
    );
}

#[test]
fn a_value_tables_column_is_named_by_the_range_variable_it_gets() {
    assert_eq!(
        upstream("SELECT * FROM (SELECT AS VALUE 5) q"),
        "\
QueryStmt
+-output_column_list=
| +-q.$col1#1 AS q [INT64]
+-query=
  +-ProjectScan
    +-column_list=[q.$col1#1]
    +-input_scan=
      +-ProjectScan
        +-column_list=[q.$col1#1]
        +-expr_list=
        | +-$col1#1 := Literal(type=INT64, value=5)
        +-input_scan=
          +-SingleRowScan
",
        "`NameList::AddValueTableColumn` names the entry with the range variable's name, \
         so the alias reaches the output column and not only the range variable",
    );
    assert_eq!(
        upstream("SELECT * FROM (SELECT AS VALUE 5)"),
        "\
QueryStmt
+-output_column_list=
| +-$subquery1.$col1#1 AS `$value_column` [INT64]
+-query=
  +-ProjectScan
    +-column_list=[$subquery1.$col1#1]
    +-input_scan=
      +-ProjectScan
        +-column_list=[$subquery1.$col1#1]
        +-expr_list=
        | +-$col1#1 := Literal(type=INT64, value=5)
        +-input_scan=
          +-SingleRowScan
",
        "with no alias there is no range variable to name it by: upstream propagates the \
         subquery's namelist unchanged and `$value_column` is the right answer",
    );
    assert_eq!(
        upstream("WITH q AS (SELECT AS VALUE 5) SELECT * FROM q k"),
        "\
QueryStmt
+-output_column_list=
| +-q.$value_column#2 AS k [INT64]
+-query=
  +-WithScan
    +-column_list=[q.$value_column#2]
    +-with_entry_list=
    | +-WithEntry
    |   +-with_query_name=\"q\"
    |   +-with_subquery=
    |     +-ProjectScan
    |       +-column_list=[q.$col1#1]
    |       +-expr_list=
    |       | +-$col1#1 := Literal(type=INT64, value=5)
    |       +-input_scan=
    |         +-SingleRowScan
    +-query=
      +-ProjectScan
        +-column_list=[q.$value_column#2]
        +-input_scan=
          +-WithRefScan(column_list=[q.$value_column#2], with_query_name=\"q\")
",
        "the WITH-ref path names it too — the resolved column keeps the name the WITH \
         subquery gave it, and only the namelist entry is renamed",
    );
}

#[test]
fn a_using_key_drops_the_range_variable_of_that_name_from_both_sides() {
    assert_eq!(
        upstream(
            "SELECT 1 FROM (SELECT 2 AS k) t JOIN UNNEST([1]) k USING (k) CROSS JOIN (SELECT 3 AS z) k"
        ),
        "\
QueryStmt
+-output_column_list=
| +-$query.$col1#4 AS `$col1` [INT64]
+-query=
  +-ProjectScan
    +-column_list=[$query.$col1#4]
    +-expr_list=
    | +-$col1#4 := Literal(type=INT64, value=1)
    +-input_scan=
      +-JoinScan
        +-column_list=[t.k#1, $array.k#2, k.z#3]
        +-left_scan=
        | +-ArrayScan
        |   +-column_list=[t.k#1, $array.k#2]
        |   +-input_scan=
        |   | +-ProjectScan
        |   |   +-column_list=[t.k#1]
        |   |   +-expr_list=
        |   |   | +-k#1 := Literal(type=INT64, value=2)
        |   |   +-input_scan=
        |   |     +-SingleRowScan
        |   +-array_expr_list=
        |   | +-Literal(type=ARRAY<INT64>, value=[1])
        |   +-element_column_list=[$array.k#2]
        |   +-join_expr=
        |     +-FunctionCall(GoogleSQL:$equal(INT64, INT64) -> BOOL)
        |       +-ColumnRef(type=INT64, column=t.k#1)
        |       +-ColumnRef(type=INT64, column=$array.k#2)
        +-right_scan=
          +-ProjectScan
            +-column_list=[k.z#3]
            +-expr_list=
            | +-z#3 := Literal(type=INT64, value=3)
            +-input_scan=
              +-SingleRowScan
",
        "the UNNEST element's range variable `k` is a USING key, so it leaves the join's \
         output scope and the later `CROSS JOIN ... k` is not a duplicate alias — without \
         the drop this is `Duplicate table alias k in the same FROM clause`",
    );
    assert_eq!(
        upstream("SELECT k FROM (SELECT AS VALUE 1) k RIGHT JOIN (SELECT 2 AS k) t USING (k)"),
        "\
QueryStmt
+-output_column_list=
| +-t.k#2 AS k [INT64]
+-query=
  +-ProjectScan
    +-column_list=[t.k#2]
    +-input_scan=
      +-JoinScan
        +-column_list=[k.$col1#1, t.k#2]
        +-join_type=RIGHT
        +-left_scan=
        | +-ProjectScan
        |   +-column_list=[k.$col1#1]
        |   +-expr_list=
        |   | +-$col1#1 := Literal(type=INT64, value=1)
        |   +-input_scan=
        |     +-SingleRowScan
        +-right_scan=
        | +-ProjectScan
        |   +-column_list=[t.k#2]
        |   +-expr_list=
        |   | +-k#2 := Literal(type=INT64, value=2)
        |   +-input_scan=
        |     +-SingleRowScan
        +-join_expr=
        | +-FunctionCall(GoogleSQL:$equal(INT64, INT64) -> BOOL)
        |   +-ColumnRef(type=INT64, column=k.$col1#1)
        |   +-ColumnRef(type=INT64, column=t.k#2)
        +-has_using=TRUE
",
        "a RIGHT join's USING output column is the rhs one, so a bare `k` must reach \
         `t.k#2` — without the drop the lhs value table's range variable `k` survives and \
         `expr::name` resolves it through `range_var.columns[0]` to `k.$col1#1` instead",
    );
}

#[test]
fn a_select_list_column_with_no_alias_becomes_an_anonymous_struct_field() {
    assert_eq!(
        upstream("SELECT ARRAY(SELECT AS STRUCT 1)"),
        "\
QueryStmt
+-output_column_list=
| +-$query.$col1#3 AS `$col1` [ARRAY<STRUCT<INT64>>]
+-query=
  +-ProjectScan
    +-column_list=[$query.$col1#3]
    +-expr_list=
    | +-$col1#3 :=
    |   +-SubqueryExpr
    |     +-type=ARRAY<STRUCT<INT64>>
    |     +-subquery_type=ARRAY
    |     +-subquery=
    |       +-ProjectScan
    |         +-column_list=[$make_struct.$struct#2]
    |         +-expr_list=
    |         | +-$struct#2 :=
    |         |   +-MakeStruct
    |         |     +-type=STRUCT<INT64>
    |         |     +-field_list=
    |         |       +-ColumnRef(type=INT64, column=$expr_subquery.$col1#1)
    |         +-input_scan=
    |           +-ProjectScan
    |             +-column_list=[$expr_subquery.$col1#1]
    |             +-expr_list=
    |             | +-$col1#1 := Literal(type=INT64, value=1)
    |             +-input_scan=
    |               +-SingleRowScan
    +-input_scan=
      +-SingleRowScan
",
    );
}

#[test]
fn a_positional_set_operation_of_value_tables_is_a_value_table() {
    assert_eq!(
        upstream("SELECT AS VALUE STRUCT(1 AS a) UNION ALL SELECT AS VALUE STRUCT(2 AS a)"),
        "\
QueryStmt
+-output_column_list=
| +-$union_all.$value_column#3 AS `$value_column` [STRUCT<a INT64>]
+-is_value_table=TRUE
+-query=
  +-SetOperationScan
    +-column_list=[$union_all.$value_column#3]
    +-op_type=UNION_ALL
    +-input_item_list=
      +-SetOperationItem
      | +-scan=
      | | +-ProjectScan
      | |   +-column_list=[$union_all1.$col1#1]
      | |   +-expr_list=
      | |   | +-$col1#1 := Literal(type=STRUCT<a INT64>, value={a:1})
      | |   +-input_scan=
      | |     +-SingleRowScan
      | +-output_column_list=[$union_all1.$col1#1]
      +-SetOperationItem
        +-scan=
        | +-ProjectScan
        |   +-column_list=[$union_all2.$col1#2]
        |   +-expr_list=
        |   | +-$col1#2 := Literal(type=STRUCT<a INT64>, value={a:2})
        |   +-input_scan=
        |     +-SingleRowScan
        +-output_column_list=[$union_all2.$col1#2]
",
    );
}

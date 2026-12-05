use super::upstream;

#[test]
fn a_filter_over_a_pseudo_column_keeps_the_scans_whole_column_list() {
    assert_eq!(
        upstream("SELECT b FROM PassthroughTableWithPseudoColumn WHERE _PSEUDO > 1"),
        "\
QueryStmt
+-output_column_list=
| +-PassthroughTableWithPseudoColumn.b#1 AS b [INT64]
+-query=
  +-ProjectScan
    +-column_list=[PassthroughTableWithPseudoColumn.b#1]
    +-input_scan=
      +-FilterScan
        +-column_list=PassthroughTableWithPseudoColumn.[b#1, _PSEUDO#2]
        +-input_scan=
        | +-TableScan(column_list=PassthroughTableWithPseudoColumn.[b#1, _PSEUDO#2], table=PassthroughTableWithPseudoColumn, column_index_list=[0, 1])
        +-filter_expr=
          +-FunctionCall(GoogleSQL:$greater(INT64, INT64) -> BOOL)
            +-ColumnRef(type=INT64, column=PassthroughTableWithPseudoColumn._PSEUDO#2)
            +-Literal(type=INT64, value=1)
",
    );
}

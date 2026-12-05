use super::upstream;

#[test]
fn a_with_connection_clause_renders_inside_a_connection_list() {
    assert_eq!(
        upstream("CREATE TABLE t (a INT64) WITH CONNECTION DEFAULT"),
        "\
CreateTableStmt
+-name_path=t
+-column_definition_list=
| +-ColumnDefinition(name=\"a\", type=INT64, column=t.a#1)
+-connection_list=
  +-ConnectionList
    +-connection=
      +-Connection(connection=$connection_default)
",
        "upstream 81c15b79 wraps every resolved connection in ResolvedConnectionList, the shape \
         create_table.test records for `create table t (a int64) with connection default;`",
    );
}

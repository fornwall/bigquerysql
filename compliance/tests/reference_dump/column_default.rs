use super::upstream;
#[test]
fn column_default_values_render_in_upstreams_fields() {
    assert_eq!(
        upstream("CREATE TABLE t (a INT64 DEFAULT CAST(1 as INT64))"),
        "\
CreateTableStmt
+-name_path=t
+-column_definition_list=
  +-ColumnDefinition
    +-name=\"a\"
    +-type=INT64
    +-column=t.a#1
    +-default_value=
      +-ColumnDefaultValue
        +-expression=
        | +-Literal(type=INT64, value=1, has_explicit_type=TRUE)
        +-sql=\"CAST(1 as INT64)\"
",
    );
    assert_eq!(
        upstream("CREATE TABLE t (a STRING, b INT64 DEFAULT 1, c INT64)"),
        "\
CreateTableStmt
+-name_path=t
+-column_definition_list=
  +-ColumnDefinition(name=\"a\", type=STRING, column=t.a#1)
  +-ColumnDefinition
  | +-name=\"b\"
  | +-type=INT64
  | +-column=t.b#3
  | +-default_value=
  |   +-ColumnDefaultValue
  |     +-expression=
  |     | +-Literal(type=INT64, value=1)
  |     +-sql=\"1\"
  +-ColumnDefinition(name=\"c\", type=INT64, column=t.c#2)
",
        "a column carrying a DEFAULT is resolved in a second pass over the written list, so it \
         takes its id after every plain column — `b` is #3 where `c`, written after it, is #2",
    );
    assert_eq!(
        upstream("ALTER TABLE KeyValue ALTER COLUMN value SET DEFAULT \"prefix_\""),
        "\
AlterTableStmt
+-name_path=KeyValue
+-alter_action_list=
  +-AlterColumnSetDefaultAction
    +-column=\"value\"
    +-default_value=
      +-ColumnDefaultValue
        +-expression=
        | +-Literal(type=STRING, value=\"prefix_\")
        +-sql='\"prefix_\"'
",
        "`sql` is the written SQL clipped straight out of the statement — `GetSQLForASTNode` \
         returns the node's own source range rather than unparsing it, so the original spelling \
         and quoting survive: a double-quoted literal stays double-quoted, and the dump then \
         quotes that string with `'` because it holds a `\"`",
    );
    assert_eq!(
        upstream("CREATE TABLE t (a FLOAT64 DEFAULT ( rand() ))"),
        "\
CreateTableStmt
+-name_path=t
+-column_definition_list=
  +-ColumnDefinition
    +-name=\"a\"
    +-type=DOUBLE
    +-column=t.a#1
    +-default_value=
      +-ColumnDefaultValue
        +-expression=
        | +-FunctionCall(GoogleSQL:rand() -> DOUBLE)
        +-sql=\"rand()\"
",
        "upstream records parenthesization as a flag on the inner node and never widens its \
         location, so a parenthesized default is clipped from inside its parentheses — and the \
         spaces the writer put there are inside them",
    );
}

use super::upstream;

#[test]
fn an_aggregation_threshold_select_renders_its_whole_scan() {
    assert_eq!(
        upstream(
            "SELECT WITH AGGREGATION_THRESHOLD \
             OPTIONS(threshold=1, privacy_unit_column=value) \
             COUNT(*) AS c, key FROM KeyValue GROUP BY key"
        ),
        "\
QueryStmt
+-output_column_list=
| +-$aggregate.c#3 AS c [INT64]
| +-$groupby.key#4 AS key [INT64]
+-query=
  +-ProjectScan
    +-column_list=[$aggregate.c#3, $groupby.key#4]
    +-input_scan=
      +-AggregationThresholdAggregateScan
        +-column_list=[$groupby.key#4, $aggregate.c#3]
        +-input_scan=
        | +-TableScan(column_list=KeyValue.[Key#1, Value#2], table=KeyValue, \
column_index_list=[0, 1])
        +-group_by_list=
        | +-key#4 := ColumnRef(type=INT64, column=KeyValue.Key#1)
        +-aggregate_list=
        | +-c#3 := AggregateFunctionCall(GoogleSQL:$count_star() -> INT64)
        +-option_list=
          +-threshold := Literal(type=INT64, value=1)
          +-privacy_unit_column := ColumnRef(type=STRING, column=KeyValue.Value#2)
",
        "four facts here survive only in an equality over the whole tree, and no `contains` \
         probe reaches any of them: the `output_column_list` order (`c` before `key`, the \
         SELECT list's order) against the scan's `column_list` order (`$groupby.key#4` before \
         `$aggregate.c#3`, the scan's own), the `group_by_list` itself, the \
         `column_index_list=[0, 1]` showing the privacy-unit column `Value` stays alive on the \
         TableScan though the query projects only `Key`, and — because a probe can only find \
         what it names — that no extra node appears anywhere.",
    );
}

#[test]
fn the_assignment_operator_an_option_was_written_with_survives_into_the_resolved_tree() {
    assert_eq!(
        upstream(
            "SELECT WITH AGGREGATION_THRESHOLD OPTIONS(threshold += 10, privacy_unit_column = x) \
             COUNT(*) AS c FROM t"
        ),
        "\
QueryStmt
+-output_column_list=
| +-$aggregate.c#3 AS c [INT64]
+-query=
  +-ProjectScan
    +-column_list=[$aggregate.c#3]
    +-input_scan=
      +-AggregationThresholdAggregateScan
        +-column_list=[$aggregate.c#3]
        +-input_scan=
        | +-TableScan(column_list=[t.x#1], table=t, column_index_list=[0])
        +-aggregate_list=
        | +-c#3 := AggregateFunctionCall(GoogleSQL:$count_star() -> INT64)
        +-option_list=
          +-threshold+=
          | +-Literal(type=INT64, value=10)
          +-privacy_unit_column := ColumnRef(type=INT64, column=t.x#1)
",
        "an option written `+=` must not resolve to the tree `=` would produce.",
    );
    assert_eq!(
        upstream("ALTER TABLE t SET OPTIONS(tags += [('a','b')])"),
        "\
AlterTableSetOptionsStmt
+-name_path=t
+-option_list=
  +-tags+=
    +-Literal(type=ARRAY<STRUCT<STRING, STRING>>, value=[{\"a\", \"b\"}])
",
        "the DDL side reaches the same field through a different gate: `ALTER TABLE ... SET \
         OPTIONS` is the one `OptionTarget` whose `allows_alter_array_operators` is true, and `tags` \
         is the one option declared `allow_alter_array`.",
    );
    assert_eq!(
        upstream("ALTER TABLE t SET OPTIONS(tags -= [('k','v')])"),
        "\
AlterTableSetOptionsStmt
+-name_path=t
+-option_list=
  +-tags-=
    +-Literal(type=ARRAY<STRUCT<STRING, STRING>>, value=[{\"k\", \"v\"}])
",
        "`-=` is carried separately from `+=`: one field, three spellings, and a mapping that \
         collapsed either compound operator onto the other — or onto the default — would still pass \
         a test that exercised only one of them.",
    );
}

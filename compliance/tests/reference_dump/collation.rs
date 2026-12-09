use super::{upstream, upstream_dump};
use bigquerysql as fe;
use bigquerysql::{Column, SimpleCatalog, SimpleTable, Type, types::Collation};

#[test]
fn collate_preserves_only_its_name_argument_even_when_the_name_is_empty() {
    assert_eq!(
        upstream("SELECT COLLATE('und:ci', '')"),
        "\
QueryStmt
+-output_column_list=
| +-$query.$col1#1 AS `$col1` [STRING]
+-query=
  +-ProjectScan
    +-column_list=[$query.$col1#1]
    +-expr_list=
    | +-$col1#1 :=
    |   +-FunctionCall(GoogleSQL:collate(STRING, STRING) -> STRING)
    |     +-Literal(type=STRING, value=\"und:ci\")
    |     +-Literal(type=STRING, value=\"\", preserve_in_literal_remover=TRUE)
    +-input_scan=
      +-SingleRowScan
",
    );
    assert!(!upstream("SELECT 'und:ci'").contains("preserve_in_literal_remover"));
}

#[test]
fn collate_and_ddl_annotations_render_in_upstreams_fields() {
    assert_eq!(
        upstream("SELECT COLLATE('a', 'und:ci') AS s"),
        "\
QueryStmt
+-output_column_list=
| +-$query.s#1{Collation:\"und:ci\"} AS s [STRING]
+-query=
  +-ProjectScan
    +-column_list=[$query.s#1{Collation:\"und:ci\"}]
    +-expr_list=
    | +-s#1 :=
    |   +-FunctionCall(GoogleSQL:collate(STRING, STRING) -> STRING)
    |     +-type_annotation_map={Collation:\"und:ci\"}
    |     +-Literal(type=STRING, value=\"a\")
    |     +-Literal(type=STRING, value=\"und:ci\", preserve_in_literal_remover=TRUE)
    +-input_scan=
      +-SingleRowScan
",
        "one column, two renderings: the `column_list` entry and the output column are \
         `ResolvedColumn::DebugString` and carry the annotation, while the computed column's \
         own name is `ShortDebugString` — `name#id` and nothing else \
         (`U/resolved_ast/resolved_column.cc:33-42`, and \
         `ResolvedComputedColumn::GetNameForDebugString` in `resolved_node.cc:412-418`)"
    );
    assert_eq!(
        upstream(
            "CREATE TABLE t (a ARRAY<STRING COLLATE 'und:ci'>) \
             DEFAULT COLLATE 'und:ci'",
        ),
        "\
CreateTableStmt
+-name_path=t
+-column_definition_list=
| +-ColumnDefinition
|   +-name=\"a\"
|   +-type=ARRAY<STRING>
|   +-annotations=
|   | +-ColumnAnnotations
|   |   +-child_list=
|   |     +-ColumnAnnotations
|   |       +-collation_name=
|   |         +-Literal(type=STRING, value=\"und:ci\")
|   +-column=t.a#1
+-collation_name=
  +-Literal(type=STRING, value=\"und:ci\")
",
    );
    assert_eq!(
        upstream("CREATE TABLE t (c1 STRING(5), c2 STRUCT<a ARRAY<STRING(10)>>)"),
        "\
CreateTableStmt
+-name_path=t
+-column_definition_list=
  +-ColumnDefinition
  | +-name=\"c1\"
  | +-type=STRING
  | +-annotations=
  | | +-ColumnAnnotations(type_parameters=(max_length=5))
  | +-column=t.c1#1
  +-ColumnDefinition
    +-name=\"c2\"
    +-type=STRUCT<a ARRAY<STRING>>
    +-annotations=
    | +-ColumnAnnotations
    |   +-child_list=
    |     +-ColumnAnnotations
    |       +-child_list=
    |         +-ColumnAnnotations(type_parameters=(max_length=10))
    +-column=t.c2#2
",
        "the field renders inline in the node's own parentheses, and a nested parameter lands \
         one ColumnAnnotations per level down — upstream's own golden for the same shape under \
         a MAP is analyzer/testdata/create_table.test:807-830. Only scalar types take \
         parameters, so no node can carry type_parameters and a child_list at once and the \
         order between them is unobservable rather than pinned. `execute_query` could not be \
         asked either: it answered UNIMPLEMENTED for any CreateTableStmt carrying \
         annotations, because its consumer checked which fields it had read. \
         `googlesql-frontend` renders the node and runs no such check, so \
         tests/upstream_analyze/cases.txt does carry annotated CreateTableStmt rows; what \
         stays unpinned is only the order of two markers no node can carry at once"
    );
}

#[test]
fn a_scan_level_collation_list_renders_in_upstreams_field() {
    assert_eq!(
        upstream(
            "SELECT n, s FROM (SELECT 1 AS n, COLLATE('a', 'und:ci') AS s) GROUP BY n, s",
        ),
        "\
QueryStmt
+-output_column_list=
| +-$groupby.n#3 AS n [INT64]
| +-$groupby.s#4{Collation:\"und:ci\"} AS s [STRING]
+-query=
  +-ProjectScan
    +-column_list=$groupby.[n#3, s#4]
    +-input_scan=
      +-AggregateScan
        +-column_list=$groupby.[n#3, s#4]
        +-input_scan=
        | +-ProjectScan
        |   +-column_list=$subquery1.[n#1, s#2]
        |   +-expr_list=
        |   | +-n#1 := Literal(type=INT64, value=1)
        |   | +-s#2 :=
        |   |   +-FunctionCall(GoogleSQL:collate(STRING, STRING) -> STRING)
        |   |     +-type_annotation_map={Collation:\"und:ci\"}
        |   |     +-Literal(type=STRING, value=\"a\")
        |   |     +-Literal(type=STRING, value=\"und:ci\", preserve_in_literal_remover=TRUE)
        |   +-input_scan=
        |     +-SingleRowScan
        +-group_by_list=
        | +-n#3 := ColumnRef(type=INT64, column=$subquery1.n#1)
        | +-s#4 := ColumnRef(type=STRING, type_annotation_map={Collation:\"und:ci\"}, column=$subquery1.s#2{Collation:\"und:ci\"})
        +-collation_list=[_,und:ci]
",
        "a column list that factors out one common table name renders each entry with \
         `ResolvedColumn::ShortDebugString` — `name#id` and no annotation — where the `column=` \
         field on the same column keeps `DebugString`'s \
         (`U/resolved_ast/resolved_column.cc:33-42,78-106`). The scan's own collation is in \
         `collation_list`, which is the field this query exists to reach"
    );
    assert_eq!(
        upstream(
            "SELECT COUNT(*) OVER (PARTITION BY n, s) \
             FROM (SELECT 1 AS n, COLLATE('a', 'und:ci') AS s)",
        ),
        "\
QueryStmt
+-output_column_list=
| +-$analytic.$analytic1#4 AS `$col1` [INT64]
+-query=
  +-ProjectScan
    +-column_list=[$analytic.$analytic1#4]
    +-input_scan=
      +-AnalyticScan
        +-column_list=[$subquery1.n#1, $subquery1.s#2{Collation:\"und:ci\"}, $analytic.$analytic1#4]
        +-input_scan=
        | +-ProjectScan
        |   +-column_list=$subquery1.[n#1, s#2]
        |   +-expr_list=
        |   | +-n#1 := Literal(type=INT64, value=1)
        |   | +-s#2 :=
        |   |   +-FunctionCall(GoogleSQL:collate(STRING, STRING) -> STRING)
        |   |     +-type_annotation_map={Collation:\"und:ci\"}
        |   |     +-Literal(type=STRING, value=\"a\")
        |   |     +-Literal(type=STRING, value=\"und:ci\", preserve_in_literal_remover=TRUE)
        |   +-input_scan=
        |     +-SingleRowScan
        +-function_group_list=
          +-AnalyticFunctionGroup
            +-partition_by=
            | +-WindowPartitioning
            |   +-partition_by_list=
            |   | +-ColumnRef(type=INT64, column=$subquery1.n#1)
            |   | +-ColumnRef(type=STRING, type_annotation_map={Collation:\"und:ci\"}, column=$subquery1.s#2{Collation:\"und:ci\"})
            |   +-collation_list=[_,und:ci]
            +-analytic_function_list=
              +-$analytic1#4 :=
                +-AnalyticFunctionCall(GoogleSQL:$count_star() -> INT64)
                  +-window_frame=
                    +-WindowFrame(frame_unit=ROWS)
                      +-start_expr=
                      | +-WindowFrameExpr(boundary_type=UNBOUNDED PRECEDING)
                      +-end_expr=
                        +-WindowFrameExpr(boundary_type=UNBOUNDED FOLLOWING)
",
        "one column, `$subquery1.s#2`, rendered both ways in one tree: annotated in the \
         `AnalyticScan`'s list, which spans two table names and so cannot factor, and bare in the \
         `ProjectScan`'s, which can."
    );
}

#[test]
fn an_aggregate_calls_operation_collation_renders_in_upstreams_field() {
    assert_eq!(
        upstream(
            "SELECT COUNT(DISTINCT s) FROM (SELECT COLLATE('a', 'und:ci') AS s)",
        ),
        "\
QueryStmt
+-output_column_list=
| +-$aggregate.$agg1#2 AS `$col1` [INT64]
+-query=
  +-ProjectScan
    +-column_list=[$aggregate.$agg1#2]
    +-input_scan=
      +-AggregateScan
        +-column_list=[$aggregate.$agg1#2]
        +-input_scan=
        | +-ProjectScan
        |   +-column_list=[$subquery1.s#1{Collation:\"und:ci\"}]
        |   +-expr_list=
        |   | +-s#1 :=
        |   |   +-FunctionCall(GoogleSQL:collate(STRING, STRING) -> STRING)
        |   |     +-type_annotation_map={Collation:\"und:ci\"}
        |   |     +-Literal(type=STRING, value=\"a\")
        |   |     +-Literal(type=STRING, value=\"und:ci\", preserve_in_literal_remover=TRUE)
        |   +-input_scan=
        |     +-SingleRowScan
        +-aggregate_list=
          +-$agg1#2 :=
            +-AggregateFunctionCall(GoogleSQL:count(STRING) -> INT64)
              +-ColumnRef(type=STRING, type_annotation_map={Collation:\"und:ci\"}, column=$subquery1.s#1{Collation:\"und:ci\"})
              +-collation_list=[und:ci]
              +-distinct=TRUE
",
    );
}

#[test]
fn the_binary_collation_renders_under_the_name_the_port_gives_it() {
    let catalog = SimpleCatalog::new().with_table(SimpleTable::new(
        "collated",
        vec![
            Column::new("b", Type::String).with_collation(Collation::named("binary")),
            Column::new("u", Type::String).with_collation(Collation::UndCi),
        ],
    ));
    let stmt = fe::analyze("SELECT b, u FROM collated GROUP BY b, u", &catalog)
        .expect("a collated group key resolves")
        .into_statement();
    assert_eq!(
        upstream_dump::upstream_debug_string(&stmt),
        "\
QueryStmt
+-output_column_list=
| +-$groupby.b#3{Collation:\"binary\"} AS b [STRING]
| +-$groupby.u#4{Collation:\"und:ci\"} AS u [STRING]
+-query=
  +-ProjectScan
    +-column_list=$groupby.[b#3, u#4]
    +-input_scan=
      +-AggregateScan
        +-column_list=$groupby.[b#3, u#4]
        +-input_scan=
        | +-TableScan(column_list=collated.[b#1, u#2], table=collated, column_index_list=[0, 1])
        +-group_by_list=
        | +-b#3 := ColumnRef(type=STRING, type_annotation_map={Collation:\"binary\"}, column=collated.b#1{Collation:\"binary\"})
        | +-u#4 := ColumnRef(type=STRING, type_annotation_map={Collation:\"und:ci\"}, column=collated.u#2{Collation:\"und:ci\"})
        +-collation_list=[binary,und:ci]
",
        "`Collation::named(\"binary\")` is the collation upstream's sample catalog names \
         `binary`, \
         and `analyzer::functions::scalar_collation_name` already spells it that way in the \
         conflict message BigQuery is matched against — `COLLATE(x, '')` carries no \
         annotation at all, so an empty name never reaches this renderer",
    );
}

#[test]
fn the_single_valued_collation_slots_render_in_upstreams_fields() {
    assert_eq!(
        upstream(
            "SELECT s IN (SELECT 'b') FROM (SELECT COLLATE('a', 'und:ci') AS s)",
        ),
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
    |     | +-ColumnRef(type=STRING, type_annotation_map={Collation:\"und:ci\"}, column=$subquery1.s#1{Collation:\"und:ci\"})
    |     +-in_collation=und:ci
    |     +-subquery=
    |       +-ProjectScan
    |         +-column_list=[$expr_subquery.$col1#2]
    |         +-expr_list=
    |         | +-$col1#2 := Literal(type=STRING, value=\"b\")
    |         +-input_scan=
    |           +-SingleRowScan
    +-input_scan=
      +-ProjectScan
        +-column_list=[$subquery1.s#1{Collation:\"und:ci\"}]
        +-expr_list=
        | +-s#1 :=
        |   +-FunctionCall(GoogleSQL:collate(STRING, STRING) -> STRING)
        |     +-type_annotation_map={Collation:\"und:ci\"}
        |     +-Literal(type=STRING, value=\"a\")
        |     +-Literal(type=STRING, value=\"und:ci\", preserve_in_literal_remover=TRUE)
        +-input_scan=
          +-SingleRowScan
",
    );
    assert_eq!(
        upstream("SELECT s FROM (SELECT COLLATE('a', 'und:ci') AS s) ORDER BY s"),
        "\
QueryStmt
+-output_column_list=
| +-$subquery1.s#1{Collation:\"und:ci\"} AS s [STRING]
+-query=
  +-OrderByScan
    +-column_list=[$subquery1.s#1{Collation:\"und:ci\"}]
    +-is_ordered=TRUE
    +-input_scan=
    | +-ProjectScan
    |   +-column_list=[$subquery1.s#1{Collation:\"und:ci\"}]
    |   +-expr_list=
    |   | +-s#1 :=
    |   |   +-FunctionCall(GoogleSQL:collate(STRING, STRING) -> STRING)
    |   |     +-type_annotation_map={Collation:\"und:ci\"}
    |   |     +-Literal(type=STRING, value=\"a\")
    |   |     +-Literal(type=STRING, value=\"und:ci\", preserve_in_literal_remover=TRUE)
    |   +-input_scan=
    |     +-SingleRowScan
    +-order_by_item_list=
      +-OrderByItem
        +-column_ref=
        | +-ColumnRef(type=STRING, type_annotation_map={Collation:\"und:ci\"}, column=$subquery1.s#1{Collation:\"und:ci\"})
        +-collation=und:ci
",
    );
}

#[test]
fn an_empty_collation_spec_has_no_annotation_and_is_kept_as_a_literal() {
    assert_eq!(
        upstream("SELECT COLLATE('a', '') AS s"),
        "\
QueryStmt
+-output_column_list=
| +-$query.s#1 AS s [STRING]
+-query=
  +-ProjectScan
    +-column_list=[$query.s#1]
    +-expr_list=
    | +-s#1 :=
    |   +-FunctionCall(GoogleSQL:collate(STRING, STRING) -> STRING)
    |     +-Literal(type=STRING, value=\"a\")
    |     +-Literal(type=STRING, value=\"\", preserve_in_literal_remover=TRUE)
    +-input_scan=
      +-SingleRowScan
",
        "empty collation removes the annotation, matching upstream collation.test"
    );
    assert_eq!(
        upstream("CREATE TABLE tt (a STRING COLLATE '')"),
        "\
CreateTableStmt
+-name_path=tt
+-column_definition_list=
  +-ColumnDefinition
    +-name=\"a\"
    +-type=STRING
    +-annotations=
    | +-ColumnAnnotations
    |   +-collation_name=
    |     +-Literal(type=STRING, value=\"\")
    +-column=tt.a#1
",
        "the DDL keeps the written empty spec even though it adds no collation annotation"
    );
}

#[test]
fn an_array_includes_call_carries_the_element_collation_as_its_operation_collation() {
    assert_eq!(
        upstream(
            "CREATE VIEW v AS SELECT ARRAY_INCLUDES(['y'], COLLATE('Y', 'und:ci')) AS a, \
             ARRAY_INCLUDES_ANY(['y'], [COLLATE('Y', 'und:ci')]) AS b"
        ),
        "\
CreateViewStmt
+-name_path=v
+-output_column_list=
| +-$view.a#1 AS a [BOOL]
| +-$view.b#2 AS b [BOOL]
+-query=
| +-ProjectScan
|   +-column_list=$view.[a#1, b#2]
|   +-expr_list=
|   | +-a#1 :=
|   | | +-FunctionCall(GoogleSQL:array_includes(ARRAY<STRING> array_to_search, \
STRING search_value) -> BOOL)
|   | |   +-Literal(type=ARRAY<STRING>, value=[\"y\"])
|   | |   +-FunctionCall(GoogleSQL:collate(STRING, STRING) -> STRING)
|   | |   | +-type_annotation_map={Collation:\"und:ci\"}
|   | |   | +-Literal(type=STRING, value=\"Y\")
|   | |   | +-Literal(type=STRING, value=\"und:ci\", preserve_in_literal_remover=TRUE)
|   | |   +-collation_list=[und:ci]
|   | +-b#2 :=
|   |   +-FunctionCall(GoogleSQL:array_includes_any(ARRAY<STRING> array_to_search, \
ARRAY<STRING> search_values) -> BOOL)
|   |     +-Literal(type=ARRAY<STRING>, value=[\"y\"])
|   |     +-FunctionCall(GoogleSQL:$make_array(repeated(1) STRING) -> ARRAY<STRING>)
|   |     | +-type_annotation_map=<{Collation:\"und:ci\"}>
|   |     | +-FunctionCall(GoogleSQL:collate(STRING, STRING) -> STRING)
|   |     |   +-type_annotation_map={Collation:\"und:ci\"}
|   |     |   +-Literal(type=STRING, value=\"Y\")
|   |     |   +-Literal(type=STRING, value=\"und:ci\", preserve_in_literal_remover=TRUE)
|   |     +-collation_list=[und:ci]
|   +-input_scan=
|     +-SingleRowScan
+-sql=\"SELECT ARRAY_INCLUDES(['y'], COLLATE('Y', 'und:ci')) AS a, ARRAY_INCLUDES_ANY(['y'], [COLLATE('Y', 'und:ci')]) AS b\"
+-column_definition_list=
  +-ColumnDefinition(name=\"a\", type=BOOL, column=v.a#3)
  +-ColumnDefinition(name=\"b\", type=BOOL, column=v.b#4)
",
        "`collation_list=[und:ci]` is scalar, not `<und:ci>`: both signatures take the element's \
         collation off their ARRAY arguments, so the operation collation is the element's."
    );
}

#[test]
fn an_in_aggregate_order_by_item_carries_its_keys_collation() {
    assert_eq!(
        upstream("SELECT STRING_AGG(x ORDER BY COLLATE(x, 'und:ci')) FROM UNNEST(['a']) AS x"),
        "\
QueryStmt
+-output_column_list=
| +-$aggregate.$agg1#3 AS `$col1` [STRING]
+-query=
  +-ProjectScan
    +-column_list=[$aggregate.$agg1#3]
    +-input_scan=
      +-AggregateScan
        +-column_list=[$aggregate.$agg1#3]
        +-input_scan=
        | +-ProjectScan
        |   +-column_list=[$array.x#1, $orderby.$orderbycol1#2{Collation:\"und:ci\"}]
        |   +-expr_list=
        |   | +-$orderbycol1#2 :=
        |   |   +-FunctionCall(GoogleSQL:collate(STRING, STRING) -> STRING)
        |   |     +-type_annotation_map={Collation:\"und:ci\"}
        |   |     +-ColumnRef(type=STRING, column=$array.x#1)
        |   |     +-Literal(type=STRING, value=\"und:ci\", preserve_in_literal_remover=TRUE)
        |   +-input_scan=
        |     +-ArrayScan
        |       +-column_list=[$array.x#1]
        |       +-array_expr_list=
        |       | +-Literal(type=ARRAY<STRING>, value=[\"a\"])
        |       +-element_column_list=[$array.x#1]
        +-aggregate_list=
          +-$agg1#3 :=
            +-AggregateFunctionCall(GoogleSQL:string_agg(STRING) -> STRING)
              +-ColumnRef(type=STRING, column=$array.x#1)
              +-order_by_item_list=
                +-OrderByItem
                  +-column_ref=
                  | +-ColumnRef(type=STRING, type_annotation_map={Collation:\"und:ci\"}, \
             column=$orderby.$orderbycol1#2{Collation:\"und:ci\"})
                  +-collation=und:ci
",
        "an in-aggregate ORDER BY resolves through the same `ResolveOrderByItems` a query \
         ORDER BY does (`resolver_expr.cc:10381`), which runs \
         `CollationAnnotation::ResolveCollationForResolvedOrderByItem` under \
         FEATURE_COLLATION_SUPPORT, so the item's `collation` and the computed key column's \
         annotation are both upstream's. bigquerysql built both empty, so smallquery, which \
         executes its trees, answered `STRING_AGG(col ORDER BY COLLATE(col,'und:ci'))` over \
         `a,B,d,C,e` with `B,C,a,d,e` where BigQuery answers `a,B,C,d,e`. It cannot be a row in \
         `tests/upstream_analyze/cases.txt`: the comparator's catalog has no `collate` under \
         its own request options, so that row would measure the fixture",
    );
}

#[test]
fn greatest_and_least_carry_an_operation_collation_rather_than_only_propagating_one() {
    for (name, sql) in [
        (
            "GREATEST",
            "SELECT GREATEST(COLLATE('B','und:ci'), 'a') AS g",
        ),
        ("LEAST", "SELECT LEAST(COLLATE('B','und:ci'), 'a') AS g"),
    ] {
        let lowercase = name.to_lowercase();
        assert_eq!(
            upstream(sql),
            format!(
                "\
QueryStmt
+-output_column_list=
| +-$query.g#1{{Collation:\"und:ci\"}} AS g [STRING]
+-query=
  +-ProjectScan
    +-column_list=[$query.g#1{{Collation:\"und:ci\"}}]
    +-expr_list=
    | +-g#1 :=
    |   +-FunctionCall(GoogleSQL:{lowercase}(repeated(2) STRING) -> STRING)
    |     +-type_annotation_map={{Collation:\"und:ci\"}}
    |     +-FunctionCall(GoogleSQL:collate(STRING, STRING) -> STRING)
    |     | +-type_annotation_map={{Collation:\"und:ci\"}}
    |     | +-Literal(type=STRING, value=\"B\")
    |     | +-Literal(type=STRING, value=\"und:ci\", preserve_in_literal_remover=TRUE)
    |     +-Literal(type=STRING, value=\"a\")
    |     +-collation_list=[und:ci]
    +-input_scan=
      +-SingleRowScan
"
            ),
            "`collation_list` is the operation collation, and it is what says {name} *compares* \
             under the collation rather than only handing it on."
        );
    }
}

use bigquerysql::{
    Type, resolved as r,
    types::{GraphElementKind, GraphElementType, GraphPathType, GraphPropertyType, StructField},
};
use bigquerysql_compliance::reference::dump as upstream_dump;
use std::sync::Arc;

#[test]
fn measure_columns_render_the_result_type_in_upstream_spelling() {
    let column = r::ResolvedColumn::new(
        12,
        "MeasureTable_SingleKey",
        "measure_ratio_price_to_quantity",
        Type::Measure(Arc::new(bigquerysql::types::MeasureType::new(
            Type::Float64,
        ))),
    );
    let expr = r::Expr::ColumnRef {
        column,
        is_correlated: false,
    };
    assert_eq!(
        upstream_dump::upstream_expression_debug_string(&expr),
        "ColumnRef(type=MEASURE<DOUBLE>, column=MeasureTable_SingleKey.measure_ratio_price_to_quantity#12)\n",
        "measures.test keeps a measure's output type inside its opaque MEASURE wrapper",
    );
}

fn graph_query_dump(sql: &str) -> String {
    let catalog = bigquerysql_compliance::reference::catalog::sample_catalog();
    let statement = bigquerysql::analyze(sql, &catalog)
        .expect("the sample graph query resolves")
        .into_statement();
    super::assert_well_formed(sql, &statement);
    upstream_dump::upstream_debug_string(&statement)
}

#[test]
fn graph_labels_include_the_graph_reference_in_node_and_edge_scans() {
    let tree =
        graph_query_dump("GRAPH aml MATCH (n:Person|Account)-[e:Transfer]->(m) RETURN n.id AS id");
    let labels: Vec<_> = tree
        .lines()
        .filter_map(|line| line.split_once("GraphLabel(").map(|(_, label)| label))
        .collect();
    assert_eq!(
        labels,
        [
            "parse_location=19-25, label=aml.Person)",
            "parse_location=26-33, label=aml.Account)",
            "parse_location=38-46, label=aml.Transfer)",
        ],
        "googlesql-frontend renders catalog labels with their FullName, including labels \
         nested under GraphLabelNaryExpr; wildcards carry no catalog label"
    );
}

#[test]
fn graph_path_debug_types_name_the_node_and_edge_in_nested_types() {
    let tree = graph_query_dump(
        "GRAPH aml MATCH p=(n:Person)-[e:Transfer]->(m:Account) \
         RETURN ARRAY_LENGTH([STRUCT(p AS path)]) AS size",
    );
    let path = "PATH<node: GRAPH_NODE(aml)<age UINT32, balance UINT64, birthday DATE, \
                data BYTES, id INT64, name STRING>, edge: GRAPH_EDGE(aml)<accountId INT64, \
                amount UINT64, targetAccountId INT64>>";
    assert!(
        tree.contains(&format!("array_length(ARRAY<STRUCT<path {path}>>)",)),
        "GraphPathType::DebugStringImpl names its two components, including when nested \
         inside ARRAY and STRUCT; this function signature is recorded by googlesql-frontend\n{tree}"
    );
    assert!(tree.contains(&format!("ColumnRef(type={path}, column=$graph_table.p#4)")));
}

#[test]
fn sample_graph_uint32_properties_keep_their_recorded_type() {
    let tree = graph_query_dump("GRAPH aml MATCH (n:Person) RETURN n.age AS age");
    assert!(tree.contains("$graph_table.age#2 AS age [UINT32]"));
    assert!(tree.contains("GraphGetElementProperty\n"));
    assert!(tree.contains("+-type=UINT32\n"));
    assert!(
        tree.contains("+-property=age(UINT32)"),
        "the upstream aml fixture declares Person.age UINT32; the type appears in both \
         the output column and property expression rather than being a rendering mismatch\n{tree}"
    );
}

fn checked_expression_dump(expression: r::Expr) -> String {
    let column = r::ResolvedColumn::new(1, "$query", "value", expression.ty().clone());
    let statement = r::Statement::Query(r::QueryStmt {
        hint_list: Vec::new(),
        output_columns: vec![r::OutputColumn {
            name: "value".into(),
            column: column.clone(),
        }],
        is_value_table: false,
        query: r::Scan::Project(r::ProjectScan {
            hint_list: Vec::new(),
            input: r::ScanSpine::new(r::Scan::SingleRow),
            exprs: vec![r::ComputedColumn {
                column: column.clone(),
                expr: expression.clone(),
            }],
            column_list: vec![column],
            is_ordered: false,
            node_source: None,
        }),
    });
    super::assert_well_formed("renderer expression fixture", &statement);
    upstream_dump::upstream_expression_debug_string(&expression)
}

fn typed_null(ty: Type) -> r::Expr {
    r::Expr::Literal {
        value: r::Value::Null,
        ty,
        has_explicit_type: true,
        float_literal_id: Default::default(),
    }
}

#[test]
fn graph_property_debug_types_recurse_without_abbreviating_fields() {
    let node = Arc::new(GraphElementType::new(
        ["catalog-name", "social"],
        GraphElementKind::Node,
        vec![GraphPropertyType::new(
            "a b",
            Type::Struct(
                vec![
                    StructField::named("a", Type::Float64),
                    StructField::named("b", Type::Float32),
                    StructField::named("c", Type::Uint32),
                    StructField::named("d", Type::Float64),
                ]
                .into(),
            ),
        )],
    ));
    let edge = Arc::new(GraphElementType::new(
        ["catalog-name", "social"],
        GraphElementKind::Edge,
        Vec::new(),
    ));
    let path = Type::GraphPath(GraphPathType::new(node, edge).into());
    assert_eq!(
        checked_expression_dump(typed_null(path)),
        "Literal(type=PATH<node: GRAPH_NODE(`catalog-name`.social)<`a b` \
         STRUCT<a DOUBLE, b FLOAT, c UINT32, d DOUBLE>>, \
         edge: GRAPH_EDGE(`catalog-name`.social)<>>, value=NULL, has_explicit_type=TRUE)\n",
        "GraphElementType::DebugStringImpl recursively prints every property type; it does \
         not use TypeName, which abbreviates nested properties and spells external float names. \
         TypeFactory::FindOrCreateCatalogName records the reference with IdentifierPathToString"
    );
}

#[test]
fn graph_measure_definitions_keep_named_property_refs_and_inner_sql() {
    let catalog = bigquerysql_compliance::reference::catalog::sample_catalog();
    let sql = "CREATE PROPERTY GRAPH g NODE TABLES (KeyValue KEY(key) PROPERTIES(MEASURE(SUM(k)) AS metric, key AS k, value))";
    let statement = bigquerysql::analyze(sql, &catalog)
        .unwrap()
        .into_statement();
    super::assert_well_formed(sql, &statement);
    let r::Statement::CreatePropertyGraph(graph) = &statement else {
        unreachable!()
    };
    let definitions = &graph.node_table_list[0].property_definition_list;
    assert_eq!(
        definitions
            .iter()
            .map(|definition| definition.property_declaration_name.as_str())
            .collect::<Vec<_>>(),
        ["k", "value", "metric"]
    );
    assert_eq!(
        upstream_dump::upstream_expression_debug_string(&definitions[2].expr),
        "AggregateFunctionCall(GoogleSQL:sum(INT64) -> INT64)\n+-CatalogColumnRef(type=INT64, name=\"k\")\n",
        "googlesql-frontend 0.12.0, GoogleSQL a09b0bd, 2026-10-24: a graph property reference has a name and no catalog column"
    );
    let tree = upstream_dump::upstream_debug_string(&statement);
    assert!(tree.contains("+-sql=\"SUM(k)\"\n|       +-property_declaration_name=\"metric\"\n|       +-is_measure=TRUE"), "{tree}");
}

#[test]
fn graph_measure_property_references_keep_the_written_name_case() {
    let catalog = bigquerysql_compliance::reference::catalog::sample_catalog();
    let sql = "CREATE PROPERTY GRAPH g NODE TABLES (KeyValue KEY(key) PROPERTIES(MEASURE(SUM(K)) AS metric, key AS k, value))";
    let statement = bigquerysql::analyze(sql, &catalog)
        .unwrap()
        .into_statement();
    super::assert_well_formed(sql, &statement);
    let r::Statement::CreatePropertyGraph(graph) = &statement else {
        unreachable!()
    };
    let expr = &graph.node_table_list[0].property_definition_list[2].expr;
    assert_eq!(
        upstream_dump::upstream_expression_debug_string(expr),
        "AggregateFunctionCall(GoogleSQL:sum(INT64) -> INT64)\n+-CatalogColumnRef(type=INT64, name=\"K\")\n",
        "googlesql-frontend 0.12.0, GoogleSQL a09b0bd, 2026-10-24 retains the written spelling independently of the scalar property declaration"
    );
}

#[test]
fn agg_renders_its_measure_argument_and_full_result_signature() {
    use bigquerysql::{Column, SimpleCatalog, SimpleTable, types::MeasureType};
    let mut columns = vec![
        Column::new("key", Type::Int64),
        Column::new("country", Type::String),
        Column::new("quantity", Type::Int64),
        Column::new("price", Type::Int64),
    ];
    for name in [
        "measure_count_star",
        "measure_count_star_per_key",
        "measure_count_distinct_key",
        "measure_count_key_per_key",
        "measure_sum_quantity",
        "measure_sum_price",
        "measure_sum_price_times_quantity",
        "measure_ratio_price_to_quantity",
        "measure_ratio_price_to_quantity_per_key",
        "measure_complex_ratio_metric",
    ] {
        let result = if name.contains("ratio") {
            Type::Float64
        } else {
            Type::Int64
        };
        columns.push(Column::new(
            name,
            Type::Measure(Arc::new(MeasureType::new(result))),
        ));
    }
    let catalog =
        SimpleCatalog::new().with_table(SimpleTable::new("MeasureTable_SingleKey", columns));
    let sql = "SELECT AGG(measure_sum_quantity) FROM MeasureTable_SingleKey";
    let statement = bigquerysql::analyze(sql, &catalog)
        .unwrap()
        .into_statement();
    super::assert_well_formed(sql, &statement);
    assert_eq!(upstream_dump::upstream_debug_string(&statement), "\
QueryStmt
+-output_column_list=
| +-$aggregate.$agg1#15 AS `$col1` [INT64]
+-query=
  +-ProjectScan
    +-column_list=[$aggregate.$agg1#15]
    +-input_scan=
      +-AggregateScan
        +-column_list=[$aggregate.$agg1#15]
        +-input_scan=
        | +-TableScan(column_list=[MeasureTable_SingleKey.measure_sum_quantity#9], table=MeasureTable_SingleKey, column_index_list=[8])
        +-aggregate_list=
          +-$agg1#15 :=
            +-AggregateFunctionCall(GoogleSQL:AGG(MEASURE<INT64>) -> INT64)
              +-ColumnRef(type=MEASURE<INT64>, column=MeasureTable_SingleKey.measure_sum_quantity#9)
", "googlesql-frontend 0.12.0 at GoogleSQL a09b0bd95dd55dba9478eb8f20a3971bc9e30b70, FEATURE_ENABLE_MEASURES with the sample catalog");
}

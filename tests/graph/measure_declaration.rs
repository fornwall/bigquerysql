use crate::analysis::assert_outcomes_against;
use bigquerysql::resolved::{self as r, visit::Visitable};
use bigquerysql::{Column, SimpleCatalog, SimpleTable, Type};

fn catalog() -> SimpleCatalog {
    SimpleCatalog::new().with_table(SimpleTable::new(
        "nodes",
        vec![
            Column::new("key", Type::Int64),
            Column::new("quantity", Type::Int64),
            Column::new("price", Type::Int64),
        ],
    ))
}

fn statement(properties: &str) -> r::Statement {
    super::support::analyzed_against(
        &catalog(),
        &format!("CREATE PROPERTY GRAPH g NODE TABLES (nodes KEY(key) PROPERTIES({properties}))"),
    )
}

#[test]
fn measures_bind_forward_scalar_properties_without_minting_scan_columns() {
    let r::Statement::CreatePropertyGraph(graph) =
        statement("MEASURE(SUM(q)) AS metric, quantity AS q, key")
    else {
        panic!("graph declaration")
    };
    let definitions = &graph.node_table_list[0].property_definition_list;
    assert_eq!(
        definitions
            .iter()
            .map(|definition| definition.property_declaration_name.as_str())
            .collect::<Vec<_>>(),
        ["q", "key", "metric"]
    );
    assert!(!definitions[0].is_measure);
    let measure = &definitions[2];
    assert!(measure.is_measure);
    assert_eq!(measure.sql, "SUM(q)");
    assert_eq!(measure.expr.ty(), &Type::Int64);
    let r::Expr::AggregateFunctionCall(call) = &measure.expr else {
        panic!("inline aggregate")
    };
    assert_eq!(
        call.args,
        [r::Expr::CatalogColumnRef {
            name: "q".into(),
            ty: Type::Int64
        }]
    );
    assert_eq!(graph.node_table_list[0].input_scan.column_list.len(), 2);
}

#[test]
fn measure_results_keep_scalar_expressions_and_complete_struct_types() {
    for properties in [
        "key, quantity, price, MEASURE(SUM(quantity) / SUM(price)) AS ratio",
        "key, quantity * price AS extended, MEASURE(SUM(extended)) AS total",
        "key, quantity AS q, MEASURE(COUNT(DISTINCT q)) AS metric",
        "key, quantity AS q, MEASURE(MIN(q)) AS smallest, MEASURE(MAX(q)) AS largest, MEASURE(AVG(q)) AS average, MEASURE(COUNT(q)) AS num",
        "key, quantity AS q, MEASURE(COUNT(IF(q > 0, q, NULL))) AS metric",
    ] {
        statement(properties);
    }
    let r::Statement::CreatePropertyGraph(graph) =
        statement("key, quantity AS q, MEASURE(STRUCT(SUM(q) AS total)) AS metric")
    else {
        panic!("graph declaration")
    };
    let measure = &graph.node_table_list[0].property_definition_list[2];
    assert!(
        matches!(measure.expr.ty(), Type::Struct(fields) if fields.len() == 1 && fields[0].name.as_deref() == Some("total") && fields[0].ty == Type::Int64)
    );
}

#[test]
fn validation_keeps_property_references_inside_their_measure_definition() {
    let original = statement("key, quantity AS q, MEASURE(SUM(q)) AS metric");
    for mutation in 0..4 {
        let mut modified = original.clone();
        let r::Statement::CreatePropertyGraph(graph) = &mut modified else {
            unreachable!()
        };
        let direct_column = graph.node_table_list[0].key_list[0].clone();
        let measure = &mut graph.node_table_list[0].property_definition_list[2];
        let r::Expr::AggregateFunctionCall(call) = &mut measure.expr else {
            unreachable!()
        };
        match mutation {
            0 => measure.is_measure = false,
            1 => {
                call.args[0] = r::Expr::CatalogColumnRef {
                    name: "missing".into(),
                    ty: Type::Int64,
                }
            }
            2 => {
                call.args[0] = r::Expr::CatalogColumnRef {
                    name: "q".into(),
                    ty: Type::String,
                }
            }
            3 => call.args[0] = direct_column,
            _ => unreachable!(),
        }
        assert!(
            r::validate::validate(&modified)
                .iter()
                .any(|violation| violation.kind == r::validate::ViolationKind::BadGraphReference),
            "mutation {mutation}"
        );
    }
    let reference = r::Expr::CatalogColumnRef {
        name: "q".into(),
        ty: Type::Int64,
    };
    let mut query = super::support::analyzed_against(&catalog(), "SELECT 1 AS x");
    let r::Statement::Query(query_stmt) = &mut query else {
        unreachable!()
    };
    let r::Scan::Project(project) = &mut query_stmt.query else {
        unreachable!()
    };
    project.exprs[0].expr = reference;
    assert!(
        r::validate::validate(&query)
            .iter()
            .any(|violation| violation.kind == r::validate::ViolationKind::BadGraphReference)
    );
}

#[test]
fn measure_source_keys_and_references_survive_pruning() {
    let r::Statement::CreatePropertyGraph(graph) =
        statement("quantity, MEASURE(SUM(quantity)) AS metric")
    else {
        unreachable!()
    };
    let node = &graph.node_table_list[0];
    assert_eq!(node.input_scan.column_index_list, [0, 1]);
    assert!(
        matches!(&node.key_list[0], r::Expr::ColumnRef { column, .. } if column.name.as_ref() == "key")
    );
    assert_eq!(
        node.property_definition_list[1]
            .expr
            .descendants()
            .filter(|node| matches!(node.as_expr(), Some(r::Expr::CatalogColumnRef { .. })))
            .count(),
        1
    );
}

#[test]
fn collated_graph_properties_are_explicitly_unimplemented_with_measures() {
    for properties in [
        "key, COLLATE(CAST(quantity AS STRING), 'und:ci') AS q, MEASURE(MAX(q)) AS metric",
        "key, MEASURE(MAX(q)) AS metric, COLLATE(CAST(quantity AS STRING), 'und:ci') AS q",
        "key, CAST(quantity AS STRING) AS q, MEASURE(COLLATE(MAX(q), 'und:ci')) AS metric",
    ] {
        let sql = format!(
            "CREATE PROPERTY GRAPH g NODE TABLES (nodes KEY(key) PROPERTIES({properties}))"
        );
        let error = super::support::rejected_against(&catalog(), &sql);
        assert!(
            matches!(error.kind(), bigquerysql::ErrorKind::Unsupported),
            "{error}"
        );
        assert!(
            error
                .to_string()
                .contains("collation metadata on graph properties"),
            "{error}"
        );
    }
    statement("key, CAST(quantity AS STRING) AS q, MEASURE(MAX(q)) AS metric");
}

#[test]
fn measure_property_names_are_unique_across_the_graph() {
    // BigQuery dry runs via bq_oracle.py on 2026-10-24 and native
    // graph_ddl_resolver.cc::ValidateIdentical(PropertyDeclarationWithIsMeasure)
    assert_outcomes_against(
        &catalog(),
        &[
            (
                "CREATE PROPERTY GRAPH g NODE TABLES (nodes AS n KEY(key) PROPERTIES(key, quantity, MEASURE(SUM(quantity)) AS metric), nodes AS m KEY(key) PROPERTIES(key, quantity, MEASURE(SUM(quantity)) AS metric))",
                "Property 'metric' is defined as MEASURE, but there are other declarations with the same name at [1:165]",
            ),
            (
                "CREATE PROPERTY GRAPH g NODE TABLES (nodes AS n KEY(key) PROPERTIES(key, quantity, MEASURE(SUM(quantity)) AS metric), nodes AS m KEY(key) PROPERTIES(key, quantity AS metric))",
                "Property 'metric' is defined as MEASURE, but there are other declarations with the same name at [1:84]",
            ),
            (
                "CREATE PROPERTY GRAPH g NODE TABLES (nodes AS n KEY(key) PROPERTIES(key, quantity AS metric), nodes AS m KEY(key) PROPERTIES(key, quantity, MEASURE(SUM(quantity)) AS metric))",
                "Property 'metric' is defined as MEASURE, but there are other declarations with the same name at [1:141]",
            ),
            (
                "CREATE PROPERTY GRAPH g NODE TABLES (nodes AS n KEY(key) PROPERTIES(key, quantity, MEASURE(SUM(quantity)) AS metric), nodes AS m KEY(key) PROPERTIES(key, CAST(quantity AS STRING) AS metric))",
                "Property 'metric' is defined as MEASURE, but there are other declarations with the same name at [1:84]",
            ),
            (
                "CREATE PROPERTY GRAPH g NODE TABLES (nodes AS n KEY(key) PROPERTIES(key, quantity, MEASURE(SUM(quantity)) AS metric), nodes AS m KEY(key) PROPERTIES(key, unknown_name AS metric))",
                "Unrecognized name: unknown_name at [1:155]",
            ),
        ],
    );
}

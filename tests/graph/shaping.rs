use std::sync::Arc;

use crate::analysis::assert_outcomes_against;
use bigquerysql::{
    Column, SimpleCatalog, SimpleTable, Type,
    catalog::{
        GraphNodeTable, InstalledGraphElementLabel, InstalledGraphElementTable,
        InstalledGraphPropertyDeclaration, InstalledGraphPropertyDefinition, SimplePropertyGraph,
        Table,
    },
    resolved as r,
};

fn catalog() -> SimpleCatalog {
    let id = Arc::new(InstalledGraphPropertyDeclaration::new("id", Type::Int64));
    let person = Arc::new(InstalledGraphElementLabel::new(
        "Person",
        vec![Arc::clone(&id)],
    ));
    let input: Arc<dyn Table> = Arc::new(SimpleTable::new(
        "people",
        vec![Column::new("person_id", Type::Int64)],
    ));
    let node = Arc::new(GraphNodeTable::new(InstalledGraphElementTable::new(
        "PersonTable",
        ["g"],
        input,
        vec![0],
        vec![Arc::clone(&person)],
        vec![InstalledGraphPropertyDefinition::from_input_column(
            Arc::clone(&id),
            0,
        )],
    )));
    SimpleCatalog::new().with_property_graph(SimplePropertyGraph::with_schema(
        ["g"],
        vec![id],
        vec![person],
        vec![node],
        Vec::new(),
    ))
}

fn analyzed(sql: &str) -> r::Statement {
    super::support::analyzed_against(&catalog(), sql)
}

fn graph_table(statement: &r::Statement) -> &r::GraphTableScan {
    let r::Statement::Query(query) = statement else {
        panic!("a SELECT resolves as a query")
    };
    let r::Scan::Project(project) = &query.query else {
        panic!("the outer SELECT is a projection")
    };
    let r::Scan::GraphTable(table) = &*project.input else {
        panic!("GRAPH_TABLE is the SELECT input")
    };
    table
}

#[test]
fn direct_columns_are_computed_at_the_graph_table_boundary() {
    let statement = analyzed("SELECT one FROM GRAPH_TABLE(g MATCH (n) COLUMNS(1 AS one))");
    let table = graph_table(&statement);
    assert!(matches!(&*table.input_scan, r::Scan::GraphPattern(_)));
    assert_eq!(table.shape_expr_list.len(), 1);
    assert_eq!(table.column_list.len(), 1);
    assert_eq!(table.column_list[0].table_name.as_ref(), "$graph_table");
    assert_eq!(table.column_list[0].name.as_ref(), "one");
    assert!(matches!(
        table.shape_expr_list[0].expr,
        r::Expr::Literal {
            value: r::Value::Int64(1),
            ..
        }
    ));
}

#[test]
fn direct_columns_resolve_graph_properties_with_catalog_identity() {
    let statement = analyzed("SELECT id FROM GRAPH_TABLE(g MATCH (n) COLUMNS(n.id AS id))");
    let table = graph_table(&statement);
    let r::Expr::GraphGetElementProperty(property) = &table.shape_expr_list[0].expr else {
        panic!("n.id resolves as GraphGetElementProperty")
    };
    assert_eq!(property.property.name(), "id");
    assert_eq!(property.ty, Type::Int64);
}

#[test]
fn element_dot_star_expands_the_static_property_union() {
    let statement = analyzed("SELECT id FROM GRAPH_TABLE(g MATCH (n) COLUMNS(n.*))");
    let table = graph_table(&statement);
    assert_eq!(table.column_list.len(), 1);
    assert_eq!(table.column_list[0].name.as_ref(), "id");
    assert!(matches!(
        table.shape_expr_list[0].expr,
        r::Expr::GraphGetElementProperty(_)
    ));
}

#[test]
fn omitted_columns_exposes_named_elements_when_the_feature_is_enabled() {
    let statement = analyzed("SELECT n.id FROM GRAPH_TABLE(g MATCH (n))");
    let table = graph_table(&statement);
    assert!(table.shape_expr_list.is_empty());
    assert_eq!(table.column_list.len(), 1);
    assert_eq!(table.column_list[0].name.as_ref(), "n");
    assert_eq!(table.column_list[0].table_name.as_ref(), "$element_table");
}

#[test]
fn the_graph_table_shape_clause_keeps_upstreams_refusals() {
    assert_outcomes_against(
        &catalog(),
        &[
            (
                "SELECT * FROM GRAPH_TABLE(g MATCH (n) COLUMNS(1))",
                "A name must be explicitly defined for this column at [1:47]",
            ),
            (
                "SELECT * FROM GRAPH_TABLE(g MATCH (n) COLUMNS(1 AS id, 2 AS id))",
                "Ambiguous name: id at [1:47]",
            ),
            (
                "SELECT * FROM GRAPH_TABLE(g MATCH (n) COLUMNS(*))",
                "Argument * can only be used in COUNT(*) at [1:47]",
            ),
            (
                "SELECT * FROM GRAPH_TABLE(g MATCH (n) COLUMNS(n.* EXCEPT(id)))",
                "Dot-star is only supported in SELECT expression at [1:47]",
            ),
            (
                "SELECT * FROM GRAPH_TABLE(g MATCH (n) COLUMNS(* EXCEPT(n)))",
                "Unhandled select-list expression for node kind StarWithModifiers at [1:47]",
            ),
        ],
    );
}

#[test]
fn a_match_hint_reaches_the_pattern_scan_through_the_setter_the_dump_reads_back() {
    let statement =
        analyzed("SELECT n IS NULL AS absent FROM GRAPH_TABLE(g MATCH @{key=match_hint} (n))");
    assert_eq!(
        statement.debug_string(),
        "\
QueryStmt
  output_columns:
    absent := $query.absent#2 [BOOL]
  ProjectScan [$query.absent#2]
    absent#2 := $is_null(ColumnRef($element_table.n#1) [GRAPH_NODE(g)<id INT64>]) [BOOL]
    GraphTableScan(g) [$element_table.n#1]
      GraphPatternScan [$element_table.n#1]
        hints: key = Literal(String(\"match_hint\")) [STRING]
        GraphPathScan [$element_table.n#1]
          head: $element_table.n#1, tail: $element_table.n#1
          GraphNodeScan [$element_table.n#1]
            label: (% | !%)
            targets: [g.PersonTable]
",
        "the hint travels through both halves of `scan_base.rs`'s GraphPattern row and nothing \
         else, so a test reading `pattern.hint_list` off the struct exercises neither"
    );
}

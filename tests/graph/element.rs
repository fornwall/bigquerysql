use super::support::inner_linear as linear;
use bigquerysql::ErrorKind;
use bigquerysql::dialect::ErrorExt as _;
use std::sync::Arc;

use bigquerysql::analyze;
use bigquerysql::{
    AnalysisKind, Catalog, Column, SimpleCatalog, SimpleTable, Type,
    catalog::{
        CatalogError, GraphEdgeTable, GraphNodeTable, InstalledGraphElementLabel,
        InstalledGraphElementTable, InstalledGraphNodeTableReference,
        InstalledGraphPropertyDeclaration, InstalledGraphPropertyDefinition, PropertyGraph,
        SimpleConstant, SimplePropertyGraph, Table,
    },
    resolved as r,
};

struct Fixture {
    catalog: SimpleCatalog,
    person: Arc<GraphNodeTable>,
    unlabeled: Arc<GraphNodeTable>,
    knows: Arc<GraphEdgeTable>,
}

fn table(name: &str, columns: Vec<(&str, Type)>) -> Arc<dyn Table> {
    Arc::new(SimpleTable::new(
        name,
        columns
            .into_iter()
            .map(|(name, ty)| Column::new(name, ty))
            .collect(),
    ))
}

fn fixture() -> Fixture {
    let id = Arc::new(InstalledGraphPropertyDeclaration::new("id", Type::Int64));
    let since = Arc::new(InstalledGraphPropertyDeclaration::new("since", Type::Date));
    let person_label = Arc::new(InstalledGraphElementLabel::new(
        "Person",
        vec![Arc::clone(&id)],
    ));
    let knows_label = Arc::new(InstalledGraphElementLabel::new(
        "Knows",
        vec![Arc::clone(&since)],
    ));

    let person = Arc::new(GraphNodeTable::new(InstalledGraphElementTable::new(
        "PersonTable",
        ["g"],
        table("people", vec![("person_id", Type::Int64)]),
        vec![0],
        vec![Arc::clone(&person_label)],
        vec![InstalledGraphPropertyDefinition::from_input_column(
            Arc::clone(&id),
            0,
        )],
    )));
    let unlabeled = Arc::new(GraphNodeTable::new(InstalledGraphElementTable::new(
        "UnlabeledTable",
        ["g"],
        table("unlabeled", vec![("node_id", Type::Int64)]),
        vec![0],
        Vec::new(),
        Vec::new(),
    )));
    let knows = Arc::new(GraphEdgeTable::new(
        InstalledGraphElementTable::new(
            "KnowsTable",
            ["g"],
            table(
                "knows",
                vec![
                    ("source_id", Type::Int64),
                    ("destination_id", Type::Int64),
                    ("since", Type::Date),
                ],
            ),
            vec![0, 1],
            vec![Arc::clone(&knows_label)],
            vec![InstalledGraphPropertyDefinition::from_input_column(
                Arc::clone(&since),
                2,
            )],
        ),
        InstalledGraphNodeTableReference::new(Arc::clone(&person), vec![0], vec![0]),
        InstalledGraphNodeTableReference::new(Arc::clone(&person), vec![1], vec![0]),
    ));
    let graph = SimplePropertyGraph::with_schema(
        ["g"],
        vec![id, since],
        vec![person_label, knows_label],
        vec![Arc::clone(&person), Arc::clone(&unlabeled)],
        vec![Arc::clone(&knows)],
    );
    Fixture {
        catalog: SimpleCatalog::new()
            .with_property_graph(graph)
            .with_constant(SimpleConstant::new(
                ["TestConstantString"],
                Type::String,
                r::Value::String("foo".into()),
            )),
        person,
        unlabeled,
        knows,
    }
}

fn analyzed_with(fixture: &Fixture, sql: &str) -> r::Statement {
    super::support::analyzed_against(&fixture.catalog, sql)
}

fn analyzed(sql: &str) -> r::Statement {
    analyzed_with(&fixture(), sql)
}

fn rejected(sql: &str) -> bigquerysql::Error {
    super::support::rejected_against(&fixture().catalog, sql)
}

#[test]
fn statement_outputs_reject_graph_types_nested_in_arrays_and_structs_in_output_order() {
    use crate::analysis::assert_outcomes_against;
    // BigQuery dry runs on 2026-10-21, sq_scratch.ggraph_20261021_audit, scripts/bq_oracle.py;
    // graph name replaced with this catalog's
    assert_outcomes_against(
        &fixture().catalog,
        &[
            (
                "GRAPH g MATCH (n) RETURN n",
                "Returning expressions of type GRAPH_ELEMENT is not allowed at [1:1]",
            ),
            (
                "  GRAPH g MATCH (n) RETURN [STRUCT(n)] AS a",
                "Returning expressions of type GRAPH_ELEMENT is not allowed at [1:3]",
            ),
            (
                "@{unknown=1} SELECT n FROM GRAPH_TABLE(g MATCH(n) RETURN n)",
                "Returning expressions of type GRAPH_ELEMENT is not allowed at [1:14]",
            ),
            (
                "GRAPH g MATCH p=(n) RETURN STRUCT(p,n) AS s",
                "Returning expressions of type GRAPH_PATH is not allowed at [1:1]",
            ),
            (
                "GRAPH g MATCH p=(n) RETURN STRUCT(n,p) AS s",
                "Returning expressions of type GRAPH_ELEMENT is not allowed at [1:1]",
            ),
            (
                "GRAPH g MATCH p=(n) RETURN [p] AS a",
                "Returning expressions of type GRAPH_PATH is not allowed at [1:1]",
            ),
            (
                "SELECT AS VALUE n FROM GRAPH_TABLE(g MATCH(n) RETURN n)",
                "Returning expressions of type GRAPH_ELEMENT is not allowed at [1:1]",
            ),
            (
                "SELECT AS STRUCT n FROM GRAPH_TABLE(g MATCH(n) RETURN n)",
                "Returning expressions of type GRAPH_ELEMENT is not allowed at [1:1]",
            ),
        ],
    );
}

#[test]
fn graph_values_may_cross_internal_query_boundaries_without_becoming_statement_outputs() {
    for sql in [
        "SELECT 1 FROM GRAPH_TABLE(g MATCH(n) RETURN n)",
        "SELECT 1 FROM (SELECT n FROM GRAPH_TABLE(g MATCH(n) RETURN n))",
        "WITH t AS (SELECT n FROM GRAPH_TABLE(g MATCH(n:Person) RETURN n)) SELECT n.id FROM t",
        "GRAPH g MATCH(n:Person) RETURN n NEXT RETURN n.id",
    ] {
        analyzed(sql);
    }
}

#[test]
fn published_graph_types_are_rejected_when_a_stored_body_is_created() {
    for sql in [
        "CREATE VIEW sq.v AS SELECT n FROM GRAPH_TABLE(g MATCH(n) RETURN n)",
        "CREATE MATERIALIZED VIEW sq.v AS SELECT n FROM GRAPH_TABLE(g MATCH(n) RETURN n)",
        "CREATE TABLE sq.t AS SELECT n FROM GRAPH_TABLE(g MATCH(n) RETURN n)",
        "CREATE TABLE FUNCTION sq.f() AS (SELECT n FROM GRAPH_TABLE(g MATCH(n) RETURN n))",
        "CREATE FUNCTION sq.f() AS ((SELECT n FROM GRAPH_TABLE(g MATCH(n) RETURN n) LIMIT 1))",
        "EXPORT DATA OPTIONS(uri='gs://bucket/rows*.json', format='JSON') AS SELECT n FROM GRAPH_TABLE(g MATCH(n) RETURN n)",
    ] {
        assert_eq!(
            rejected(sql).to_string(),
            "Returning expressions of type GRAPH_ELEMENT is not allowed at [1:1]",
            "{sql}; measured with scripts/bq_oracle.py against sq_scratch.ggraph_20261021_audit on 2026-10-21",
        );
    }
}

#[test]
fn graph_output_rejection_follows_resolution_and_precedes_product_output_checks() {
    assert_eq!(
        rejected("GRAPH g MATCH(n) RETURN n, missing").message(),
        "Unrecognized name: missing",
    );
    for sql in [
        "SELECT n, COLLATE('x','binary') AS c FROM GRAPH_TABLE(g MATCH(n) RETURN n)",
        "SELECT n AS `a!` FROM GRAPH_TABLE(g MATCH(n) RETURN n)",
        "SELECT n, STRUCT(1 AS x, 2 AS X) AS s FROM GRAPH_TABLE(g MATCH(n) RETURN n)",
    ] {
        assert_eq!(
            rejected(sql).message(),
            "Returning expressions of type GRAPH_ELEMENT is not allowed",
            "{sql}; measured with scripts/bq_oracle.py on 2026-10-21",
        );
    }
    assert_eq!(
        rejected(
            "CREATE VIEW sq.v OPTIONS(unknown=1) AS SELECT n FROM GRAPH_TABLE(g MATCH(n) RETURN n)"
        )
        .message(),
        "Unknown option: unknown",
    );
}

fn pattern(statement: &r::Statement) -> &r::GraphPatternScan {
    let r::Scan::GraphPattern(pattern) = &linear(statement).scan_list[0] else {
        panic!("MATCH resolves to GraphPatternScan")
    };
    pattern
}

fn path(statement: &r::Statement) -> &r::GraphPathScan {
    let r::Scan::GraphPath(path) = &pattern(statement).input_scan_list[0] else {
        panic!("the pattern contains a path")
    };
    path
}

fn node(statement: &r::Statement, index: usize) -> &r::GraphNodeScan {
    let r::Scan::GraphNode(node) = &path(statement).input_scan_list[index] else {
        panic!("path input {index} is a node")
    };
    node
}

fn edge(statement: &r::Statement, index: usize) -> &r::GraphEdgeScan {
    let r::Scan::GraphEdge(edge) = &path(statement).input_scan_list[index] else {
        panic!("path input {index} is an edge")
    };
    edge
}

#[test]
fn a_labeled_directed_path_retains_catalog_targets_and_element_types() {
    let fixture = fixture();
    let statement = analyzed_with(
        &fixture,
        "GRAPH g MATCH (a:Person)-[e:Knows]->(b:Person) RETURN 1 AS x",
    );
    assert_eq!(pattern(&statement).input_scan_list.len(), 1);
    let path = path(&statement);
    assert_eq!(path.input_scan_list.len(), 3);
    let (a, e, b) = (
        node(&statement, 0),
        edge(&statement, 1),
        node(&statement, 2),
    );
    assert!(Arc::ptr_eq(
        &a.target_element_table_list[0],
        &fixture.person
    ));
    assert!(Arc::ptr_eq(
        &b.target_element_table_list[0],
        &fixture.person
    ));
    assert!(Arc::ptr_eq(&e.target_element_table_list[0], &fixture.knows));
    assert_eq!(e.orientation, r::GraphEdgeOrientation::Right);
    assert_eq!(
        path.column_list
            .iter()
            .map(|column| column.name.as_ref())
            .collect::<Vec<_>>(),
        ["a", "e", "b"]
    );

    let Type::GraphElement(a_type) = &a.column_list[0].ty else {
        panic!("node output has graph-element type")
    };
    assert!(a_type.is_node());
    assert_eq!(a_type.graph_reference(), ["g"]);
    assert_eq!(a_type.element_table_names(), ["PersonTable"]);
    assert_eq!(a_type.property_types()[0].name(), "id");
    let Type::GraphElement(e_type) = &e.column_list[0].ty else {
        panic!("edge output has graph-element type")
    };
    assert!(e_type.is_edge());
    assert_eq!(e_type.element_table_names(), ["KnowsTable"]);
    assert_eq!(e_type.property_types()[0].name(), "since");

    let dump = statement.debug_string();
    assert!(dump.contains("GraphPatternScan"));
    assert!(dump.contains("GraphNodeScan"));
    assert!(dump.contains("GraphEdgeScan"));
    assert!(dump.contains("targets: [g.PersonTable]"));
}

#[test]
fn an_unfiltered_node_matches_labeled_and_unlabeled_tables() {
    let fixture = fixture();
    let statement = analyzed_with(&fixture, "GRAPH g MATCH (n) RETURN 1 AS x");
    let node = node(&statement, 0);
    assert_eq!(node.target_element_table_list.len(), 2);
    assert!(Arc::ptr_eq(
        &node.target_element_table_list[0],
        &fixture.person
    ));
    assert!(Arc::ptr_eq(
        &node.target_element_table_list[1],
        &fixture.unlabeled
    ));
    let Type::GraphElement(node_type) = &node.column_list[0].ty else {
        panic!("node output has graph-element type")
    };
    assert_eq!(
        node_type.element_table_names(),
        ["PersonTable", "UnlabeledTable"]
    );
    assert!(matches!(
        node.label_expr,
        r::GraphLabelExpr::Nary {
            op: r::GraphLabelLogicalOp::Or,
            ..
        }
    ));
}

fn anti_alphabetical_fixture() -> SimpleCatalog {
    let zeta = Arc::new(InstalledGraphPropertyDeclaration::new("Zeta", Type::Int64));
    let apple = Arc::new(InstalledGraphPropertyDeclaration::new("apple", Type::Int64));
    let node_of = |name: &str, input: &str| {
        Arc::new(GraphNodeTable::new(InstalledGraphElementTable::new(
            name,
            ["h"],
            table(
                input,
                vec![
                    ("id", Type::Int64),
                    ("apple_col", Type::Int64),
                    ("zeta_col", Type::Int64),
                ],
            ),
            vec![0],
            Vec::new(),
            vec![
                InstalledGraphPropertyDefinition::from_input_column(Arc::clone(&apple), 1),
                InstalledGraphPropertyDefinition::from_input_column(Arc::clone(&zeta), 2),
            ],
        )))
    };
    let zulu = node_of("Zulu", "zulu");
    let alpha = node_of("alpha", "alpha");
    let mike = node_of("Mike", "mike");
    let edge_of = |name: &str, input: &str| {
        Arc::new(GraphEdgeTable::new(
            InstalledGraphElementTable::new(
                name,
                ["h"],
                table(
                    input,
                    vec![("source_id", Type::Int64), ("destination_id", Type::Int64)],
                ),
                vec![0, 1],
                Vec::new(),
                Vec::new(),
            ),
            InstalledGraphNodeTableReference::new(Arc::clone(&zulu), vec![0], vec![0]),
            InstalledGraphNodeTableReference::new(Arc::clone(&zulu), vec![1], vec![0]),
        ))
    };
    let yankee = edge_of("Yankee", "yankee");
    let bravo = edge_of("Bravo", "bravo");
    SimpleCatalog::new().with_property_graph(SimplePropertyGraph::with_schema(
        ["h"],
        vec![apple, zeta],
        Vec::new(),
        vec![zulu, alpha, mike],
        vec![yankee, bravo],
    ))
}

#[test]
fn target_element_tables_are_retained_in_name_order_not_declaration_order() {
    let catalog = anti_alphabetical_fixture();
    let statement = analyze("GRAPH h MATCH (a)-[e]->(b) RETURN 1 AS x", &catalog)
        .expect("the labelless pattern resolves against every element table")
        .into_statement();
    let node = node(&statement, 0);
    let edge = edge(&statement, 1);
    assert_eq!(
        node.target_element_table_list
            .iter()
            .map(|table| table.name())
            .collect::<Vec<_>>(),
        ["Mike", "Zulu", "alpha"],
        "googlesql_frontend orders `target_element_table_list` by a case-*sensitive* name \
         comparison. This graph declares Zulu, alpha, Mike so declaration order cannot pass, and \
         `alpha` is lower-case so a case-insensitive comparison cannot either",
    );
    assert_eq!(
        edge.target_element_table_list
            .iter()
            .map(|table| table.name())
            .collect::<Vec<_>>(),
        ["Bravo", "Yankee"],
        "the edge half is name-ordered too; this graph declares Yankee before Bravo, and no \
         other harness distinguishes the edge-side sort from declaration order",
    );
    let Type::GraphElement(node_type) = &node.column_list[0].ty else {
        panic!("node output has graph-element type")
    };
    assert_eq!(
        node_type.element_table_names(),
        ["alpha", "Mike", "Zulu"],
        "the element *type* owns a separate case-insensitive ordering, which \
         `validate.rs`'s `same_element_table_names` cannot see because it compares multisets",
    );
    assert_eq!(
        node_type
            .property_types()
            .iter()
            .map(bigquerysql::types::GraphPropertyType::name)
            .collect::<Vec<_>>(),
        ["apple", "Zeta"],
        "property names take the same case-insensitive sort, observable in the printed element \
         type name only when they differ in case",
    );
}

#[test]
fn a_property_specification_becomes_a_typed_property_equality_filter() {
    let statement = analyzed("GRAPH g MATCH (n:Person {id: 7}) RETURN 1 AS x");
    let node = node(&statement, 0);
    let Some(r::Expr::FunctionCall { function, args, .. }) = &node.filter_expr else {
        panic!("the property specification becomes an equality call")
    };
    assert_eq!(function.name(), "$equal");
    assert!(matches!(args[0], r::Expr::GraphGetElementProperty(_)));
    assert!(matches!(
        args[1],
        r::Expr::Literal {
            value: r::Value::Int64(7),
            ..
        }
    ));
}

#[test]
fn label_kind_and_property_errors_precede_operator_resolution() {
    for (sql, expected) in [
        (
            "GRAPH g MATCH (n:UnknownLabel) RETURN 1 AS x",
            "ERROR: Label UnknownLabel not found in property graph g [at 1:18]",
        ),
        (
            "GRAPH g MATCH (n:Knows) RETURN 1 AS x",
            "ERROR: Label Knows is only valid for edges, but used here on a node [at 1:18]",
        ),
        (
            "GRAPH g MATCH (n:Person {missing: 1}) RETURN 1 AS x",
            "ERROR: Property missing is not exposed by element type GRAPH_NODE(g)<id INT64> \
             [at 1:26]",
        ),
        (
            "GRAPH g MATCH (n:Person) RETURN n.missing AS x",
            "ERROR: Property missing is not exposed by element type GRAPH_NODE(g)<id INT64> \
             [at 1:35]",
        ),
    ] {
        let error = rejected(sql);
        assert_eq!(error.upstream_string(), expected, "{sql}");
    }
}

#[test]
fn an_undirected_edge_retains_any_orientation() {
    let statement = analyzed("GRAPH g MATCH (a:Person)-[e]-(b:Person) RETURN 1 AS x");
    assert_eq!(
        edge(&statement, 1).orientation,
        r::GraphEdgeOrientation::Any
    );
}

#[test]
fn a_named_path_gets_the_common_node_and_edge_graph_types() {
    let statement = analyzed("GRAPH g MATCH p = (a:Person)-[e:Knows]->(b:Person) RETURN 1 AS x");
    let path = path(&statement);
    let path_column = path.path.as_ref().expect("the named path has a column");
    assert_eq!(path_column.name.as_ref(), "p");
    assert_eq!(path.column_list.last(), Some(path_column));
    let Type::GraphPath(path_type) = &path_column.ty else {
        panic!("the named path column has graph-path type")
    };
    assert_eq!(path_type.node_type().property_types()[0].name(), "id");
    assert_eq!(path_type.edge_type().property_types()[0].name(), "since");
    assert_eq!(
        path.column_list
            .iter()
            .map(|column| column.name.as_ref())
            .collect::<Vec<_>>(),
        ["a", "e", "b", "p"]
    );
    assert!(statement.debug_string().contains("path: $graph_table.p#"));
}

#[test]
fn path_length_consumes_named_paths_in_return_and_graph_table_columns() {
    for sql in [
        "GRAPH g MATCH p = (a:Person)-[e:Knows]->(b:Person) \
         RETURN PATH_LENGTH(p) AS n",
        "SELECT * FROM GRAPH_TABLE(g MATCH p = \
         (a:Person)-[e:Knows]->(b:Person) COLUMNS(PATH_LENGTH(p) AS n))",
    ] {
        let statement = analyzed(sql);
        use r::visit::{Node, Visitable};
        let call = statement
            .descendants()
            .find_map(|node| match node {
                Node::Expr(expr @ r::Expr::FunctionCall { function, .. })
                    if function.name() == "path_length" =>
                {
                    Some(expr)
                }
                _ => None,
            })
            .expect("PATH_LENGTH resolves as its typed builtin identity");
        assert_eq!(call.ty(), &Type::Int64);
    }
}

#[test]
fn graph_path_and_element_scalar_functions_keep_graph_dependent_result_types() {
    let statement = analyzed(
        "GRAPH g MATCH p = (a:Person)-[e:Knows]->(b:Person) \
         RETURN PATH_LENGTH(p) AS len, ARRAY_LENGTH(NODES(p)) AS node_count, \
         ARRAY_LENGTH(EDGES(p)) AS edge_count, ELEMENT_ID(PATH_FIRST(p)) AS first_id, \
         ELEMENT_ID(PATH_LAST(p)) AS last_id, IS_ACYCLIC(p) AS acyclic, \
         IS_TRAIL(p) AS trail, IS_SIMPLE(p) AS simple, LABELS(a) AS labels, \
         PROPERTY_NAMES(a) AS property_names, PROPERTY_EXISTS(a, id) AS has_id, \
         ELEMENT_ID(a) AS element_id, SOURCE_NODE_ID(e) AS source_id, \
         DESTINATION_NODE_ID(e) AS destination_id, \
         ELEMENT_DEFINITION_NAME(a) AS definition_name",
    );

    use r::visit::{Node, Visitable};
    let calls: Vec<_> = statement
        .descendants()
        .filter_map(|node| match node {
            Node::Expr(r::Expr::FunctionCall { function, ty, .. }) => Some((function.name(), ty)),
            _ => None,
        })
        .collect();
    let type_of = |name: &str| {
        calls
            .iter()
            .find(|(function, _)| function.eq_ignore_ascii_case(name))
            .map_or_else(|| panic!("{name} call"), |(_, ty)| *ty)
    };

    let Type::GraphPath(path_type) = path(&statement)
        .path
        .as_ref()
        .expect("named path")
        .ty
        .clone()
    else {
        panic!("p has graph-path type")
    };
    assert_eq!(
        type_of("nodes"),
        &Type::Array(Arc::new(Type::GraphElement(Arc::clone(
            path_type.node_type()
        ))))
    );
    assert_eq!(
        type_of("edges"),
        &Type::Array(Arc::new(Type::GraphElement(Arc::clone(
            path_type.edge_type()
        ))))
    );
    assert_eq!(
        type_of("path_first"),
        &Type::GraphElement(Arc::clone(path_type.node_type()))
    );
    assert_eq!(
        type_of("path_last"),
        &Type::GraphElement(Arc::clone(path_type.node_type()))
    );
    for name in ["is_acyclic", "is_trail", "is_simple", "property_exists"] {
        assert_eq!(type_of(name), &Type::Bool);
    }
    for name in [
        "element_id",
        "source_node_id",
        "destination_node_id",
        "element_definition_name",
    ] {
        assert_eq!(type_of(name), &Type::String);
    }
    assert_eq!(type_of("labels"), &Type::Array(Arc::new(Type::String)));
    assert_eq!(
        type_of("property_names"),
        &Type::Array(Arc::new(Type::String))
    );
}

#[test]
fn graph_functions_match_graph_element_node_edge_and_path_signatures() {
    use crate::analysis::{ACCEPTED, assert_outcomes_against};
    // BigQuery dry runs on 2026-12-09 against sq_scratch.g4 through scripts/bq_oracle.py,
    // matching `(a:Person)-[e]->(b:Other)`; the graph name and element types are replaced
    // with this catalog's.
    let call = |call: &str| format!("GRAPH g MATCH (a:Person)-[e]->(b:Person) RETURN {call}");
    let node = "GRAPH_NODE(g)<id INT64>";
    let edge = "GRAPH_EDGE(g)<since DATE>";
    let path_signature = "Signature: PATH(GRAPH_NODE, [[GRAPH_EDGE, GRAPH_NODE], ...])";
    let mismatch = |function: &str, arguments: &str, signature: &str, reason: &str, at: u32| {
        format!(
            "No matching signature for function {function}\n  Argument types: {arguments}\n  \
             Signature: {signature}\n    {reason} at [1:{at}]"
        )
    };
    assert_outcomes_against(
        &fixture().catalog,
        &[
            (call("SAME(a, b) AS s"), ACCEPTED.to_string()),
            (
                call("SAME(a, b, a, b) AS s, ALL_DIFFERENT(a, b) AS d"),
                ACCEPTED.to_string(),
            ),
            (call("ALL_DIFFERENT(a, b, a) AS s"), ACCEPTED.to_string()),
            (call("ALL_DIFFERENT(e, e) AS s"), ACCEPTED.to_string()),
            (
                call("SAME(a) AS s"),
                "Function SAME() requires at least 2 arguments at [1:49]".to_string(),
            ),
            (
                call("SAME(a, e) AS s"),
                mismatch(
                    "SAME",
                    &format!("{node}, {edge}"),
                    "SAME([GRAPH_ELEMENT, ...])",
                    &format!(
                        "Unable to find common supertype for templated argument \
                         <graph_element>\n      Input types for <graph_element>: \
                         {{{edge}, {node}}}"
                    ),
                    49,
                ),
            ),
            (
                call("SAME(a, NULL) AS s"),
                mismatch(
                    "SAME",
                    &format!("{node}, NULL"),
                    "SAME([GRAPH_ELEMENT, ...])",
                    "Argument 2: expected GRAPH_ELEMENT, found NULL",
                    49,
                ),
            ),
            (
                call("SAME(NULL, NULL) AS s"),
                mismatch(
                    "SAME",
                    "NULL, NULL",
                    "SAME([GRAPH_ELEMENT, ...])",
                    "Argument 1: expected GRAPH_ELEMENT, found NULL",
                    49,
                ),
            ),
            (
                call("SAME(a, x => b) AS s"),
                mismatch(
                    "SAME",
                    &format!("{node}, x => {node}"),
                    "SAME([GRAPH_ELEMENT, ...])",
                    "Named argument `x` does not exist in signature",
                    49,
                ),
            ),
            (
                call("SAFE.SAME(a, b) AS s"),
                "Function SAME does not support SAFE error mode at [1:49]".to_string(),
            ),
            (
                call("SAME(a, b) OVER () AS s"),
                "Function SAME does not support an OVER clause at [1:49]".to_string(),
            ),
            (
                call("SAME(DISTINCT a, b) AS s"),
                "Non-aggregate function SAME cannot be called with DISTINCT at [1:49]".to_string(),
            ),
            (
                call("PATH_LENGTH(PATH(a, e, b)) AS s"),
                ACCEPTED.to_string(),
            ),
            (call("PATH_LENGTH(PATH(a)) AS s"), ACCEPTED.to_string()),
            (
                "GRAPH g MATCH (a:Person)-[e]->(b:Person) LET p = PATH(a, e, b) \
                 RETURN PATH_LENGTH(p) AS s"
                    .to_string(),
                ACCEPTED.to_string(),
            ),
            (
                call("PATH(a) AS s"),
                "Returning expressions of type GRAPH_PATH is not allowed at [1:1]".to_string(),
            ),
            (
                call("PATH_LENGTH(PATH()) AS s"),
                format!(
                    "No matching signature for function PATH with no arguments\n  \
                     {path_signature}\n    Signature requires at least 1 argument, found 0 \
                     arguments at [1:61]"
                ),
            ),
            (
                call("PATH_LENGTH(PATH(a, b, e)) AS s"),
                mismatch(
                    "PATH",
                    &format!("{node}, {node}, {edge}"),
                    &path_signature["Signature: ".len()..],
                    &format!("Argument 2: expected GRAPH_EDGE, found {node}"),
                    61,
                ),
            ),
            (
                call("PATH_LENGTH(PATH(a, e, b, e)) AS s"),
                mismatch(
                    "PATH",
                    &format!("{node}, {edge}, {node}, {edge}"),
                    &path_signature["Signature: ".len()..],
                    "Wrong number of repeated arguments provided. Expected a multiple of 2 but \
                     got 3 repeated arguments",
                    61,
                ),
            ),
            (
                call("PATH_LENGTH(PATH(e)) AS s"),
                mismatch(
                    "PATH",
                    edge,
                    &path_signature["Signature: ".len()..],
                    &format!("Argument 1: expected GRAPH_NODE, found {edge}"),
                    61,
                ),
            ),
            (
                call("PATH_LENGTH(PATH(a, NULL, b)) AS s"),
                mismatch(
                    "PATH",
                    &format!("{node}, NULL, {node}"),
                    &path_signature["Signature: ".len()..],
                    "Argument 2: expected GRAPH_EDGE, found NULL",
                    61,
                ),
            ),
            (
                call("PATH_LENGTH(SAFE.PATH(a)) AS s"),
                "Function PATH does not support SAFE error mode at [1:61]".to_string(),
            ),
            (
                call("LABELS(1) AS s"),
                mismatch(
                    "LABELS",
                    "INT64",
                    "LABELS(GRAPH_ELEMENT)",
                    "Argument 1: expected GRAPH_ELEMENT, found INT64",
                    49,
                ),
            ),
            (
                call("LABELS(NULL) AS s"),
                mismatch(
                    "LABELS",
                    "NULL",
                    "LABELS(GRAPH_ELEMENT)",
                    "Argument 1: expected GRAPH_ELEMENT, found NULL",
                    49,
                ),
            ),
            (
                call("PROPERTY_NAMES(e, e) AS s"),
                mismatch(
                    "PROPERTY_NAMES",
                    &format!("{edge}, {edge}"),
                    "PROPERTY_NAMES(GRAPH_ELEMENT)",
                    "Signature accepts at most 1 argument, found 2 arguments",
                    49,
                ),
            ),
            (
                call("ELEMENT_ID() AS s"),
                "No matching signature for function ELEMENT_ID with no arguments\n  \
                 Signature: ELEMENT_ID(GRAPH_ELEMENT)\n    Signature requires at least 1 \
                 argument, found 0 arguments at [1:49]"
                    .to_string(),
            ),
            (
                call("SOURCE_NODE_ID(a) AS s"),
                mismatch(
                    "SOURCE_NODE_ID",
                    node,
                    "SOURCE_NODE_ID(GRAPH_EDGE)",
                    &format!("Argument 1: expected GRAPH_EDGE, found {node}"),
                    49,
                ),
            ),
            (
                call("DESTINATION_NODE_ID(x => e) AS s"),
                mismatch(
                    "DESTINATION_NODE_ID",
                    &format!("x => {edge}"),
                    "DESTINATION_NODE_ID(GRAPH_EDGE)",
                    "Named argument `x` does not exist in signature",
                    49,
                ),
            ),
            (
                call("NODES(a) AS s"),
                mismatch(
                    "NODES",
                    node,
                    "NODES(GRAPH_PATH)",
                    &format!("Argument 1: expected GRAPH_PATH, found {node}"),
                    49,
                ),
            ),
            (
                call("IS_ACYCLIC(NULL) AS s"),
                mismatch(
                    "IS_ACYCLIC",
                    "NULL",
                    "IS_ACYCLIC(GRAPH_PATH)",
                    "Argument 1: expected GRAPH_PATH, found NULL",
                    49,
                ),
            ),
            (
                call("PATH_LENGTH() AS s"),
                "No matching signature for function PATH_LENGTH with no arguments\n  \
                 Signature: PATH_LENGTH(GRAPH_PATH)\n    Signature requires at least 1 \
                 argument, found 0 arguments at [1:49]"
                    .to_string(),
            ),
        ],
    );
}

#[test]
fn path_builds_its_type_from_the_common_node_and_edge_types() {
    let statement = analyzed(
        "GRAPH g MATCH (a:Person)-[e]->(b:Person) \
         LET p = PATH(a, e, b), q = PATH(a) RETURN PATH_LENGTH(p) + PATH_LENGTH(q) AS n",
    );
    use r::visit::{Node, Visitable};
    let paths: Vec<_> = statement
        .descendants()
        .filter_map(|node| match node {
            Node::Expr(r::Expr::FunctionCall { function, ty, .. }) if function.name() == "path" => {
                Some(ty.clone())
            }
            _ => None,
        })
        .collect();
    let [Type::GraphPath(full), Type::GraphPath(node_only)] = paths.as_slice() else {
        panic!("two PATH calls returning paths, got {paths:?}");
    };
    assert_eq!(full.node_type().property_types()[0].name(), "id");
    assert_eq!(full.edge_type().property_types()[0].name(), "since");
    assert_eq!(node_only.node_type(), full.node_type());
    // Without an edge argument the path's edge type has no properties, in the node's graph.
    assert!(node_only.edge_type().property_types().is_empty());
    assert_eq!(node_only.edge_type().graph_reference(), ["g"]);
}

#[test]
fn property_exists_reads_its_second_argument_as_the_written_property_name() {
    // BigQuery accepts the bare, parenthesized and chained spellings and checks the name
    // against the graph's declarations whatever its case (bigquerytest-503519, dry runs,
    // 2026-12-08).
    for (sql, written) in [
        (
            "GRAPH g MATCH (a:Person) RETURN PROPERTY_EXISTS(a, id) AS p",
            "id",
        ),
        (
            "GRAPH g MATCH (a:Person) RETURN PROPERTY_EXISTS(a, (ID)) AS p",
            "ID",
        ),
        (
            "GRAPH g MATCH (a:Person) RETURN (a).PROPERTY_EXISTS(`id`) AS p",
            "id",
        ),
    ] {
        use r::visit::{Node, Visitable};
        let statement = analyzed(sql);
        let literals: Vec<_> = statement
            .descendants()
            .filter_map(|node| match node {
                Node::Expr(r::Expr::FunctionCall { args, .. }) => match args.as_slice() {
                    [_, r::Expr::Literal { value, ty, .. }] => Some((value.clone(), ty.clone())),
                    _ => None,
                },
                _ => None,
            })
            .collect();
        assert_eq!(
            literals,
            [(r::Value::String(written.to_owned()), Type::String)],
            "{sql}"
        );
    }
}

#[test]
fn a_node_only_named_path_synthesizes_an_empty_edge_type() {
    let statement = analyzed("GRAPH g MATCH p = (a:Person) RETURN 1 AS x");
    let Type::GraphPath(path_type) = &path(&statement).path.as_ref().expect("path column").ty
    else {
        panic!("the named path column has graph-path type")
    };
    assert!(path_type.edge_type().property_types().is_empty());
    assert_eq!(path_type.edge_type().graph_reference(), ["g"]);
}

#[test]
fn path_modes_and_uncounted_search_prefixes_reach_the_resolved_path() {
    for (sql, expected_mode, expected_search) in [
        (
            "GRAPH g MATCH TRAIL (a:Person)-[e:Knows]->(b:Person) RETURN 1 AS x",
            Some(r::GraphPathMode::Trail),
            None,
        ),
        (
            "GRAPH g MATCH ANY SHORTEST (a:Person)-[e:Knows]->(b:Person) RETURN 1 AS x",
            None,
            Some(r::GraphPathSearchPrefixType::Shortest),
        ),
        (
            "GRAPH g MATCH ALL (a:Person)-[e:Knows]->(b:Person) RETURN 1 AS x",
            None,
            None,
        ),
    ] {
        let statement = analyzed(sql);
        let path = path(&statement);
        assert_eq!(path.path_mode, expected_mode, "{sql}");
        assert_eq!(
            path.search_prefix.as_ref().map(|prefix| prefix.prefix_type),
            expected_search,
            "{sql}"
        );
    }
}

#[test]
fn a_search_prefix_path_count_is_refused_at_the_count() {
    // Measured over sq_scratch.g4, whose name is one byte longer than `g`: `MATCH ANY 2`,
    // `MATCH SHORTEST 2` and `MATCH CHEAPEST 4 ... COST 1.0` answer the sentence at the count
    // (bigquerytest-503519, dry runs, 2026-12-08).
    for sql in [
        "GRAPH g MATCH ANY 2 (a:Person)-[e:Knows]->(b:Person) RETURN 1 AS x",
        "GRAPH g MATCH SHORTEST 2 (a:Person)-[e:Knows]->(b:Person) RETURN 1 AS x",
        "GRAPH g MATCH CHEAPEST 4 (a:Person)-[e:Knows COST 1]->(b:Person) RETURN 1 AS x",
    ] {
        let at = sql.find(|c: char| c.is_ascii_digit()).expect("a count") + 1;
        assert_eq!(
            rejected(sql).upstream_string(),
            format!("ERROR: Path search prefix with path count is not supported [at 1:{at}]"),
            "{sql}"
        );
    }
}

#[test]
fn invalid_selective_prefixes_are_rejected() {
    for (sql, expected) in [
        (
            "GRAPH g MATCH CHEAPEST 2 (a:Person)-[e:Knows]->(b:Person) RETURN 1 AS x",
            "CHEAPEST search prefix must include at least one edge cost expression",
        ),
        (
            "GRAPH g MATCH ALL CHEAPEST (a:Person)-[e:Knows COST 1]->(b:Person) RETURN 1 AS x",
            "ALL CHEAPEST search is not supported",
        ),
    ] {
        let error = rejected(sql);
        assert_eq!(error.message(), expected, "{sql}");
    }
    let all_shortest = "GRAPH g MATCH ALL SHORTEST (a:Person)-[e:Knows]->(b:Person) RETURN 1 AS x";
    let error = rejected(all_shortest);
    assert_eq!(
        error.upstream_string(),
        "ERROR: ALL SHORTEST search is unimplemented [at 1:15]"
    );
}

#[test]
fn a_parenthesized_path_resolves_without_inventing_an_extra_scan() {
    let statement = analyzed("GRAPH g MATCH ((a:Person)-[e:Knows]->(b:Person)) RETURN 1 AS x");
    let path = path(&statement);
    assert_eq!(path.input_scan_list.len(), 3);
    assert!(matches!(path.input_scan_list[0], r::Scan::GraphNode(_)));
    assert!(matches!(path.input_scan_list[1], r::Scan::GraphEdge(_)));
    assert!(matches!(path.input_scan_list[2], r::Scan::GraphNode(_)));
}

#[test]
fn bounded_quantification_builds_group_arrays_and_synthetic_endpoints() {
    let statement =
        analyzed("GRAPH g MATCH ((a:Person)-[e:Knows]->(b:Person)){1, 3} RETURN 1 AS x");
    let path = path(&statement);
    let quantifier = path.quantifier.as_ref().expect("the path is quantified");
    assert!(matches!(
        quantifier.lower_bound,
        r::Expr::Literal {
            value: r::Value::Int64(1),
            ..
        }
    ));
    assert!(matches!(
        quantifier.upper_bound,
        Some(r::Expr::Literal {
            value: r::Value::Int64(3),
            ..
        })
    ));
    assert_eq!(path.head.table_name.as_ref(), "$path_scan");
    assert_eq!(path.head.name.as_ref(), "$head");
    assert_eq!(path.tail.table_name.as_ref(), "$path_scan");
    assert_eq!(path.tail.name.as_ref(), "$tail");
    assert_eq!(path.group_variable_list.len(), 3);
    for variable in &path.group_variable_list {
        assert!(matches!(
            &variable.array.ty,
            Type::Array(element) if **element == variable.element.ty
        ));
    }
    assert_eq!(
        path.column_list
            .iter()
            .map(|column| column.name.as_ref())
            .collect::<Vec<_>>(),
        ["$head", "$tail"]
    );
}

#[test]
fn a_referenced_group_variable_is_exposed_as_its_array_column() {
    let statement = analyzed(
        "GRAPH g MATCH ((a:Person)-[e:Knows]->(b:Person)){1, 3} RETURN ARRAY_LENGTH(a) AS nodes",
    );
    let group = path(&statement)
        .group_variable_list
        .iter()
        .find(|variable| variable.array.name.as_ref() == "a")
        .expect("a has a group array");
    assert!(path(&statement).column_list.contains(&group.array));
    assert!(matches!(
        &group.array.ty,
        Type::Array(element) if matches!(&**element, Type::GraphElement(kind) if kind.is_node())
    ));
}

#[test]
fn a_quantified_edge_is_canonicalized_with_anonymous_endpoint_nodes() {
    let statement =
        analyzed("GRAPH g MATCH (a:Person)-[e:Knows]->{1, 3}->(b:Person) RETURN 1 AS x");
    let outer = path(&statement);
    let quantified = outer
        .input_scan_list
        .iter()
        .find_map(|scan| match scan {
            r::Scan::GraphPath(path) if path.quantifier.is_some() => Some(path.as_ref()),
            _ => None,
        })
        .expect("the quantified edge becomes a nested path scan");
    assert_eq!(quantified.input_scan_list.len(), 3);
    assert!(matches!(
        quantified.input_scan_list.as_slice(),
        [
            r::Scan::GraphNode(_),
            r::Scan::GraphEdge(_),
            r::Scan::GraphNode(_)
        ]
    ));
    assert_eq!(quantified.group_variable_list.len(), 3);
}

#[test]
fn edge_costs_resolve_locally_and_define_the_path_cost_supertype() {
    let statement = analyzed("GRAPH g MATCH (a:Person)-[e:Knows COST 7]->(b:Person) RETURN 1 AS x");
    let path = path(&statement);
    assert_eq!(
        path.path_cost.as_ref().map(|cost| &cost.cost_supertype),
        Some(&Type::Int64)
    );
    assert!(matches!(
        edge(&statement, 1).cost_expr,
        Some(r::Expr::Literal {
            value: r::Value::Int64(7),
            ..
        })
    ));
}

#[test]
fn traversal_hints_attach_to_the_written_edge_sides() {
    let statement = analyzed(
        "GRAPH g MATCH (a:Person) @{key=left_side} -[e:Knows]-> \
         @{key=right_side} (b:Person) RETURN 1 AS x",
    );
    let edge = edge(&statement, 1);
    assert!(matches!(
        edge.lhs_hint_list.as_slice(),
        [r::ResolvedOption {
            qualifier: _,
            assignment_op: r::AssignmentOp::DefaultAssign,
            name,
            value: r::Expr::Literal {
                value: r::Value::String(value),
                ..
            },
        }] if name == "key" && value == "left_side"
    ));
    assert!(matches!(
        edge.rhs_hint_list.as_slice(),
        [r::ResolvedOption {
            qualifier: _,
            assignment_op: r::AssignmentOp::DefaultAssign,
            name,
            value: r::Expr::Literal {
                value: r::Value::String(value),
                ..
            },
        }] if name == "key" && value == "right_side"
    ));
}

#[test]
fn shorthand_and_qualified_traversal_hints_retain_their_resolved_fields() {
    let statement = analyzed(
        "GRAPH g MATCH (a:Person) @7 @{engine.key=left_side} -[e:Knows]->(b:Person) \
         RETURN 1 AS x",
    );
    assert!(matches!(
        edge(&statement, 1).lhs_hint_list.as_slice(),
        [
            r::ResolvedOption {
                qualifier: None,
                assignment_op: r::AssignmentOp::DefaultAssign,
                name: shards,
                value: r::Expr::Literal {
                    value: r::Value::Int64(7),
                    ..
                },
            },
            r::ResolvedOption {
                qualifier: Some(qualifier),
                assignment_op: r::AssignmentOp::DefaultAssign,
                name,
                value: r::Expr::Literal {
                    value: r::Value::String(value),
                    ..
                },
            },
        ] if shards == "num_shards"
            && qualifier == "engine"
            && name == "key"
            && value == "left_side"
    ));
}

#[test]
fn a_hint_value_resolves_as_a_string_a_constant_or_an_error_named_for_the_hint_clause() {
    let hinted = |value: &str| {
        format!("GRAPH g MATCH (@{{key={value}}} a:Person)-[e:Knows]->(b:Person) RETURN 1 AS x")
    };
    for value in ["(node_hint)", "((node_hint))"] {
        let sql = hinted(value);
        let error = rejected(&sql);
        assert_eq!(
            error.message(),
            "Unrecognized name: node_hint",
            "a bare one-name hint value is stored as a string only when it is *not* \
             parenthesized; the parentheses are the escape hatch into name resolution. Peeling \
             them off before matching `Expr::Path` makes both spellings the string \
             \"node_hint\". Failing SQL: {sql}",
        );
    }

    let clash = hinted("TestConstantString");
    let error = rejected(&clash);
    assert_eq!(
        error.message(),
        "Unable to determine if TestConstantString is a string or expression.  If a string is \
         intended, please enclose it with quotation marks.  If an expression is intended, please \
         enclose it with parentheses.",
        "hints and OPTIONS share one funnel, so this reaches hints too; the doubled spaces after \
         `expression.` and `marks.` are googlesql_frontend's",
    );

    for (value, expected) in [
        (
            "COUNT(*)",
            "Aggregate function COUNT(*) not allowed in hint",
        ),
        (
            "ROW_NUMBER() OVER ()",
            "Analytic function not allowed in hint",
        ),
    ] {
        let sql = hinted(value);
        let error = rejected(&sql);
        assert_eq!(
            error.message(),
            expected,
            "a hint value resolves under a fresh expression context named `hint`, which both \
             forbids aggregate and analytic calls and names the clause in the sentence; \
             resolving under the ambient context leaves the clause word empty. Failing SQL: \
             {sql}",
        );
    }

    let statement = analyzed(&hinted("(TestConstantString)"));
    let node = node(&statement, 0);
    assert!(
        matches!(
            node.hint_list.as_slice(),
            [r::ResolvedOption {
                value: r::Expr::Constant { .. },
                ..
            }]
        ),
        "parenthesizing the ambiguous name resolves to the constant itself. Got: {:?}",
        node.hint_list,
    );
}

#[test]
fn a_hint_between_comma_separated_paths_attaches_to_the_later_path() {
    let statement = analyzed("GRAPH g MATCH (a:Person), @{join_key=1} (b:Person) RETURN 1 AS x");
    let pattern = pattern(&statement);
    let r::Scan::GraphPath(second) = &pattern.input_scan_list[1] else {
        panic!("the second pattern input is a path")
    };
    assert!(matches!(
        second.path_hint_list.as_slice(),
        [r::ResolvedOption {
            qualifier: _,
            assignment_op: r::AssignmentOp::DefaultAssign,
            name,
            value: r::Expr::Literal {
                value: r::Value::Int64(1),
                ..
            },
        }] if name == "join_key"
    ));
}

#[test]
fn return_can_read_a_graph_property_with_its_catalog_declaration() {
    let statement = analyzed("GRAPH g MATCH (n:Person) RETURN n.id AS person_id");
    let r::Scan::Project(project) = &linear(&statement).scan_list[1] else {
        panic!("RETURN resolves to ProjectScan")
    };
    let r::Expr::GraphGetElementProperty(property) = &project.exprs[0].expr else {
        panic!("n.id resolves as GraphGetElementProperty")
    };
    assert_eq!(property.property.name(), "id");
    assert_eq!(property.ty, Type::Int64);
    assert!(matches!(
        &*property.expr,
        r::Expr::ColumnRef { column, .. } if column.name.as_ref() == "n"
    ));
}

fn is_property_comparison(filter: &Option<r::Expr>, sql: &str) {
    let Some(r::Expr::FunctionCall { function, args, .. }) = filter else {
        panic!("`{sql}` should carry a filter here")
    };
    assert_eq!(function.name(), "$greater", "{sql}");
    assert!(
        matches!(args[0], r::Expr::GraphGetElementProperty(_)),
        "{sql}"
    );
}

#[test]
fn a_where_clause_attaches_to_the_scan_of_the_level_it_is_written_at() {
    let sql = "GRAPH g MATCH (n:Person WHERE n.id > 0) RETURN 1 AS x";
    let statement = analyzed(sql);
    assert!(path(&statement).filter_expr.is_none());
    assert!(pattern(&statement).filter_expr.is_none());
    is_property_comparison(&node(&statement, 0).filter_expr, sql);

    let sql = "GRAPH g MATCH ((a:Person)-[e:Knows]->(b:Person) WHERE b.id > 0) RETURN 1 AS x";
    let statement = analyzed(sql);
    assert!(pattern(&statement).filter_expr.is_none());
    is_property_comparison(&path(&statement).filter_expr, sql);

    let sql = "GRAPH g MATCH (n:Person) WHERE n.id > 0 RETURN 1 AS x";
    let statement = analyzed(sql);
    assert!(path(&statement).filter_expr.is_none());
    is_property_comparison(&pattern(&statement).filter_expr, sql);
}

#[test]
fn repeated_element_names_become_equality_filters_at_their_resolution_level() {
    let within_path = analyzed("GRAPH g MATCH (a:Person)-[e:Knows]->(a:Person) RETURN 1 AS x");
    let Some(r::Expr::FunctionCall { function, args, .. }) = &path(&within_path).filter_expr else {
        panic!("same-path redeclaration becomes a path filter")
    };
    assert_eq!(function.name(), "$equal");
    assert!(matches!(
        args.as_slice(),
        [r::Expr::ColumnRef { .. }, r::Expr::ColumnRef { .. }]
    ));
    assert!(pattern(&within_path).filter_expr.is_none());

    let across_paths = analyzed("GRAPH g MATCH (a:Person), (a:Person) RETURN 1 AS x");
    assert!(
        pattern(&across_paths)
            .input_scan_list
            .iter()
            .all(|scan| matches!(scan, r::Scan::GraphPath(path) if path.filter_expr.is_none()))
    );
    let Some(r::Expr::FunctionCall { function, args, .. }) = &pattern(&across_paths).filter_expr
    else {
        panic!("cross-path redeclaration becomes a pattern filter")
    };
    assert_eq!(function.name(), "$equal");
    assert!(matches!(
        args.as_slice(),
        [r::Expr::ColumnRef { .. }, r::Expr::ColumnRef { .. }]
    ));
}

#[test]
fn repeated_element_names_across_match_operators_become_equality_filters() {
    let statement = analyzed(
        "GRAPH g MATCH (a:Person) \
         MATCH (a:Person)-[e:Knows]->(b:Person) RETURN e.since",
    );

    use r::visit::{Node, Visitable};
    let patterns: Vec<_> = statement
        .descendants()
        .filter_map(|node| match node {
            Node::Scan(r::Scan::GraphPattern(pattern)) => Some(pattern),
            _ => None,
        })
        .collect();
    assert_eq!(patterns.len(), 2);
    assert!(patterns[0].filter_expr.is_none());
    let Some(r::Expr::FunctionCall { function, args, .. }) = &patterns[1].filter_expr else {
        panic!("cross-MATCH redeclaration becomes a pattern filter")
    };
    assert_eq!(function.name(), "$equal");
    assert!(matches!(
        args.as_slice(),
        [r::Expr::ColumnRef { .. }, r::Expr::ColumnRef { .. }]
    ));
    let [
        r::Expr::ColumnRef { column: first, .. },
        r::Expr::ColumnRef { column: second, .. },
    ] = args.as_slice()
    else {
        unreachable!("checked above")
    };
    assert_ne!(first.id, second.id);
}

#[test]
fn the_name_rules_a_graph_pattern_enforces_keep_upstreams_words() {
    for (sql, expected) in [
        (
            "GRAPH g MATCH ((a:Person)-[e:Knows]->(b:Person)){1} \
             MATCH (x:Person)-[e:Knows]->(y:Person) RETURN 1 AS x",
            "`e` is not a graph element column and cannot be redeclared",
        ),
        (
            "GRAPH g MATCH (a:Person)-[e:Knows]->(b:Person) \
             MATCH ((x:Person)-[e:Knows]->(y:Person)){1} RETURN 1 AS x",
            "`e` is not a graph element column and cannot be redeclared",
        ),
        (
            "GRAPH g MATCH a = (a:Person) RETURN 1 AS x",
            "`a` is not a graph element column and cannot be redeclared",
        ),
        (
            "GRAPH g MATCH ((a:Person)-[e:Knows]->(b:Person)){1}, \
             ((x:Person)-[e:Knows]->(y:Person)){2} RETURN 1 AS x",
            "Variable name: e is ambiguous group variable in the GraphPattern",
        ),
        (
            "GRAPH g MATCH (n:Person {id: 1} WHERE true) RETURN 1 AS x",
            "WHERE clause cannot be used together with property specification",
        ),
        (
            "GRAPH g MATCH ((a:Person)-[e:Knows]->(b:Person)){1} \
             MATCH ((x:Person)-[e:Knows]->(y:Person)){1} RETURN 1 AS value",
            "Group variable e is multiply declared",
        ),
        (
            "GRAPH g MATCH (n:Person COST 1) RETURN 1 AS x",
            "Cost definition is only allowed on a graph edge pattern",
        ),
        (
            "GRAPH g MATCH (a:Person)-[e:Knows COST 'abc']->(b:Person) RETURN 1 AS x",
            "Cost expression must be a numerical type",
        ),
        (
            "GRAPH g MATCH (a:Person)-[e:Knows COST NULL]->(b:Person) RETURN 1 AS x",
            "COST expression cannot be NULL literal",
        ),
    ] {
        let error = rejected(sql);
        assert_eq!(error.message(), expected, "{sql}");
    }
}

#[test]
fn distinct_group_names_across_match_operators_resolve() {
    let _ = analyzed(
        "GRAPH g MATCH ((a:Person)-[e:Knows]->(b:Person)){1} \
         MATCH ((x:Person)-[f:Knows]->(y:Person)){1} RETURN 1 AS value",
    );
}

#[test]
fn redeclaration_equality_precedes_where_when_filters_are_combined() {
    let statement =
        analyzed("GRAPH g MATCH ((a:Person)-[e:Knows]->(a:Person) WHERE a.id > 0) RETURN 1 AS x");
    let Some(r::Expr::FunctionCall { function, args, .. }) = &path(&statement).filter_expr else {
        panic!("the two path predicates combine into a function call")
    };
    assert_eq!(function.name(), "$and");
    assert_eq!(args.len(), 2);
    assert!(matches!(
        &args[0],
        r::Expr::FunctionCall { function, .. } if function.name() == "$equal"
    ));
    assert!(matches!(
        &args[1],
        r::Expr::FunctionCall { function, .. } if function.name() == "$greater"
    ));
}

#[test]
fn one_name_cannot_be_redeclared_as_both_a_node_and_an_edge() {
    let sql = "GRAPH g MATCH (a:Person)-[a:Knows]->(b:Person) RETURN 1 AS x";
    let error = rejected(sql);
    assert_eq!(
        error.upstream_string(),
        "ERROR: Cannot multiply declare an element as both a node and an edge pattern: `a` \
         [at 1:15]"
    );
}

#[test]
fn element_hints_reach_the_dump_through_the_scan_accessor_rather_than_the_struct_field() {
    let statement = analyzed(
        "GRAPH g MATCH (@{key=node_hint} a:Person)-[@{key=edge_hint} e:Knows]->(b:Person) \
         RETURN 1 AS x",
    );
    assert_eq!(
        statement.debug_string(),
        "\
QueryStmt
  output_columns:
    x := $graph_table.x#4 [INT64]
  GraphTableScan(g) [$graph_table.x#4]
    GraphLinearScan [$graph_table.x#4]
      GraphLinearScan [$graph_table.x#4]
        GraphPatternScan [$element_table.a#1, $element_table.e#2, $element_table.b#3]
          GraphPathScan [$element_table.a#1, $element_table.e#2, $element_table.b#3]
            head: $element_table.a#1, tail: $element_table.b#3
            GraphNodeScan [$element_table.a#1]
              label: Person
              targets: [g.PersonTable]
              hints: key = Literal(String(\"node_hint\")) [STRING]
            GraphEdgeScan(Right) [$element_table.e#2]
              label: Knows
              targets: [g.KnowsTable]
              hints: key = Literal(String(\"edge_hint\")) [STRING]
            GraphNodeScan [$element_table.b#3]
              label: Person
              targets: [g.PersonTable]
          input:
            SingleRowScan
        ProjectScan [$graph_table.x#4]
          x#4 := Literal(Int64(1)) [INT64]
          GraphRefScan [$element_table.a#1, $element_table.e#2, $element_table.b#3]
",
        "the two `hints:` rows come back through `Scan::hint_list()`, which answers an empty \
         slice for any kind its table calls hintless; this dump is the only place either row is \
         exercised from SQL"
    );
}

#[derive(Debug)]
struct WithoutPropertyDeclarations(SimplePropertyGraph);

impl PropertyGraph for WithoutPropertyDeclarations {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn name_path(&self) -> &[String] {
        self.0.name_path()
    }

    fn node_tables(&self) -> &[Arc<GraphNodeTable>] {
        self.0.node_tables()
    }

    fn edge_tables(&self) -> &[Arc<GraphEdgeTable>] {
        self.0.edge_tables()
    }

    fn labels(&self) -> &[Arc<InstalledGraphElementLabel>] {
        self.0.labels()
    }

    fn property_declarations(&self) -> &[Arc<InstalledGraphPropertyDeclaration>] {
        &[]
    }
}

struct OnlyAGraph(Arc<WithoutPropertyDeclarations>);

impl Catalog for OnlyAGraph {
    fn find_property_graph(&self, path: &[&str]) -> Result<Arc<dyn PropertyGraph>, CatalogError> {
        match path {
            ["g"] => Ok(Arc::clone(&self.0) as Arc<dyn PropertyGraph>),
            _ => Err(CatalogError::NotFound),
        }
    }
}

#[test]
fn an_element_table_property_the_graph_does_not_declare_is_a_catalog_failure() {
    let id = Arc::new(InstalledGraphPropertyDeclaration::new("id", Type::Int64));
    let person = Arc::new(InstalledGraphElementLabel::new(
        "Person",
        vec![Arc::clone(&id)],
    ));
    let node = Arc::new(GraphNodeTable::new(InstalledGraphElementTable::new(
        "PersonTable",
        ["g"],
        table("people", vec![("id", Type::Int64)]),
        vec![0],
        vec![Arc::clone(&person)],
        vec![InstalledGraphPropertyDefinition::from_input_column(
            Arc::clone(&id),
            0,
        )],
    )));
    let catalog = OnlyAGraph(Arc::new(WithoutPropertyDeclarations(
        SimplePropertyGraph::with_schema(["g"], vec![id], vec![person], vec![node], Vec::new()),
    )));
    for (sql, reply) in [
        (
            "GRAPH g MATCH (n) RETURN n.id AS id",
            "ERROR: No declaration found for property 'id'. [at 1:28]",
        ),
        (
            "GRAPH g MATCH (n {id: 1}) RETURN 1 AS one",
            "ERROR: No declaration found for property 'id'. [at 1:19]",
        ),
    ] {
        let error = analyze(sql, &catalog).expect_err(
            "a host graph whose element table defines a property its declarations lack is \
             inconsistent, which the analyzer reports rather than panicking over",
        );
        assert_eq!(error.upstream_string(), reply, "for `{sql}`");
        assert_eq!(
            error.kind(),
            ErrorKind::Analysis(AnalysisKind::CatalogFailure)
        );
    }
}

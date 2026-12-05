use std::sync::Arc;

use bigquerysql::resolved::visit::{Node, Visitable};
use bigquerysql::{
    AnalyzeOptions, Column, QueryParameters, SimpleCatalog, SimpleTable, Type, analyze,
    catalog::{
        GraphEdgeTable, GraphNodeTable, GraphPropertyKind, GraphPropertyValue,
        InstalledGraphElementLabel, InstalledGraphElementTable, InstalledGraphNodeTableReference,
        InstalledGraphPropertyDeclaration, InstalledGraphPropertyDefinition, SimplePropertyGraph,
        SimpleTableValuedFunction, Table, TableValuedFunctionArgument, TableValuedFunctionOutput,
        TableValuedFunctionResult, TableValuedFunctionSignature,
    },
    resolved as r,
};

use crate::reply::{self, assert_replies_against, rejected_with};

fn table(name: &str, columns: Vec<Column>) -> Arc<dyn Table> {
    Arc::new(SimpleTable::new(name, columns))
}

fn node_table(
    name: &str,
    input: &str,
    columns: Vec<Column>,
    labels: Vec<Arc<InstalledGraphElementLabel>>,
    definitions: Vec<InstalledGraphPropertyDefinition>,
) -> Arc<GraphNodeTable> {
    Arc::new(GraphNodeTable::new(InstalledGraphElementTable::new(
        name,
        ["ds", "g"],
        table(input, columns),
        vec![0],
        labels,
        definitions,
    )))
}

fn int64_property(name: &str) -> Arc<InstalledGraphPropertyDeclaration> {
    Arc::new(InstalledGraphPropertyDeclaration::new(name, Type::Int64))
}

fn catalog() -> SimpleCatalog {
    let id = int64_property("id");
    let person = Arc::new(InstalledGraphElementLabel::new(
        "Person",
        vec![Arc::clone(&id)],
    ));
    let node = node_table(
        "PersonTable",
        "people",
        vec![Column::new("person_id", Type::Int64)],
        vec![Arc::clone(&person)],
        vec![InstalledGraphPropertyDefinition::from_input_column(
            Arc::clone(&id),
            0,
        )],
    );
    SimpleCatalog::new()
        .with_property_graph(SimplePropertyGraph::with_schema(
            ["ds", "g"],
            vec![id],
            vec![person],
            vec![node],
            Vec::new(),
        ))
        .with_table_valued_function(SimpleTableValuedFunction::new(
            ["emit"],
            vec![
                TableValuedFunctionSignature {
                    arguments: vec![TableValuedFunctionArgument::scalar(
                        "input",
                        Type::Array(Arc::new(Type::Int64)),
                    )],
                    result: TableValuedFunctionResult::RelationWithSchema(emit_output_schema()),
                },
                TableValuedFunctionSignature {
                    arguments: vec![TableValuedFunctionArgument::scalar("input", Type::Int64)],
                    result: TableValuedFunctionResult::RelationWithSchema(emit_output_schema()),
                },
            ],
            TableValuedFunctionOutput::Fixed(emit_output_schema()),
        ))
        .with_table_valued_function(SimpleTableValuedFunction::new(
            ["choose_numeric"],
            vec![
                TableValuedFunctionSignature {
                    arguments: vec![TableValuedFunctionArgument::positional(Type::Float64)],
                    result: TableValuedFunctionResult::RelationWithSchema(
                        choose_numeric_output_schema(),
                    ),
                },
                TableValuedFunctionSignature {
                    arguments: vec![TableValuedFunctionArgument::positional(Type::Int64)],
                    result: TableValuedFunctionResult::RelationWithSchema(
                        choose_numeric_output_schema(),
                    ),
                },
            ],
            TableValuedFunctionOutput::Fixed(choose_numeric_output_schema()),
        ))
}

fn whole_table_catalog(output: Vec<Column>) -> SimpleCatalog {
    catalog().with_table_valued_function(SimpleTableValuedFunction::new(
        ["whole_table"],
        vec![TableValuedFunctionSignature {
            arguments: vec![
                TableValuedFunctionArgument::any_relation(),
                TableValuedFunctionArgument::scalar("delta", Type::Int64),
            ],
            result: TableValuedFunctionResult::RelationWithSchema(output.clone()),
        }],
        TableValuedFunctionOutput::Fixed(output),
    ))
}

#[test]
fn call_per_passes_the_working_table_to_the_tvf_and_replaces_visible_names() {
    let statement = super::support::analyzed_against(
        &whole_table_catalog(emit_output_schema()),
        "GRAPH ds.g LET id=1, old=2 CALL PER() whole_table(delta=>3) YIELD value AS id RETURN id",
    );
    let scan = tvf_scan(&statement);
    assert!(
        !statement
            .descendants()
            .any(|node| matches!(node, Node::Scan(r::Scan::GraphCall(_))))
    );
    assert_eq!(scan.column_index_list, [0, 1]);
    let relation = scan.argument_list[0]
        .as_relation()
        .expect("implicit table argument");
    assert!(matches!(&*relation.scan, r::Scan::GraphRef(_)));
    assert_eq!(
        relation
            .argument_column_list
            .iter()
            .map(|column| column.name.as_ref())
            .collect::<Vec<_>>(),
        ["id", "old"]
    );
    assert!(matches!(
        scan.argument_list[1].as_expr(),
        Some(r::Expr::Literal {
            value: r::Value::Int64(3),
            ..
        })
    ));
    let r::Statement::Query(query) = statement else {
        panic!("query")
    };
    assert_eq!(query.output_columns.len(), 1);
    assert_eq!(query.output_columns[0].name.as_ref(), "id");
}

#[test]
fn call_per_argument_scope_blocks_current_variables_and_hides_outer_variables() {
    let catalog = whole_table_catalog(emit_output_schema());
    for (sql, message) in [
        (
            "GRAPH ds.g LET ID=1 CALL PER() whole_table(id) RETURN value",
            "Name 'ID', defined in the current scope, cannot be used as a TVF argument in a CALL PER() with an empty list",
        ),
        (
            "GRAPH ds.g LET id=1 CALL PER() whole_table((SELECT id)) RETURN value",
            "Name 'id', defined in the current scope, cannot be used as a TVF argument in a CALL PER() with an empty list",
        ),
        (
            "SELECT (SELECT value FROM GRAPH_TABLE(ds.g LET id=1 CALL PER() whole_table(delta) RETURN value)) FROM UNNEST([2]) delta",
            "Unrecognized name: delta",
        ),
        (
            "GRAPH ds.g LET id=1, old=2 CALL PER() whole_table(2) RETURN old",
            "Unrecognized name: old",
        ),
    ] {
        let error = analyze(sql, &catalog)
            .expect_err("CALL PER has an isolated argument scope and replaces the working table");
        assert_eq!(error.message(), message, "{sql}");
    }
    super::support::analyzed_against(
        &catalog,
        "GRAPH ds.g LET id=1 CALL PER() whole_table((SELECT id FROM UNNEST([2]) id)) RETURN value",
    );
}

#[test]
fn call_per_checks_only_the_yielded_schema_for_anonymous_and_duplicate_names() {
    for (output, message) in [
        (
            vec![
                Column::new("$col1", Type::Int64),
                Column::new("value", Type::Int64),
            ],
            "Anonymous column name in CALL PER() TVF output",
        ),
        (
            vec![
                Column::new("label", Type::Int64),
                Column::new("Label", Type::Int64),
                Column::new("value", Type::Int64),
            ],
            "Duplicate column name in CALL PER() TVF output: Label",
        ),
    ] {
        let catalog = whole_table_catalog(output);
        let sql = "GRAPH ds.g LET id=1 CALL PER() whole_table(2) RETURN 1 AS x";
        assert_eq!(
            analyze(sql, &catalog)
                .expect_err("invalid implicit output names")
                .message(),
            message
        );
        super::support::analyzed_against(
            &catalog,
            "GRAPH ds.g LET id=1 CALL PER() whole_table(2) YIELD value RETURN value",
        );
    }
}

fn emit_output_schema() -> Vec<Column> {
    vec![
        Column::new("value", Type::Int64),
        Column::new("label", Type::String),
    ]
}

fn choose_numeric_output_schema() -> Vec<Column> {
    vec![Column::new("result", Type::Int64)]
}

fn graph_expand_multi_node_catalog() -> SimpleCatalog {
    let id = int64_property("id");
    let label = Arc::new(InstalledGraphElementLabel::new(
        "Person",
        vec![Arc::clone(&id)],
    ));
    let node = |name: &str, input: &str| {
        node_table(
            name,
            input,
            vec![Column::new("id", Type::Int64)],
            vec![Arc::clone(&label)],
            vec![InstalledGraphPropertyDefinition::from_input_column(
                Arc::clone(&id),
                0,
            )],
        )
    };
    let nodes = vec![node("PersonTable", "people"), node("OtherTable", "others")];
    SimpleCatalog::new().with_property_graph(SimplePropertyGraph::with_schema(
        ["ds", "g"],
        vec![id],
        vec![label],
        nodes,
        Vec::new(),
    ))
}

fn graph_expand_edge_catalog(node_tables: usize, edge_key_columns: Vec<usize>) -> SimpleCatalog {
    let id = int64_property("id");
    let since = int64_property("since");
    let person = Arc::new(InstalledGraphElementLabel::new(
        "Person",
        vec![Arc::clone(&id)],
    ));
    let knows = Arc::new(InstalledGraphElementLabel::new(
        "Knows",
        vec![Arc::clone(&since)],
    ));
    let node = |name: &str, input: &str| {
        node_table(
            name,
            input,
            vec![Column::new("id", Type::Int64)],
            vec![Arc::clone(&person)],
            vec![InstalledGraphPropertyDefinition::from_input_column(
                Arc::clone(&id),
                0,
            )],
        )
    };
    let source = node("PersonTable", "people");
    let destination = match node_tables {
        1 => Arc::clone(&source),
        2 => node("OtherTable", "others"),
        other => panic!("this fixture builds one or two node tables, not {other}"),
    };
    let edge = Arc::new(GraphEdgeTable::new(
        InstalledGraphElementTable::new(
            "LinkTable",
            ["ds", "g"],
            table(
                "links",
                vec![
                    Column::new("edge_id", Type::Int64),
                    Column::new("source_id", Type::Int64),
                    Column::new("destination_id", Type::Int64),
                ],
            ),
            edge_key_columns,
            vec![Arc::clone(&knows)],
            vec![InstalledGraphPropertyDefinition::from_input_column(
                Arc::clone(&since),
                0,
            )],
        ),
        InstalledGraphNodeTableReference::new(Arc::clone(&source), vec![1], vec![0]),
        InstalledGraphNodeTableReference::new(Arc::clone(&destination), vec![2], vec![0]),
    ));
    let mut node_list = vec![Arc::clone(&source)];
    if node_tables == 2 {
        node_list.push(Arc::clone(&destination));
    }
    SimpleCatalog::new().with_property_graph(SimplePropertyGraph::with_schema(
        ["ds", "g"],
        vec![id, since],
        vec![person, knows],
        node_list,
        vec![edge],
    ))
}

fn input_column(index: usize) -> GraphPropertyValue {
    GraphPropertyValue::InputColumn(index)
}

fn graph_expand_retyped_endpoint_catalog() -> SimpleCatalog {
    let id = int64_property("id");
    let source_id = Arc::new(InstalledGraphPropertyDeclaration::new(
        "source_id",
        Type::String,
    ));
    let person = Arc::new(InstalledGraphElementLabel::new(
        "Person",
        vec![Arc::clone(&id)],
    ));
    let knows = Arc::new(InstalledGraphElementLabel::new(
        "Knows",
        vec![Arc::clone(&source_id)],
    ));
    let node = |name: &str, input: &str| {
        node_table(
            name,
            input,
            vec![Column::new("id", Type::Int64)],
            vec![Arc::clone(&person)],
            vec![InstalledGraphPropertyDefinition::from_input_column(
                Arc::clone(&id),
                0,
            )],
        )
    };
    let source = node("PersonTable", "people");
    let destination = node("OtherTable", "others");
    let edge = Arc::new(GraphEdgeTable::new(
        InstalledGraphElementTable::new(
            "LinkTable",
            ["ds", "g"],
            table(
                "links",
                vec![
                    Column::new("source_id", Type::Int64),
                    Column::new("destination_id", Type::Int64),
                    Column::new("note", Type::String),
                ],
            ),
            vec![0],
            vec![Arc::clone(&knows)],
            vec![InstalledGraphPropertyDefinition::from_input_column(
                Arc::clone(&source_id),
                2,
            )],
        ),
        InstalledGraphNodeTableReference::new(Arc::clone(&source), vec![0], vec![0]),
        InstalledGraphNodeTableReference::new(Arc::clone(&destination), vec![1], vec![0]),
    ));
    SimpleCatalog::new().with_property_graph(SimplePropertyGraph::with_schema(
        ["ds", "g"],
        vec![id, source_id],
        vec![person, knows],
        vec![source, destination],
        vec![edge],
    ))
}

fn graph_expand_unsorted_catalog() -> SimpleCatalog {
    let declarations: Vec<Arc<InstalledGraphPropertyDeclaration>> =
        ["Zeta", "apple", "Bravo"].map(int64_property).into();
    let label = Arc::new(InstalledGraphElementLabel::new(
        "Person",
        declarations.clone(),
    ));
    let node = node_table(
        "PersonTable",
        "people",
        vec![
            Column::new("Zeta", Type::Int64),
            Column::new("apple", Type::Int64),
            Column::new("Bravo", Type::Int64),
        ],
        vec![Arc::clone(&label)],
        declarations
            .iter()
            .enumerate()
            .map(|(index, declaration)| {
                InstalledGraphPropertyDefinition::from_input_column(Arc::clone(declaration), index)
            })
            .collect(),
    );
    SimpleCatalog::new().with_property_graph(SimplePropertyGraph::with_schema(
        ["ds", "g"],
        declarations,
        vec![label],
        vec![node],
        Vec::new(),
    ))
}

fn graph_expand_measure_catalog() -> SimpleCatalog {
    let id = int64_property("id");
    let score = Arc::new(InstalledGraphPropertyDeclaration::of_kind(
        "score",
        Type::Int64,
        GraphPropertyKind::Measure,
    ));
    let label = Arc::new(InstalledGraphElementLabel::new(
        "Person",
        vec![Arc::clone(&id), Arc::clone(&score)],
    ));
    let node = node_table(
        "PersonTable",
        "people",
        vec![
            Column::new("id", Type::Int64),
            Column::new("score", Type::Int64),
        ],
        vec![Arc::clone(&label)],
        vec![
            InstalledGraphPropertyDefinition::from_input_column(Arc::clone(&id), 0),
            InstalledGraphPropertyDefinition::from_input_column(Arc::clone(&score), 1),
        ],
    );
    SimpleCatalog::new().with_property_graph(SimplePropertyGraph::with_schema(
        ["ds", "g"],
        vec![id, score],
        vec![label],
        vec![node],
        Vec::new(),
    ))
}

fn analyzed(sql: &str) -> r::Statement {
    super::support::analyzed_against(&catalog(), sql)
}

fn tvf_scan(statement: &r::Statement) -> &r::TvfScan {
    statement
        .descendants()
        .find_map(|node| match node {
            Node::Scan(r::Scan::Tvf(scan)) => Some(scan.as_ref()),
            _ => None,
        })
        .expect("resolved statement contains a TVF scan")
}

#[test]
fn catalog_tvf_resolves_in_an_ordinary_from_clause() {
    let statement = analyzed("SELECT value, label FROM emit(1)");
    let scan = tvf_scan(&statement);
    assert!(matches!(
        scan.tvf,
        r::TableValuedFunctionIdentity::Catalog(_)
    ));
    assert_eq!(scan.argument_list.len(), 1);
    assert_eq!(
        scan.signature.arguments[0],
        r::ConcreteTvfArgument::Scalar {
            ty: Type::Int64,
            literal_value: Some(r::Value::Int64(1)),
        }
    );
    assert_eq!(scan.column_index_list, [0, 1]);
    assert_eq!(
        scan.column_list
            .iter()
            .map(|column| column.name.as_ref())
            .collect::<Vec<_>>(),
        ["value", "label"]
    );
    let dump = statement.debug_string();
    let tvf_line = dump
        .lines()
        .find(|line| line.contains("TvfScan(emit)"))
        .expect("dump includes the TVF scan");
    assert!(tvf_line.contains("column_index_list=[0, 1]"));
}

#[test]
fn catalog_tvf_prefers_an_exact_overload_over_an_earlier_coercible_one() {
    let statement = analyzed("SELECT result FROM choose_numeric(1)");
    let scan = tvf_scan(&statement);
    assert_eq!(
        scan.signature.arguments[0],
        r::ConcreteTvfArgument::Scalar {
            ty: Type::Int64,
            literal_value: Some(r::Value::Int64(1)),
        }
    );
    assert_eq!(
        scan.function_call_signature.arguments,
        vec![TableValuedFunctionArgument::positional(Type::Int64)],
        "a fixed-output SimpleTableValuedFunction hands back one output schema whichever \
         signature matched, so only `function_call_signature` says which one did"
    );
    assert_eq!(
        scan.argument_list[0]
            .as_expr()
            .expect("a scalar TVF argument")
            .ty(),
        &Type::Int64
    );
}

#[test]
fn catalog_lookup_precedes_tvf_argument_resolution() {
    let error = analyze("SELECT * FROM missing_tvf(no_such_column)", &catalog())
        .expect_err("a missing TVF is rejected before its argument is resolved");
    assert_eq!(
        error.analysis_kind(),
        Some(bigquerysql::AnalysisKind::TableValuedFunctionNotFound),
        "not `TableNotFound`, the one kind a caller may answer 404 with: the service answers \
         `400 invalidQuery` for a missing table-valued function and `404 notFound` for a missing \
         table (bigquerytest-503519, 2026-08-05; `smallquery-gcp-api`'s CLIENT_ERROR_QUERIES)"
    );
    assert!(
        error
            .message()
            .contains("Table-valued function not found: missing_tvf")
    );
}

#[test]
fn tvf_dump_includes_alias_and_output_column_indices() {
    let statement = analyzed("SELECT value FROM emit(1) AS e");
    let dump = statement.debug_string();
    let tvf_line = dump
        .lines()
        .find(|line| line.contains("TvfScan(emit AS e)"))
        .expect("dump includes the aliased TVF scan");
    assert!(tvf_line.contains("column_index_list=[0]"), "{tvf_line}");
}

#[test]
fn a_tvf_scans_unread_output_columns_are_pruned_with_their_ordinals() {
    let both = tvf_scan(&analyzed("SELECT value, label FROM emit(1)")).clone();
    assert_eq!(both.column_index_list, [0, 1]);
    assert_eq!(both.column_list.len(), 2);

    let second = tvf_scan(&analyzed("SELECT label FROM emit(1)")).clone();
    assert_eq!(second.column_index_list, [1]);
    assert_eq!(
        second
            .column_list
            .iter()
            .map(|column| column.name.as_ref())
            .collect::<Vec<_>>(),
        ["label"]
    );

    let none = tvf_scan(&analyzed("SELECT 1 FROM emit(1)")).clone();
    assert!(none.column_index_list.is_empty());
    assert!(none.column_list.is_empty());

    for sql in [
        "SELECT value, label FROM emit(1)",
        "SELECT label FROM emit(1)",
        "SELECT 1 FROM emit(1)",
    ] {
        let statement = analyzed(sql);
        assert!(
            r::validate::validate(&statement).is_empty(),
            "{sql}: {:?}",
            r::validate::validate(&statement)
        );
    }
}

#[test]
fn a_graph_calls_tvf_outputs_survive_pruning_even_when_yield_names_one() {
    let statement =
        analyzed("GRAPH ds.g LET x = 1 CALL emit(x) YIELD value AS y RETURN 1 AS result");
    let scan = tvf_scan(&statement);
    assert_eq!(
        scan.column_index_list,
        [0, 1],
        "{}",
        statement.debug_string()
    );
    assert_eq!(
        scan.column_list
            .iter()
            .map(|column| column.name.as_ref())
            .collect::<Vec<_>>(),
        ["value", "label"],
        "{}",
        statement.debug_string()
    );

    let call = statement
        .descendants()
        .find_map(|node| match node {
            Node::Scan(r::Scan::GraphCall(call)) => Some(call),
            _ => None,
        })
        .expect("named CALL resolves to GraphCallScan");
    assert_eq!(
        call.column_list
            .iter()
            .map(|column| column.name.as_ref())
            .collect::<Vec<_>>(),
        ["x", "value", "label"],
        "{}",
        statement.debug_string()
    );
}

#[test]
fn a_nan_literal_reaches_the_concrete_signature_slot_the_argument_carries() {
    let statement = analyzed("SELECT result FROM choose_numeric(CAST('nan' AS FLOAT64))");
    let scan = tvf_scan(&statement);
    let r::ConcreteTvfArgument::Scalar { literal_value, .. } = &scan.signature.arguments[0] else {
        panic!("choose_numeric takes a scalar")
    };
    assert!(
        matches!(literal_value, Some(r::Value::Float64(value)) if value.is_nan()),
        "the slot carries the argument's own NaN, so the validator's agreement rests on \
         `Value::equals` and not on `PartialEq`, under which `Float64(NaN) != Float64(NaN)`. \
         Got: {literal_value:?}"
    );
}

#[test]
fn named_graph_call_is_lateral_and_yield_renames_its_output() {
    let statement =
        analyzed("GRAPH ds.g LET x = 1 CALL emit(x) YIELD value AS y RETURN y AS result");
    let r::Statement::Query(query) = &statement else {
        panic!("graph query statement")
    };
    let call = query
        .query
        .descendants()
        .find_map(|node| match node {
            Node::Scan(r::Scan::GraphCall(call)) => Some(call),
            _ => None,
        })
        .expect("named CALL resolves to GraphCallScan");
    assert_eq!(call.parameter_list.len(), 1);
    assert_eq!(call.parameter_list[0].column.name.as_ref(), "x");
    assert!(!call.parameter_list[0].is_correlated);
    assert!(matches!(&*call.subquery, r::Scan::Tvf(_)));
    assert_eq!(&*query.output_columns[0].name, "result");
}

#[test]
fn yield_rejects_missing_and_duplicate_tvf_outputs_with_quoted_names() {
    assert_replies_against(
        &catalog(),
        &[
            (
                "GRAPH ds.g MATCH (n) CALL emit(n.id) YIELD missing RETURN 1 AS x",
                "Name missing not found in the TVF output at [1:44]",
            ),
            (
                "GRAPH ds.g MATCH (n) CALL emit(n.id) YIELD `a b` RETURN 1 AS x",
                "Name `a b` not found in the TVF output at [1:44]",
            ),
            (
                "GRAPH ds.g MATCH (n) CALL emit(n.id) YIELD `select` RETURN 1 AS x",
                "Name `select` not found in the TVF output at [1:44]",
            ),
            (
                "GRAPH ds.g MATCH (n) CALL emit(n.id) YIELD value, value RETURN 1 AS x",
                "Name value is already specified in the TVF output at [1:51]",
            ),
            (
                "GRAPH ds.g MATCH (n) CALL emit(n.id) YIELD value AS v, label AS v RETURN 1 AS x",
                "Name v is already specified in the TVF output at [1:62]",
            ),
            (
                "GRAPH ds.g MATCH (n) CALL emit(n.id) YIELD value AS `a b`, label AS `a b` \
                 RETURN 1 AS x",
                "Name `a b` is already specified in the TVF output at [1:66]",
            ),
        ],
        "real_bigquery dry runs 2026-10-14 against bigquerytest-503519 of the same YIELD lists \
         over `CALL sq_scratch.zz_w2ev_tvf(n.id)`, a table function answering (value, label): a \
         name is quoted as an identifier literal, and a repeated name is placed at its alias's \
         AS, or at the name when it has no alias",
        reply::service,
    );
}

#[test]
fn yield_of_a_name_the_tvf_answers_twice_is_ambiguous_and_quoted() {
    let twice = vec![
        Column::new("a b", Type::Int64),
        Column::new("A B", Type::Int64),
    ];
    let catalog = catalog().with_table_valued_function(SimpleTableValuedFunction::new(
        ["twice"],
        vec![TableValuedFunctionSignature {
            arguments: vec![TableValuedFunctionArgument::scalar("input", Type::Int64)],
            result: TableValuedFunctionResult::RelationWithSchema(twice.clone()),
        }],
        TableValuedFunctionOutput::Fixed(twice),
    ));
    assert_replies_against(
        &catalog,
        &[(
            "GRAPH ds.g MATCH (n) CALL twice(n.id) YIELD `a b` RETURN 1 AS x",
            "Ambiguous name: `a b` at [1:45]",
        )],
        "a host TVF may answer one name twice; upstream's YIELD lookup RET_CHECKs a column \
         there, and this analyzer answers the ambiguity as its other graph name lookups do",
        reply::service,
    );
}

#[test]
fn graph_expand_uses_the_static_catalog_graph_schema() {
    let statement = analyzed("SELECT PersonTable_id FROM GRAPH_EXPAND('ds.g')");
    let scan = tvf_scan(&statement);
    let r::TableValuedFunctionIdentity::GraphExpand(call) = &scan.tvf else {
        panic!("GRAPH_EXPAND resolves to its own identity");
    };
    assert_eq!(call.node_table().name(), "PersonTable");
    assert_eq!(
        call.values(),
        [input_column(0), input_column(0)],
        "the identity carries the element table column each result column reads, so the lowering \
         projects a list rather than re-deriving the schema rule; the key `person_id` is published \
         beside the property `id` that renames it"
    );
    assert_eq!(scan.signature.arguments.len(), 3);
    assert_eq!(scan.column_index_list, [0]);
    assert_eq!(scan.column_list[0].name.as_ref(), "PersonTable_id");
    assert_eq!(scan.column_list[0].ty, Type::Int64);
}

#[test]
fn graph_expand_orders_its_result_columns_by_property_name() {
    let statement = super::support::analyzed_against(
        &graph_expand_unsorted_catalog(),
        "SELECT * FROM GRAPH_EXPAND('ds.g')",
    );
    let scan = tvf_scan(&statement);
    assert_eq!(
        scan.column_list
            .iter()
            .map(|column| column.name.as_ref())
            .collect::<Vec<_>>(),
        ["PersonTable_Bravo", "PersonTable_Zeta", "PersonTable_apple"],
        "BigQuery orders the result by property name, comparing bytes rather than folding case \
         (`smallquery-spectests`' `gql/graphs-within-sql/graph-expand.yml`)"
    );
    let r::TableValuedFunctionIdentity::GraphExpand(call) = &scan.tvf else {
        panic!("GRAPH_EXPAND resolves to its own identity");
    };
    assert_eq!(
        call.values(),
        [input_column(2), input_column(0), input_column(1)]
    );
}

#[test]
fn graph_expand_names_a_result_column_for_its_element_table_not_its_label() {
    let error = analyze("SELECT Person_id FROM GRAPH_EXPAND('ds.g')", &catalog())
        .expect_err("the label does not name a result column");
    assert_eq!(
        error.message(),
        "Unrecognized name: Person_id",
        "the prefix is the element table's own name, or its alias where the graph declares one, \
         and never the label (`smallquery-spectests`' `gql/graphs-within-sql/graph-expand.yml`). The service \
         appends `; Did you mean PersonTable_id?`, which this port writes for no name yet"
    );
}

#[test]
fn graph_expand_reads_the_node_tables_of_a_graph_that_also_has_edges() {
    let statement = super::support::analyzed_against(
        &graph_expand_edge_catalog(1, vec![0]),
        "SELECT * FROM GRAPH_EXPAND('ds.g')",
    );
    let scan = tvf_scan(&statement);
    assert_eq!(
        scan.column_list
            .iter()
            .map(|column| column.name.as_ref())
            .collect::<Vec<_>>(),
        ["PersonTable_id"],
        "BigQuery ignores a graph's edge tables here rather than refusing the graph \
         (`smallquery-spectests`' `gql/graphs-within-sql/graph-expand.yml`)"
    );
}

#[test]
fn graph_expand_requires_a_literal_catalog_graph_name() {
    let string_p = AnalyzeOptions::default()
        .with_query_parameters(QueryParameters::named([("p", Type::String)]));
    let error = rejected_with(&catalog(), "SELECT * FROM GRAPH_EXPAND(@p)", &string_p);
    assert_eq!(
        error.upstream_string(),
        "ERROR: Invalid table-valued function GRAPH_EXPAND\nThe 'property_graph' argument in \
         GRAPH_EXPAND TVF must be a STRING literal. [at 1:15]",
        "a query parameter is one of the forms the written-reference check admits, and this \
         second sentence is what refuses it — positioned at the call, not at the argument \
         (bigquerytest-503519, dry run with a declared STRING parameter, 2026-09-09)"
    );
}

#[test]
fn graph_expand_refuses_a_query_parameter_for_its_optional_arguments_after_signature_matching() {
    let options = AnalyzeOptions::default().with_query_parameters(QueryParameters::named([
        ("p", Type::String),
        ("b", Type::Bool),
    ]));
    for (sql, expected) in [
        (
            "SELECT * FROM GRAPH_EXPAND('ds.g', start_node => @p)",
            "ERROR: Invalid table-valued function GRAPH_EXPAND\nThe 'start_node' argument in \
             GRAPH_EXPAND TVF must be a STRING literal. [at 1:15]",
        ),
        (
            "SELECT * FROM GRAPH_EXPAND('ds.g', flatten_results => @b)",
            "ERROR: Invalid table-valued function GRAPH_EXPAND\nThe 'flatten_results' argument in \
             GRAPH_EXPAND TVF must be a BOOL literal. [at 1:15]",
        ),
        (
            "SELECT * FROM GRAPH_EXPAND(@p, start_node => CONCAT('a', 'b'))",
            "ERROR: Invalid table-valued function GRAPH_EXPAND\nThe 'property_graph' argument in \
             GRAPH_EXPAND TVF must be a STRING literal. [at 1:15]",
        ),
        (
            "SELECT * FROM GRAPH_EXPAND(@p, flatten_results => NOT TRUE)",
            "ERROR: Invalid table-valued function GRAPH_EXPAND\nThe 'property_graph' argument in \
             GRAPH_EXPAND TVF must be a STRING literal. [at 1:15]",
        ),
        (
            "SELECT * FROM GRAPH_EXPAND(@p, flatten_results => 1)",
            "ERROR: No matching signature for GRAPH_EXPAND\n  Argument types: STRING, STRING, \
             INT64\n  Signature: GRAPH_EXPAND(STRING, [start_node => STRING], [flatten_results => \
             BOOL])\n    Named argument `flatten_results`: Unable to coerce type INT64 to \
             expected type BOOL [at 1:15]",
        ),
    ] {
        assert_eq!(
            rejected_with(&catalog(), sql, &options).upstream_string(),
            expected,
            "`smallquery-spectests`' `gql/graphs-within-sql/graph-expand.yml` holds these \
             answers as real_bigquery's, each sent with its parameters declared: the reference's \
             literal check precedes the optional arguments' and all of them follow signature \
             matching. `{sql}` said"
        );
    }
}

#[test]
fn a_system_variable_is_not_a_written_graph_reference() {
    let error = analyze("SELECT * FROM GRAPH_EXPAND(@@project_id)", &catalog())
        .expect_err("a system variable is not a literal, a query parameter or a variable");
    assert_eq!(
        error.upstream_string(),
        "ERROR: Unexpected TVF argument type found, expecting literal, query parameter, or \
         variable of type STRING [at 1:28]",
        "`variable` in that sentence is a script variable, not a system variable: \
         `GRAPH_EXPAND(@@project_id)` dry-ran on bigquerytest-503519 (2026-09-09) to exactly \
         this, the same sentence `GRAPH_EXPAND(LOWER('g'))` answers"
    );
}

#[test]
fn graph_expand_checks_arity_then_the_reference_then_the_lookup_then_the_signature() {
    assert_replies_against(
        &catalog(),
        &[
            (
                "SELECT * FROM GRAPH_EXPAND()",
                "ERROR: GRAPH_EXPAND requires 1 to 3 arguments: the property graph reference, and the \
             optional start_node and flatten_results arguments. [at 1:15]",
            ),
            (
                "SELECT * FROM GRAPH_EXPAND('ds.g', 'ds.g', 'ds.g', 'ds.g')",
                "ERROR: GRAPH_EXPAND requires 1 to 3 arguments: the property graph reference, and the \
             optional start_node and flatten_results arguments. [at 1:15]",
            ),
            (
                "SELECT * FROM GRAPH_EXPAND(1, 'g', 'g', 'g')",
                "ERROR: GRAPH_EXPAND requires 1 to 3 arguments: the property graph reference, and the \
             optional start_node and flatten_results arguments. [at 1:15]",
            ),
            (
                "SELECT * FROM GRAPH_EXPAND(1)",
                "ERROR: Unexpected TVF argument type found, expecting literal, query parameter, or \
             variable of type STRING [at 1:28]",
            ),
            (
                "SELECT * FROM GRAPH_EXPAND(1, 'g')",
                "ERROR: Unexpected TVF argument type found, expecting literal, query parameter, or \
             variable of type STRING [at 1:28]",
            ),
            (
                "SELECT * FROM GRAPH_EXPAND(LOWER('g'))",
                "ERROR: Unexpected TVF argument type found, expecting literal, query parameter, or \
             variable of type STRING [at 1:28]",
            ),
            (
                "SELECT * FROM GRAPH_EXPAND('', 'g')",
                "ERROR: property_graph name cannot be empty",
            ),
            (
                "SELECT * FROM GRAPH_EXPAND('g', 'g')",
                "ERROR: Not found: Property graph g",
            ),
            (
                "SELECT * FROM GRAPH_EXPAND('p.ds.absent', 'g')",
                "ERROR: Not found: Property graph p.ds.absent",
            ),
            (
                "SELECT * FROM GRAPH_EXPAND('ds.g', 'ds.g')",
                "ERROR: No matching signature for GRAPH_EXPAND\n  Argument types: STRING, STRING\n  \
             Signature: GRAPH_EXPAND(STRING, [start_node => STRING], [flatten_results => BOOL])\n    \
             Positional argument at 2 is invalid because argument `start_node` can only be referred to by name [at 1:15]",
            ),
            (
                "SELECT * FROM GRAPH_EXPAND('ds.g', 1)",
                "ERROR: No matching signature for GRAPH_EXPAND\n  Argument types: STRING, INT64\n  \
             Signature: GRAPH_EXPAND(STRING, [start_node => STRING], [flatten_results => BOOL])\n    \
             Positional argument at 2 is invalid because argument `start_node` can only be referred to by name [at 1:15]",
            ),
            (
                "SELECT * FROM GRAPH_EXPAND('ds.g', 'ds.g', TRUE)",
                "ERROR: No matching signature for GRAPH_EXPAND\n  Argument types: STRING, STRING, \
             BOOL\n  Signature: GRAPH_EXPAND(STRING, [start_node => STRING], [flatten_results => BOOL])\n    \
             Positional argument at 2 is invalid because argument `start_node` can only be referred to by name [at 1:15]",
            ),
        ],
        "the arity gate admits one to three arguments and runs first; the graph reference \
         alone must be written as a STRING literal, query parameter or variable, and a \
         second or third argument reaches signature matching whatever it is; the reference \
         is emptied of blank segments and looked up before the signature decides. Whether a bare name is refused as unqualified is the catalog's own \
         answer, and this one has no request project or default dataset to give it",
        reply::upstream,
    );
}

#[test]
fn a_pipe_call_into_graph_expand_is_refused_once_its_graph_reference_has_resolved() {
    const REFUSAL: &str = "ERROR: Table-valued function cannot be called with pipe CALL syntax \
                           because its signature does not include a table-typed argument; \
                           Supported signature: GRAPH_EXPAND(STRING, [start_node => STRING], [flatten_results => BOOL]) [at 1:23]";
    #[rustfmt::skip]
    assert_replies_against(
        &catalog(),
        &[
            (
                "SELECT 1 AS a |> CALL GRAPH_EXPAND()",
                "ERROR: GRAPH_EXPAND requires 1 to 3 arguments: the property graph reference, and the \
             optional start_node and flatten_results arguments. [at 1:23]",
            ),
            (
                "SELECT 1 AS a |> CALL GRAPH_EXPAND('g', 'g', 'g', 'g')",
                "ERROR: GRAPH_EXPAND requires 1 to 3 arguments: the property graph reference, and the \
             optional start_node and flatten_results arguments. [at 1:23]",
            ),
            (
                "SELECT 1 AS a |> CALL GRAPH_EXPAND(1)",
                "ERROR: Unexpected TVF argument type found, expecting literal, query parameter, or \
             variable of type STRING [at 1:36]",
            ),
            (
                "SELECT 1 AS a |> CALL GRAPH_EXPAND(use_row_type => TRUE)",
                "ERROR: Unexpected TVF argument type found, expecting literal, query parameter, or \
             variable of type STRING [at 1:36]",
            ),
            (
                "SELECT 1 AS a |> CALL GRAPH_EXPAND('ds.absent')",
                "ERROR: Not found: Property graph ds.absent",
            ),
            ("SELECT 1 AS a |> CALL GRAPH_EXPAND('ds.g')", REFUSAL),
            ("SELECT 1 AS a |> CALL GRAPH_EXPAND('ds.g', use_row_type => TRUE)", REFUSAL),
            ("SELECT 1 AS a |> CALL GRAPH_EXPAND('ds.g', 'x')", REFUSAL),
            ("SELECT 1 AS a |> CALL GRAPH_EXPAND('ds.g', 'x', TRUE)", REFUSAL),
        ],
        "the pipe-CALL table-slot refusal names the signature the property graph reference \
             resolves to, so the arity gate, the written-STRING-reference check and the \
             reference's own lookup all outrank it, while the undeclared-name sentence and \
             signature matching -- which `SELECT * FROM GRAPH_EXPAND('ds.g', use_row_type => \
             TRUE)` and `SELECT * FROM GRAPH_EXPAND('ds.g', 'x')` answer instead -- come after \
             it. `smallquery-spectests`' `gql/graphs-within-sql/graph-expand.yml` holds each \
             of these answers as real_bigquery gave them on 2026-11-06",
        reply::upstream,
    );
}

#[test]
fn a_pipe_call_into_graph_expand_outranks_the_graphs_own_shape() {
    let error = analyze(
        "SELECT 1 AS a |> CALL GRAPH_EXPAND('ds.g')",
        &graph_expand_multi_node_catalog(),
    )
    .expect_err("GRAPH_EXPAND declares no relation argument for a pipe input table");
    assert_eq!(
        error.upstream_string(),
        "ERROR: Table-valued function cannot be called with pipe CALL syntax because its \
         signature does not include a table-typed argument; Supported signature: \
         GRAPH_EXPAND(STRING, [start_node => STRING], [flatten_results => BOOL]) [at 1:23]",
        "a graph `SELECT * FROM GRAPH_EXPAND('ds.g')` refuses as unexpandable still answers the \
         pipe-CALL refusal, so the table-slot check runs before the graph's shape is judged: \
         `SELECT 1 AS a |> CALL GRAPH_EXPAND('sq_scratch.gself')` and `… ('sq_scratch.gself2')` \
         dry-ran on bigquerytest-503519 (2026-09-11) to that refusal while the non-pipe \
         spellings answer `Cycle detected in graph relationships. …` and `The graph must be \
         connected, but it appears to be disconnected. Please specify a starting node.`"
    );
}

#[test]
fn a_builtin_table_valued_function_names_its_signature_in_upper_case_however_it_is_written() {
    let sql = "SELECT * FROM graph_expand('ds.g', 'ds.g')";
    let error = analyze(sql, &catalog()).expect_err("GRAPH_EXPAND's second argument needs a name");
    assert_eq!(
        error.upstream_string(),
        "ERROR: No matching signature for graph_expand\n  Argument types: STRING, STRING\n  \
         Signature: GRAPH_EXPAND(STRING, [start_node => STRING], [flatten_results => BOOL])\n    \
         Positional argument at 2 is invalid because argument `start_node` can only be referred to by name [at 1:15]",
        "the head repeats the written path and the `Signature:` line names the catalog entry, \
         upper case for a builtin: `SELECT * FROM appends()` dry-ran on bigquerytest-503519 \
         (2026-08-26) to `No matching signature for appends with no arguments\n  Signature: \
         APPENDS(TABLE, [TIMESTAMP], [TIMESTAMP])\n    Signature requires at least 1 argument, \
         found 0 arguments`. GRAPH_EXPAND's arity gate lets a second and a third argument \
         through, and the signature refuses them when they are positional"
    );
}

#[test]
fn a_missing_graph_is_unpositioned_and_names_the_reference_as_written() {
    for (sql, expected, named) in [
        (
            "SELECT * FROM GRAPH_EXPAND('p.d.absent')",
            "ERROR: Not found: Property graph p.d.absent",
            &["p", "d", "absent"][..],
        ),
        (
            "GRAPH d.absent MATCH (n) RETURN 1 AS x",
            "ERROR: Not found: Property graph d.absent",
            &["d", "absent"][..],
        ),
        (
            "SELECT * FROM GRAPH_TABLE(d.absent MATCH (n) COLUMNS(1 AS x))",
            "ERROR: Not found: Property graph d.absent",
            &["d", "absent"][..],
        ),
    ] {
        let error = analyze(sql, &catalog()).expect_err("the catalog holds one graph, named g");
        assert_eq!(
            error.upstream_string(),
            expected,
            "the service answers `Not found: Property graph <project>:<dataset>.<graph>` with \
             no `at [L:C]` (bigquerytest-503519, dry run, 2026-08-15), and never \
             googlesql_frontend's positioned `Property graph not found: <path>`. Only a \
             request's project and default dataset can spell the first half, so this crate \
             writes the reference as it was written and `smallquery-engine`'s `FrontendCatalog` \
             spells the sentence. `{sql}` said"
        );
        assert_eq!(
            error
                .unresolved_property_graph_path()
                .expect("the reference travels with the rejection for the catalog to resolve")
                .iter()
                .map(AsRef::as_ref)
                .collect::<Vec<&str>>(),
            named,
            "{sql}"
        );
    }
}

#[test]
fn a_bare_graph_reference_reaches_the_catalog_that_decides_whether_it_is_qualified() {
    let error = analyze("SELECT * FROM GRAPH_EXPAND('g')", &catalog())
        .expect_err("this catalog holds `ds.g` and no bare `g`");
    assert_eq!(
        error.upstream_string(),
        "ERROR: Not found: Property graph g",
        "a bare reference is not refused by arity: BigQuery resolves it against the request's \
         default dataset where there is one (bigquerytest-503519, dry run, 2026-09-10, \
         `--default-dataset sq_scratch`), so `PropertyGraph \"g\" must be qualified with a \
         dataset (e.g. dataset.property_graph).` is `smallquery-engine`'s `FrontendCatalog` \
         answering for a request that has none"
    );
}

#[test]
fn a_graph_reference_of_no_segments_at_all_has_its_own_sentence() {
    for sql in [
        "SELECT * FROM GRAPH_EXPAND('')",
        "SELECT * FROM GRAPH_EXPAND('.')",
        "SELECT * FROM GRAPH_EXPAND('..')",
    ] {
        let error = analyze(sql, &catalog()).expect_err("nothing is left to look up");
        assert_eq!(
            error.upstream_string(),
            "ERROR: property_graph name cannot be empty",
            "empty segments are dropped before the reference is judged, and a reference left \
             with none answers this rather than reaching the catalog (bigquerytest-503519, dry \
             run, 2026-09-10). `{sql}` said"
        );
    }
}

#[test]
fn graph_expand_refuses_several_node_tables_no_edge_makes_navigable() {
    for (shape, catalog, sentence) in [
        (
            "no edge at all",
            graph_expand_multi_node_catalog(),
            "Invalid table-valued function GRAPH_EXPAND\nGraph must have at least one valid edge \
             if there are multiple node tables.",
        ),
        (
            "an edge whose source key does not determine its row",
            graph_expand_edge_catalog(2, vec![0]),
            "Invalid table-valued function GRAPH_EXPAND\nGraph must have at least one valid edge \
             if there are multiple node tables. All edges were ignored because they are ambiguous \
             (not clearly many-to-one or one-to-one).",
        ),
    ] {
        let error = analyze("SELECT * FROM GRAPH_EXPAND('ds.g')", &catalog)
            .expect_err("several node tables need an edge to join them");
        assert_eq!(
            error.message(),
            sentence,
            "{shape}: the ambiguity clause is appended to the first sentence rather than \
             replacing it (`smallquery-spectests`' `gql/graphs-within-sql/graph-expand.yml`)"
        );
    }
}

#[test]
fn graph_expand_joins_two_node_tables_over_a_many_to_one_edge() {
    let statement = super::support::analyzed_against(
        &graph_expand_edge_catalog(2, vec![1]),
        "SELECT * FROM GRAPH_EXPAND('ds.g')",
    );
    let scan = tvf_scan(&statement);
    assert_eq!(
        scan.column_list
            .iter()
            .map(|column| column.name.as_ref())
            .collect::<Vec<_>>(),
        [
            "PersonTable_id",
            "LinkTable_since",
            "LinkTable_source_id",
            "OtherTable_id"
        ],
        "the edge's source node table publishes its columns first whatever order the graph \
         declares them in, and an edge with a property of its own publishes it and then its key \
         between the two node tables: real_bigquery in `smallquery-spectests`' \
         `gql/graphs-within-sql/graph-expand.yml`"
    );
    let r::TableValuedFunctionIdentity::GraphExpand(call) = &scan.tvf else {
        panic!("GRAPH_EXPAND resolves to its own identity");
    };
    let joined = call
        .joined()
        .expect("a two-node-table expansion carries the edge it joins over");
    assert_eq!(call.node_table().name(), "PersonTable");
    assert_eq!(joined.node_table().name(), "OtherTable");
    assert_eq!(joined.edge_table().name(), "LinkTable");
    assert_eq!(call.values(), [input_column(0)]);
    assert_eq!(joined.edge_values(), [input_column(0), input_column(1)]);
    assert_eq!(joined.values(), [input_column(0)]);
    assert_eq!(joined.direction(), r::GraphEdgeDirection::Forward);
}

#[test]
fn a_property_renaming_a_join_column_to_another_type_is_refused() {
    let error = analyze(
        "SELECT * FROM GRAPH_EXPAND('ds.g')",
        &graph_expand_retyped_endpoint_catalog(),
    )
    .expect_err("the join would read a STRING property against an INT64 key");
    assert_eq!(error.kind(), bigquerysql::ErrorKind::Unsupported, "{error}");
    assert!(
        error
            .message()
            .ends_with("a property renames a join column to another type, and what that join answers is not measured"),
        "real_bigquery answers such a graph with jobInternalError, which settles nothing, so \
         this refuses it rather than guess: {error}"
    );
}

#[test]
fn flatten_results_false_over_a_join_is_refused_for_want_of_a_row_type() {
    let error = analyze(
        "SELECT * FROM GRAPH_EXPAND('ds.g', flatten_results => FALSE)",
        &graph_expand_edge_catalog(2, vec![1]),
    )
    .expect_err("a joined table answers a ROW-typed column, which `Type` cannot hold");
    assert_eq!(error.kind(), bigquerysql::ErrorKind::Unsupported, "{error}");
    assert!(
        error
            .message()
            .ends_with("flatten_results => FALSE over a join answers a ROW-typed column, which has no resolved type yet"),
        "the declared gap in `gql/graphs-within-sql/graph-expand.yml` passes on any error, so \
         the refusal itself is pinned here: {error}"
    );
}

#[test]
fn graph_expand_refuses_catalog_shapes_without_enough_static_schema_proof() {
    let error = analyze(
        "SELECT * FROM GRAPH_EXPAND('ds.g')",
        &graph_expand_measure_catalog(),
    )
    .expect_err("the static catalog does not prove the full output schema");
    assert_eq!(
        error.kind(),
        bigquerysql::ErrorKind::Unsupported,
        "a measure property: {error}"
    );
    assert!(
        error
            .message()
            .starts_with("GRAPH_EXPAND is implemented for one node table, or two joined"),
        "a measure property: {error}"
    );
}

#[test]
fn a_horizontal_aggregates_element_column_is_no_parameter_of_the_graph_call() {
    let statement = analyzed(
        "GRAPH ds.g LET x = 1 CALL emit(x + (SELECT z FROM GRAPH_TABLE(ds.g LET a = [1, 2] \
         LET z = SUM(a) RETURN z))) YIELD value AS y RETURN y AS result",
    );
    let call = statement
        .descendants()
        .find_map(|node| match node {
            Node::Scan(r::Scan::GraphCall(call)) => Some(call),
            _ => None,
        })
        .expect("named CALL resolves to GraphCallScan");
    let parameters: Vec<_> = call
        .parameter_list
        .iter()
        .map(|parameter| (parameter.column.name.as_ref(), parameter.is_correlated))
        .collect();
    assert_eq!(
        parameters,
        [("x", false)],
        "the element column SUM(a) binds is produced inside the call's own subquery, so only \
         the graph variable crosses into the CALL; BigQuery's answer for this statement is \
         unmeasured\n{}",
        statement.debug_string()
    );
}

#[test]
fn a_subquery_in_a_graph_calls_tvf_argument_receives_a_graph_variable_as_correlated() {
    for sql in [
        "GRAPH ds.g LET x = 1 CALL emit((SELECT z + x FROM UNNEST([1]) AS z)) YIELD value AS y \
         RETURN y AS result",
        "GRAPH ds.g LET x = 1 CALL emit((SELECT (SELECT x))) YIELD value AS y RETURN y AS result",
        "GRAPH ds.g MATCH (n) CALL emit((SELECT n.id)) YIELD value AS y RETURN y AS result",
        "GRAPH ds.g LET x = 1 CALL emit(VALUE { MATCH (m) WHERE m.id = x RETURN m.id }) \
         YIELD value AS y RETURN y AS result",
        "GRAPH ds.g LET x = 1 CALL emit(IF(EXISTS { MATCH (m) WHERE m.id = x }, 1, 0)) \
         YIELD value AS y RETURN y AS result",
    ] {
        let statement = analyzed(sql);
        let call = statement
            .descendants()
            .find_map(|node| match node {
                Node::Scan(r::Scan::GraphCall(call)) => Some(call),
                _ => None,
            })
            .expect("named CALL resolves to GraphCallScan");
        let parameters: Vec<_> = call
            .subquery
            .descendants()
            .filter_map(|node| match node {
                Node::Expr(r::Expr::SubqueryExpr(subquery)) => Some(&subquery.parameter_list),
                _ => None,
            })
            .flatten()
            .map(|parameter| (parameter.column.id, parameter.is_correlated))
            .collect();
        assert!(
            !parameters.is_empty()
                && parameters.iter().all(|&(id, is_correlated)| is_correlated
                    && call.parameter_list.iter().any(|p| p.column.id == id)),
            "`{sql}`: every subquery inside the call reads the graph variable as one of the \
             call's correlated parameters; BigQuery's answer for this statement is unmeasured, \
             got {parameters:?}\n{}",
            statement.debug_string()
        );
    }
}

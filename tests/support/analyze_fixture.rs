use crate::schema::{columns, table};
use bigquerysql::catalog::{
    GraphElementLabel, GraphElementTable, GraphNodeTable, GraphPropertyDeclaration,
    GraphPropertyDefinition, SimpleConnection, SimpleConstant, SimpleModel, SimplePropertyGraph,
    SimpleTableValuedFunction, TableKind, TableValuedFunctionArgument, TableValuedFunctionOutput,
    TableValuedFunctionResult, TableValuedFunctionSignature,
};
use bigquerysql::resolved::Value;
use bigquerysql::types::StructField;
use bigquerysql::{Column, SimpleCatalog, SimpleTable, Type};
use std::sync::Arc;

pub(crate) fn catalog() -> SimpleCatalog {
    let int32_and_string = || {
        vec![
            Column::pseudo("Key", Type::Int64),
            Column::pseudo("Value", Type::String),
        ]
    };
    let strings = Type::Array(Type::String.into());
    let mut catalog = SimpleCatalog::new()
        .with_property_graph(SimplePropertyGraph::new(["g"]))
        .with_property_graph(graph_properties())
        .with_model(SimpleModel::new(["ds", "m"]))
        .with_connection(SimpleConnection::new(["sq_scratch", "conn"]))
        .with_connection(SimpleConnection::new(["$connection_default"]))
        .with_table_valued_function(SimpleTableValuedFunction::new(
            ["pipe_relation"],
            TableValuedFunctionSignature {
                arguments: vec![TableValuedFunctionArgument::relation_with_schema(
                    columns("x INT64, label STRING"),
                    false,
                )],
                result: TableValuedFunctionResult::RelationWithSchema(columns("found BOOL")),
            },
            TableValuedFunctionOutput::Fixed(columns("found BOOL")),
        ));
    for (name, value) in [
        (&["TestConstantInt64"][..], 1),
        (&["ns", "answer"], 42),
        (&["label"], -1),
    ] {
        let name = name.iter().copied();
        let constant = SimpleConstant::new(name, Type::Int64, Value::Int64(value));
        catalog = catalog.with_constant(constant);
    }
    let fields = vec![
        StructField::named("a", Type::Int64),
        StructField::named("b", Type::String),
    ];
    let value = Value::Struct(vec![Value::Int64(7), Value::String("s".to_string())]);
    catalog = catalog.with_constant(SimpleConstant::new(
        ["cs"],
        Type::Struct(fields.into()),
        value,
    ));
    for table in [
        table("t", "x INT64, label STRING"),
        table("PartitionedTable", "d DATE").partitioned(),
        table("nested", "arr ARRAY<INT64>, st STRUCT<a INT64, b STRING>"),
        table(
            "deep",
            "n INT64, st STRUCT<a INT64, b STRUCT<c INT64, d STRING>>, \
             sarr ARRAY<STRUCT<e INT64>>, j JSON",
        ),
        table(
            "collated_insert",
            "v FLOAT64, s STRING COLLATE 'und:ci', arr ARRAY<STRING COLLATE 'und:ci'>",
        ),
        table("measured", "v FLOAT64"),
        table("dated", "d DATE, s STRING"),
        table("KeyValue", "Key INT64, Value STRING"),
        table("dup", "c INT64, c STRING"),
        table(
            "GeographyTable",
            "key INT64, text STRING, geo1 GEOGRAPHY, geo2 GEOGRAPHY",
        ),
        table("JSONTable", "json_col JSON"),
        table("RangeArrayTable", "range_arr ARRAY<RANGE<DATE>>"),
        table("sq_scratch.pk_t", "id INT64, sub STRING, other INT64").with_primary_key(vec![0, 1]),
        table("sq_scratch.pk_one", "k INT64, x INT64, y INT64").with_primary_key(vec![0]),
        table("sq_scratch.pk_two", "a INT64, b INT64, c INT64, d INT64")
            .with_primary_key(vec![0, 1]),
        table(
            "sweep",
            "c_string STRING, c_int64 INT64, c_json JSON, c_struct STRUCT<x INT64>, \
             c_arr_float64 ARRAY<FLOAT64>",
        ),
        table("a_view", "x INT64").with_kind(TableKind::View),
        table("gt_person", "id INT64, name STRING"),
        table("NoColumns", ""),
        SimpleTable::new(
            "PassthroughTableWithPseudoColumn",
            vec![
                Column::new("b", Type::Int64),
                Column::pseudo("_PSEUDO", Type::Int64),
            ],
        ),
        SimpleTable::new("AllPseudoColumns", int32_and_string()),
        SimpleTable::new(
            "AllPseudoColumnsWithRepeated",
            [
                int32_and_string(),
                vec![Column::pseudo("RepeatedValue", strings)],
            ]
            .concat(),
        ),
        SimpleTable::new(
            "DuplicateColumns",
            vec![
                Column::new("DuplicateColumn", Type::Int64),
                Column::new("DuplicateColumn", Type::String),
            ],
        ),
    ] {
        catalog = catalog.with_table(table);
    }
    catalog
}

fn graph_properties() -> SimplePropertyGraph {
    let properties: Vec<_> = [
        ("id", Type::Int64),
        ("name", Type::String),
        ("age", Type::Int64),
        ("accountId", Type::Int64),
        ("balance", Type::Int64),
    ]
    .into_iter()
    .map(|(name, ty)| Arc::new(GraphPropertyDeclaration::new(name, ty)))
    .collect();
    let mut labels = Vec::new();
    let mut nodes = Vec::new();
    for (name, indices) in [("Person", [0, 1, 2]), ("Account", [0, 3, 4])] {
        let exposed: Vec<_> = indices
            .into_iter()
            .map(|index| Arc::clone(&properties[index]))
            .collect();
        let label = Arc::new(GraphElementLabel::new(name, exposed.clone()));
        let input = Arc::new(SimpleTable::new(
            name,
            exposed
                .iter()
                .map(|property| Column::new(property.name(), property.ty().clone()))
                .collect(),
        ));
        nodes.push(Arc::new(GraphNodeTable::new(GraphElementTable::new(
            name,
            ["graph_properties"],
            input,
            vec![0],
            vec![Arc::clone(&label)],
            exposed
                .into_iter()
                .enumerate()
                .map(|(index, property)| {
                    GraphPropertyDefinition::from_input_column(property, index)
                })
                .collect(),
        ))));
        labels.push(label);
    }
    SimplePropertyGraph::with_schema(["graph_properties"], properties, labels, nodes, Vec::new())
}

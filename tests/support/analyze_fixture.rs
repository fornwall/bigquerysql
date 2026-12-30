use crate::schema::{columns, table};
use bigquerysql::catalog::{
    GraphElementLabel, GraphElementTable, GraphPropertyDeclaration, GraphPropertyDefinition,
    GraphPropertyValue, Model, PropertyGraph, SimpleTableValuedFunction, TableKind,
    TableValuedFunctionArgument, TableValuedFunctionArgumentKind, TableValuedFunctionSignature,
};
use bigquerysql::column_schema::{PartitionKind, TimeGranularity};
use bigquerysql::resolved::Value;
use bigquerysql::types::StructField;
use bigquerysql::{AnalyzeOptions, Column, SimpleCatalog, SimpleTable, Type, Variable};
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
        .with_property_graph(PropertyGraph::new(["g"]))
        .with_property_graph(graph_properties())
        .with_model(Model {
            full_name: "ds.m".to_owned(),
            ..Model::default()
        })
        .with_connection("sq_scratch.conn")
        .with_table_valued_function(SimpleTableValuedFunction::new(
            ["pipe_relation"],
            TableValuedFunctionSignature {
                arguments: vec![TableValuedFunctionArgument::new(
                    TableValuedFunctionArgumentKind::RelationWithSchema(columns(
                        "x INT64, label STRING",
                    )),
                )],
                result: Some(columns("found BOOL")),
            },
        ));
    let keyed = |name, schema, key: &[usize]| SimpleTable {
        primary_key: key.to_vec(),
        ..table(name, schema)
    };
    for table in [
        table("t", "x INT64, label STRING"),
        SimpleTable {
            partitioning: Some(PartitionKind::TimeColumn {
                column: "d".to_owned(),
                granularity: TimeGranularity::Day,
            }),
            ..table("PartitionedTable", "d DATE, s STRING")
        },
        SimpleTable {
            partitioning: Some(PartitionKind::IntegerRange {
                column: "id".to_owned(),
                start: 0,
                end: 100,
                interval: 10,
            }),
            ..table("ranged_vectors", "id INT64, x INT64, v ARRAY<FLOAT64>")
        },
        SimpleTable {
            partitioning: Some(PartitionKind::TimeColumn {
                column: "ts".to_owned(),
                granularity: TimeGranularity::Day,
            }),
            ..table("daily_vectors", "ts TIMESTAMP, d DATE, v ARRAY<FLOAT64>")
        },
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
        keyed(
            "sq_scratch.pk_t",
            "id INT64, sub STRING, other INT64",
            &[0, 1],
        ),
        keyed("sq_scratch.pk_one", "k INT64, x INT64, y INT64", &[0]),
        keyed(
            "sq_scratch.pk_two",
            "a INT64, b INT64, c INT64, d INT64",
            &[0, 1],
        ),
        table(
            "sweep",
            "c_string STRING, c_int64 INT64, c_json JSON, c_struct STRUCT<x INT64>, \
             c_arr_float64 ARRAY<FLOAT64>",
        ),
        SimpleTable {
            kind: TableKind::View,
            ..table("a_view", "x INT64")
        },
        SimpleTable {
            kind: TableKind::MaterializedView,
            ..table("a_materialized_view", "x INT64")
        },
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

/// Options with the script variables that some statements read.
pub(crate) fn options() -> AnalyzeOptions {
    let mut options = AnalyzeOptions::default();
    let fields = vec![
        StructField::named("a", Type::Int64),
        StructField::named("b", Type::String),
    ];
    let value = Value::Struct(vec![Value::Int64(7), Value::String("s".to_string())]);
    for (name, ty, value) in [
        ("TestConstantInt64", Type::Int64, Value::Int64(1)),
        ("answer", Type::Int64, Value::Int64(42)),
        ("label", Type::Int64, Value::Int64(-1)),
        ("cs", Type::Struct(fields.into()), value),
        (
            "snapshot_time",
            Type::Timestamp,
            Value::Timestamp(1_789_430_400_000_000),
        ),
    ] {
        options.variables.declare(Variable {
            value: Some(value),
            ..Variable::new(name, ty)
        });
    }
    options
}

fn graph_properties() -> PropertyGraph {
    let properties: Vec<_> = [
        ("id", Type::Int64),
        ("name", Type::String),
        ("age", Type::Int64),
        ("accountId", Type::Int64),
        ("balance", Type::Int64),
    ]
    .into_iter()
    .map(|(name, ty)| {
        Arc::new(GraphPropertyDeclaration {
            name: name.to_owned(),
            ty,
            is_measure: false,
        })
    })
    .collect();
    let mut graph = PropertyGraph::new(["graph_properties"]);
    for (name, indices) in [("Person", [0, 1, 2]), ("Account", [0, 3, 4])] {
        let exposed: Vec<_> = indices
            .into_iter()
            .map(|index| Arc::clone(&properties[index]))
            .collect();
        let columns = exposed
            .iter()
            .map(|property| Column::new(property.name.as_str(), property.ty.clone()))
            .collect();
        let label = Arc::new(GraphElementLabel {
            name: name.to_owned(),
            property_declarations: exposed.clone(),
        });
        graph.node_tables.push(Arc::new(GraphElementTable {
            name: name.to_owned(),
            property_graph_name_path: graph.name_path.clone(),
            input_table: Arc::new(SimpleTable::new(name, columns)),
            key_columns: vec![0],
            labels: vec![Arc::clone(&label)],
            property_definitions: exposed
                .into_iter()
                .enumerate()
                .map(|(index, declaration)| GraphPropertyDefinition {
                    declaration,
                    value: GraphPropertyValue::InputColumn(index),
                })
                .collect(),
        }));
        graph.labels.push(label);
    }
    graph.property_declarations = properties;
    graph
}

use bigquerysql::resolved as r;
use bigquerysql::{
    Column, SimpleCatalog, SimpleTable, Type,
    catalog::{
        SimpleConnection, SimpleConstant, SimpleModel, SimplePropertyGraph,
        SimpleTableValuedFunction, TableValuedFunctionArgument, TableValuedFunctionOutput,
        TableValuedFunctionResult, TableValuedFunctionSignature,
    },
    types::{EnumType, EnumValue, ProtoField, ProtoFieldCardinality, ProtoType, StructField},
};
use std::sync::Arc;

pub(crate) fn catalog() -> SimpleCatalog {
    SimpleCatalog::new()
        .with_property_graph(SimplePropertyGraph::new(["g"]))
        .with_property_graph(graph_properties())
        .with_model(SimpleModel::new(["ds", "m"]))
        .with_connection(SimpleConnection::new(["sq_scratch", "conn"]))
        .with_connection(SimpleConnection::new(["$connection_default"]))
        .with_table_valued_function(SimpleTableValuedFunction::new(
            ["pipe_relation"],
            vec![TableValuedFunctionSignature {
                arguments: vec![TableValuedFunctionArgument::relation_with_schema(
                    vec![
                        Column::new("x", Type::Int64),
                        Column::new("label", Type::String),
                    ],
                    false,
                )],
                result: TableValuedFunctionResult::RelationWithSchema(vec![Column::new(
                    "found",
                    Type::Bool,
                )]),
            }],
            TableValuedFunctionOutput::Fixed(vec![Column::new("found", Type::Bool)]),
        ))
        .with_table(SimpleTable::new(
            "t",
            vec![
                Column::new("x", Type::Int64),
                Column::new("label", Type::String),
            ],
        ))
        .with_table(
            SimpleTable::new("PartitionedTable", vec![Column::new("d", Type::Date)]).partitioned(),
        )
        .with_table(SimpleTable::new(
            "nested",
            vec![
                Column::new("arr", Type::Array(Arc::new(Type::Int64))),
                Column::new(
                    "st",
                    Type::Struct(
                        vec![
                            StructField::named("a", Type::Int64),
                            StructField::named("b", Type::String),
                        ]
                        .into(),
                    ),
                ),
            ],
        ))
        .with_table(SimpleTable::new(
            "deep",
            vec![
                Column::new("n", Type::Int64),
                Column::new(
                    "st",
                    Type::Struct(
                        vec![
                            StructField::named("a", Type::Int64),
                            StructField::named(
                                "b",
                                Type::Struct(
                                    vec![
                                        StructField::named("c", Type::Int64),
                                        StructField::named("d", Type::String),
                                    ]
                                    .into(),
                                ),
                            ),
                        ]
                        .into(),
                    ),
                ),
                Column::new(
                    "sarr",
                    Type::Array(Arc::new(Type::Struct(
                        vec![StructField::named("e", Type::Int64)].into(),
                    ))),
                ),
                Column::new("j", Type::Json),
            ],
        ))
        .with_table(SimpleTable::new(
            "collated_insert",
            vec![
                Column::new("v", Type::Float64),
                Column::new("s", Type::String).with_collation(bigquerysql::types::Collation::UndCi),
                Column::new("arr", Type::Array(Arc::new(Type::String))).with_collation(
                    bigquerysql::types::Collation::Children(
                        vec![bigquerysql::types::Collation::UndCi].into(),
                    ),
                ),
            ],
        ))
        .with_table(SimpleTable::new(
            "measured",
            vec![Column::new("v", Type::Float64)],
        ))
        .with_table(SimpleTable::new(
            "dated",
            vec![Column::new("d", Type::Date), Column::new("s", Type::String)],
        ))
        .with_table(SimpleTable::new(
            "KeyValue",
            vec![
                Column::new("Key", Type::Int64),
                Column::new("Value", Type::String),
            ],
        ))
        .with_table(SimpleTable::new(
            "dup",
            vec![
                Column::new("c", Type::Int64),
                Column::new("c", Type::String),
            ],
        ))
        .with_table(SimpleTable::new(
            "GeographyTable",
            vec![
                Column::new("key", Type::Int64),
                Column::new("text", Type::String),
                Column::new("geo1", Type::Geography),
                Column::new("geo2", Type::Geography),
            ],
        ))
        .with_table(SimpleTable::new(
            "JSONTable",
            vec![Column::new("json_col", Type::Json)],
        ))
        .with_table(SimpleTable::new(
            "RangeArrayTable",
            vec![Column::new(
                "range_arr",
                Type::Array(Arc::new(Type::Range(Arc::new(Type::Date)))),
            )],
        ))
        .with_table(
            SimpleTable::new(
                "sq_scratch.pk_t",
                vec![
                    Column::new("id", Type::Int64),
                    Column::new("sub", Type::String),
                    Column::new("other", Type::Int64),
                ],
            )
            .with_primary_key(vec![0, 1]),
        )
        .with_table(
            SimpleTable::new(
                "sq_scratch.pk_one",
                vec![
                    Column::new("k", Type::Int64),
                    Column::new("x", Type::Int64),
                    Column::new("y", Type::Int64),
                ],
            )
            .with_primary_key(vec![0]),
        )
        .with_table(
            SimpleTable::new(
                "sq_scratch.pk_two",
                vec![
                    Column::new("a", Type::Int64),
                    Column::new("b", Type::Int64),
                    Column::new("c", Type::Int64),
                    Column::new("d", Type::Int64),
                ],
            )
            .with_primary_key(vec![0, 1]),
        )
        .with_table(SimpleTable::new(
            "gt_person",
            vec![
                Column::new("id", Type::Int64),
                Column::new("name", Type::String),
            ],
        ))
        .with_table(SimpleTable::new("NoColumns", vec![]))
        .with_table(SimpleTable::new(
            "PassthroughTableWithPseudoColumn",
            vec![
                Column::new("b", Type::Int64),
                Column::pseudo("_PSEUDO", Type::Int64),
            ],
        ))
        .with_table(SimpleTable::new(
            "AllPseudoColumns",
            vec![
                Column::pseudo("Key", Type::Int32),
                Column::pseudo("Value", Type::String),
            ],
        ))
        .with_table(SimpleTable::new(
            "AllPseudoColumnsWithRepeated",
            vec![
                Column::pseudo("Key", Type::Int32),
                Column::pseudo("Value", Type::String),
                Column::pseudo("RepeatedValue", Type::Array(Arc::new(Type::String))),
            ],
        ))
        .with_table(SimpleTable::new(
            "DuplicateColumns",
            vec![
                Column::new("DuplicateColumn", Type::Int32),
                Column::new("DuplicateColumn", Type::String),
            ],
        ))
        .with_constant(SimpleConstant::new(
            ["TestConstantInt64"],
            Type::Int64,
            r::Value::Int64(1),
        ))
        .with_constant(SimpleConstant::new(
            ["ns", "answer"],
            Type::Int64,
            r::Value::Int64(42),
        ))
        .with_constant(SimpleConstant::new(
            ["cs"],
            Type::Struct(Arc::new(vec![
                StructField::named("a", Type::Int64),
                StructField::named("b", Type::String),
            ])),
            r::Value::Struct(vec![r::Value::Int64(7), r::Value::String("s".to_string())]),
        ))
        .with_constant(SimpleConstant::new(
            ["label"],
            Type::Int64,
            r::Value::Int64(-1),
        ))
        .with_type(
            ["TestEnum"],
            Type::Enum(
                EnumType::from_proto(
                    "googlesql_test.TestEnum",
                    vec![
                        EnumValue::new("TESTENUM0", 0),
                        EnumValue::new("TESTENUM1", 1),
                    ],
                )
                .into(),
            ),
        )
        .with_type(
            ["googlesql_test.KitchenSinkPB"],
            Type::Proto(ProtoType::new("googlesql_test.KitchenSinkPB").into()),
        )
        .with_type(["TestMessage"], test_message())
        .with_table(SimpleTable::new(
            "protos",
            vec![Column::new("p", test_message())],
        ))
}

fn graph_properties() -> SimplePropertyGraph {
    use bigquerysql::catalog::{
        GraphNodeTable, InstalledGraphElementLabel, InstalledGraphElementTable,
        InstalledGraphPropertyDeclaration, InstalledGraphPropertyDefinition,
    };
    let properties: Vec<_> = [
        ("id", Type::Int64),
        ("name", Type::String),
        ("age", Type::Int64),
        ("accountId", Type::Int64),
        ("balance", Type::Int64),
    ]
    .into_iter()
    .map(|(name, ty)| Arc::new(InstalledGraphPropertyDeclaration::new(name, ty)))
    .collect();
    let mut labels = Vec::new();
    let mut nodes = Vec::new();
    for (name, indices) in [("Person", [0, 1, 2]), ("Account", [0, 3, 4])] {
        let exposed: Vec<_> = indices
            .into_iter()
            .map(|index| Arc::clone(&properties[index]))
            .collect();
        let label = Arc::new(InstalledGraphElementLabel::new(name, exposed.clone()));
        let input = Arc::new(SimpleTable::new(
            name,
            exposed
                .iter()
                .map(|property| Column::new(property.name(), property.ty().clone()))
                .collect(),
        ));
        nodes.push(Arc::new(GraphNodeTable::new(
            InstalledGraphElementTable::new(
                name,
                ["graph_properties"],
                input,
                vec![0],
                vec![Arc::clone(&label)],
                exposed
                    .into_iter()
                    .enumerate()
                    .map(|(index, property)| {
                        InstalledGraphPropertyDefinition::from_input_column(property, index)
                    })
                    .collect(),
            ),
        )));
        labels.push(label);
    }
    SimplePropertyGraph::with_schema(["graph_properties"], properties, labels, nodes, Vec::new())
}

pub(crate) fn test_message() -> Type {
    Type::Proto(
        ProtoType::with_fields(
            "pkg.TestMessage",
            vec![
                ProtoField::new("key", 1, Type::Int64, ProtoFieldCardinality::Required),
                ProtoField::new("label", 2, Type::String, ProtoFieldCardinality::Optional),
                ProtoField::new(
                    "values",
                    3,
                    Type::Array(Type::Int64.into()),
                    ProtoFieldCardinality::Repeated,
                ),
                ProtoField::top_level_extension(
                    ["pkg"],
                    "ext",
                    100,
                    Type::String,
                    ProtoFieldCardinality::Optional,
                ),
                ProtoField::extension_in_message(
                    ["pkg", "Holder"],
                    "scoped",
                    101,
                    Type::String,
                    ProtoFieldCardinality::Optional,
                ),
            ],
        )
        .into(),
    )
}

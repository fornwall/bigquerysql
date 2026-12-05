#[cfg(test)]
use bigquerysql::catalog::{CatalogError, GraphPropertyValue, PropertyGraph};
use bigquerysql::types::MeasureType;
use bigquerysql::{
    Catalog, Column, SimpleCatalog, SimpleTable, Type,
    catalog::{
        CatalogFunctionOptions, GraphEdgeTable, GraphNodeTable, InstalledGraphElementLabel,
        InstalledGraphElementTable, InstalledGraphNodeTableReference,
        InstalledGraphPropertyDeclaration, InstalledGraphPropertyDefinition, SimpleConnection,
        SimpleModel, SimplePropertyGraph, SimpleTableValuedFunction, Table, TableKind,
        TableValuedFunctionArgument, TableValuedFunctionOutput, TableValuedFunctionResult,
        TableValuedFunctionSignature, UserDefinedArgumentInfo, UserDefinedArgumentType,
        UserDefinedFunction, UserDefinedFunctionSignature, WindowOrdering, WindowSupport,
    },
    resolved::{ArgumentCardinality, FunctionKind},
    types::{Collation, StructField},
};
use std::sync::Arc;

use super::array;

fn structure(fields: &[(&str, Type)]) -> Type {
    Type::Struct(
        fields
            .iter()
            .map(|(name, ty)| StructField::named(*name, ty.clone()))
            .collect::<Vec<_>>()
            .into(),
    )
}

fn anonymous_structure(fields: &[Type]) -> Type {
    Type::Struct(
        fields
            .iter()
            .cloned()
            .map(StructField::unnamed)
            .collect::<Vec<_>>()
            .into(),
    )
}

fn struct_ab() -> Type {
    structure(&[("a", Type::Int32), ("b", Type::String)])
}

fn t(name: &str, columns: &[(&str, Type)]) -> SimpleTable {
    t_pseudo(name, columns, &[])
}

fn t_pseudo(name: &str, columns: &[(&str, Type)], pseudo: &[(&str, Type)]) -> SimpleTable {
    SimpleTable::new(
        name,
        columns
            .iter()
            .map(|(n, ty)| Column::new(*n, ty.clone()))
            .chain(pseudo.iter().map(|(n, ty)| Column::pseudo(*n, ty.clone())))
            .collect(),
    )
}

fn sample_value_tables() -> [SimpleTable; 7] {
    let value_table = |name: &str, ty: Type| t(name, &[("value", ty)]).value_table();
    let doubly_nested = structure(&[
        ("e", Type::Int32),
        ("f", structure(&[("c", Type::Int32), ("d", struct_ab())])),
    ]);
    [
        value_table("TestStructValueTable", struct_ab()),
        value_table("TestNestedStructValueTable", doubly_nested.clone()),
        value_table("TestWithDoublyNestedStructNoUidValueTable", doubly_nested),
        value_table(
            "StructWithOneFieldValueTable",
            structure(&[("x", Type::Int64)]),
        ),
        value_table("Int32ValueTable", Type::Int32),
        value_table("Int32ArrayValueTable", array(Type::Int32)),
        t("Int64ValueTable", &[("IntValue", Type::Int64)])
            .value_table()
            .with_primary_key(vec![0]),
    ]
}

fn complex_collated_table() -> SimpleTable {
    let children = |collations: Vec<Collation>| Collation::Children(collations.into());
    let bool_string = structure(&[("a", Type::Bool), ("b", Type::String)]);
    let array_of_struct = array(bool_string);
    let struct_collation = children(vec![Collation::Unspecified, Collation::UndCi]);
    let array_collation = children(vec![struct_collation.clone()]);
    SimpleTable::new(
        "ComplexCollatedTable",
        vec![
            Column::new("string_no_collation", Type::String),
            Column::new("array_of_struct_ci", array_of_struct.clone())
                .with_collation(array_collation.clone()),
            Column::new(
                "struct_with_array_of_struct_ci",
                structure(&[("a", Type::Int32), ("b", array_of_struct)]),
            )
            .with_collation(children(vec![Collation::Unspecified, array_collation])),
            Column::new(
                "struct_of_struct_ci",
                structure(&[("c", Type::Int32), ("d", struct_ab())]),
            )
            .with_collation(children(vec![Collation::Unspecified, struct_collation])),
            Column::new(
                "struct_with_string_ci_binary",
                structure(&[("a", Type::String), ("b", Type::String)]),
            )
            .with_collation(children(vec![Collation::UndCi, Collation::named("binary")])),
            Column::new(
                "struct_of_double_and_string_ci_and_array_ci",
                structure(&[
                    ("a", Type::Float64),
                    ("b", Type::String),
                    ("c", array(Type::String)),
                ]),
            )
            .with_collation(children(vec![
                Collation::Unspecified,
                Collation::UndCi,
                children(vec![Collation::UndCi]),
            ])),
        ],
    )
}

struct SampleCatalog {
    objects: SimpleCatalog,
}

impl Catalog for SampleCatalog {
    fn find_table(
        &self,
        path: &[&str],
    ) -> Result<Arc<dyn Table>, bigquerysql::catalog::CatalogError> {
        let prefix = path
            .iter()
            .take_while(|part| part.eq_ignore_ascii_case("recursive_catalog"))
            .count();
        if let [catalog, name] = &path[prefix..]
            && catalog.eq_ignore_ascii_case("nested_catalog")
            && name.eq_ignore_ascii_case("NestedKeyValue")
        {
            return self.objects.find_table(&["KeyValue"]);
        }
        self.objects.find_table(path)
    }

    fn find_table_valued_function(
        &self,
        path: &[&str],
    ) -> Result<
        Arc<dyn bigquerysql::catalog::TableValuedFunction>,
        bigquerysql::catalog::CatalogError,
    > {
        self.objects.find_table_valued_function(path)
    }

    fn find_model(
        &self,
        path: &[&str],
    ) -> Result<Arc<dyn bigquerysql::catalog::Model>, bigquerysql::catalog::CatalogError> {
        self.objects.find_model(path)
    }

    fn find_connection(
        &self,
        path: &[&str],
    ) -> Result<Arc<dyn bigquerysql::catalog::Connection>, bigquerysql::catalog::CatalogError> {
        self.objects.find_connection(path)
    }

    fn find_function(
        &self,
        path: &[&str],
    ) -> Result<Arc<dyn UserDefinedFunction>, bigquerysql::catalog::CatalogError> {
        self.objects.find_function(path)
    }

    fn find_procedure(
        &self,
        path: &[&str],
    ) -> Result<Arc<dyn bigquerysql::catalog::Procedure>, bigquerysql::catalog::CatalogError> {
        self.objects.find_procedure(path)
    }

    fn find_type(&self, path: &[&str]) -> Result<Type, bigquerysql::catalog::CatalogError> {
        self.objects.find_type(path)
    }

    fn find_property_graph(
        &self,
        path: &[&str],
    ) -> Result<Arc<dyn bigquerysql::catalog::PropertyGraph>, bigquerysql::catalog::CatalogError>
    {
        self.objects.find_property_graph(path)
    }

    fn find_constant(
        &self,
        path: &[&str],
    ) -> Result<(Arc<dyn bigquerysql::catalog::Constant>, usize), bigquerysql::catalog::CatalogError>
    {
        self.objects.find_constant(path)
    }
}

pub fn sample_catalog() -> impl Catalog {
    let mut catalog = SimpleCatalog::new();
    for table in [
        t("Value", &[("Value", Type::Int64), ("Value_1", Type::Int64)]),
        t("KeyValue", &[("Key", Type::Int64), ("Value", Type::String)]),
        t(
            "MultipleColumns",
            &[
                ("int_a", Type::Int64),
                ("string_a", Type::String),
                ("int_b", Type::Int64),
                ("string_b", Type::String),
                ("int_c", Type::Int64),
                ("int_d", Type::Int64),
            ],
        ),
        t("TableWithTimestampColumn", &[("ts_col", Type::Timestamp)]),
        t(
            "TableWithMixedCaseColumn",
            &[("ts_col", Type::Timestamp), ("MiXeD_cAsE", Type::String)],
        ),
        t(
            "KeyValueWithPrimaryKey",
            &[("Key", Type::Int64), ("Value", Type::String)],
        ),
        SimpleTable::new(
            "UpdateToDefaultTable",
            vec![
                Column::new("writable", Type::Int64),
                Column::new("readonly", Type::Int64).with_writable(false),
                Column::new("readonly_settable_to_default", Type::Int64)
                    .with_writable(false)
                    .with_update_unwritable_to_default(true),
            ],
        ),
        t("abTable", &[("a", Type::Int64), ("b", Type::String)]),
        t("bcTable", &[("b", Type::Int64), ("c", Type::String)]),
        t(
            "KeyValueReadTimeIgnored",
            &[("Key", Type::Int64), ("Value", Type::String)],
        ),
        t(
            "AnotherKeyValue",
            &[("Key", Type::Int64), ("value", Type::String)],
        ),
        t(
            "KeyValue2",
            &[("Key", Type::Int64), ("Value2", Type::String)],
        ),
        t(" Value", &[(" Key", Type::Int64), (" Value", Type::String)]),
        t(
            "TableWithDefaultColumn",
            &[
                ("id", Type::Int64),
                ("a", Type::Int64),
                ("default_col", Type::Int64),
            ],
        ),
        SimpleTable::new(
            "CollatedTable",
            vec![
                Column::new("string_ci", Type::String).with_collation(Collation::UndCi),
                Column::new("string_binary", Type::String)
                    .with_collation(Collation::named("binary")),
                Column::new("struct_with_string_ci", struct_ab()).with_collation(
                    Collation::Children(vec![Collation::Unspecified, Collation::UndCi].into()),
                ),
                Column::new("array_with_string_ci", array(Type::String))
                    .with_collation(Collation::Children(vec![Collation::UndCi].into())),
            ],
        ),
        complex_collated_table(),
        t(
            "GeoStructTable1",
            &[("geo", structure(&[("a", Type::Geography)]))],
        ),
        t(
            "GeoStructTable2",
            &[("geo", structure(&[("b", Type::Geography)]))],
        ),
        t(
            "TableWithSingleInt64ArrayCol",
            &[("array_col", array(Type::Int64))],
        ),
        t(
            "SimpleTypes",
            &[
                ("int32", Type::Int32),
                ("int64", Type::Int64),
                ("uint32", Type::Uint32),
                ("uint64", Type::Uint64),
                ("string", Type::String),
                ("bytes", Type::Bytes),
                ("bool", Type::Bool),
                ("float", Type::Float32),
                ("double", Type::Float64),
                ("date", Type::Date),
                ("timestamp_seconds", Type::Timestamp),
                ("timestamp_millis", Type::Timestamp),
                ("timestamp_micros", Type::Timestamp),
                ("timestamp_nanos", Type::Timestamp),
                ("timestamp", Type::Timestamp),
                ("numeric", Type::Numeric),
                ("bignumeric", Type::BigNumeric),
                ("json", Type::Json),
                ("uuid", Type::Uuid),
            ],
        ),
        t(
            "SimpleTypesWithAnonymizationUid",
            &[
                ("int32", Type::Int32),
                ("int64", Type::Int64),
                ("uint32", Type::Uint32),
                ("uint64", Type::Uint64),
                ("string", Type::String),
                ("bytes", Type::Bytes),
                ("bool", Type::Bool),
                ("float", Type::Float32),
                ("double", Type::Float64),
                ("date", Type::Date),
                ("uid", Type::Int64),
                ("numeric", Type::Numeric),
            ],
        )
        .with_anonymization_user_id_column("uid"),
        t(
            "ArrayWithAnonymizationUid",
            &[
                ("int64_array", array(Type::Int64)),
                ("double_array", array(Type::Float64)),
                ("uid", Type::Int64),
            ],
        )
        .with_anonymization_user_id_column("uid"),
        t(
            "T1StringAnonymizationUid",
            &[("uid", Type::String), ("c2", Type::String)],
        )
        .with_anonymization_user_id_column("uid"),
        t(
            "T2StringAnonymizationUid",
            &[("c1", Type::String), ("uid", Type::String)],
        )
        .with_anonymization_user_id_column("uid"),
        t(
            "GeographyTable",
            &[
                ("key", Type::Int64),
                ("text", Type::String),
                ("geo1", Type::Geography),
                ("geo2", Type::Geography),
            ],
        ),
        t("JSONTable", &[("json_col", Type::Json)]),
        t("NumericTypeTable", &[("numeric_col", Type::Numeric)]),
        t(
            "BigNumericTypeTable",
            &[("bignumeric_col", Type::BigNumeric)],
        ),
        t(
            "TwoIntegers",
            &[("key", Type::Int64), ("value", Type::Int64)],
        ),
        t(
            "FourIntegers",
            &[
                ("key1", Type::Int64),
                ("value1", Type::Int64),
                ("key2", Type::Int64),
                ("value2", Type::Int64),
            ],
        ),
        t("NoColumns", &[]),
        t(
            "user_custom_holiday",
            &[
                ("region", Type::String),
                ("holiday_name", Type::String),
                ("primary_date", Type::Date),
            ],
        ),
        t("NameConflictTable", &[("key", Type::Int32)]),
        t(
            "name_conflict_table",
            &[("a", Type::String), ("name_conflict_field", Type::String)],
        ),
        t("user_training_data", &[("data", Type::Int32)]),
        t("ArrayTableOrCatalog", &[("Int32Array", array(Type::Int32))]),
        t(
            "unicode_column_table",
            &[
                ("\u{e5}\u{5b66}", Type::Int64),
                ("o\u{302}", Type::String),
                ("a", structure(&[("1\u{10330}:ao\u{302}", Type::String)])),
            ],
        ),
        t(
            "base_table",
            &[
                ("id", Type::Int64),
                ("embedding", array(Type::Float64)),
                ("string_col", Type::String),
            ],
        ),
        t(
            "base_table_wrong_type",
            &[("id", Type::Int64), ("embedding", array(Type::String))],
        ),
        t(
            "query_table",
            &[
                ("id", Type::Int64),
                ("query_embedding", array(Type::Float64)),
                ("embedding", array(Type::Float64)),
                ("float_embedding", array(Type::Float32)),
                ("string_query_col", Type::String),
            ],
        ),
        t(
            "TimeseriesTable",
            &[
                ("borg_job", Type::String),
                ("borg_task_num", Type::Int64),
                ("ts_col", Type::Timestamp),
                ("gcu", Type::Float64),
                ("requests", Type::Int64),
            ],
        ),
        t(
            "TimeseriesTableWithTimestampColumn",
            &[
                ("borg_job", Type::String),
                ("borg_task_num", Type::Int64),
                ("timestamp", Type::Timestamp),
                ("gcu", Type::Float64),
                ("requests", Type::Int64),
            ],
        ),
        t_pseudo(
            "TimeseriesTableWithTimestampPseudoColumn",
            &[],
            &[("timestamp", Type::Timestamp)],
        ),
        t_pseudo(
            "PassthroughTableWithPseudoColumn",
            &[("b", Type::Int64)],
            &[("_PSEUDO", Type::Int64)],
        ),
        t_pseudo(
            "AnonymousPseudoColumn",
            &[("key", Type::Int32)],
            &[("", Type::String)],
        ),
        t_pseudo(
            "AllPseudoColumns",
            &[],
            &[("Key", Type::Int32), ("Value", Type::String)],
        ),
        t_pseudo(
            "AllPseudoColumnsWithRepeated",
            &[],
            &[
                ("Key", Type::Int32),
                ("Value", Type::String),
                ("RepeatedValue", array(Type::String)),
            ],
        ),
        SimpleTable::new(
            "DuplicateColumns",
            vec![
                Column::new("DuplicateColumn", Type::Int32),
                Column::new("DuplicateColumn", Type::String),
            ],
        ),
        t(
            "KeywordTable",
            &[
                ("current_date", Type::Date),
                ("current_timestamp", Type::Timestamp),
                ("current_timestamp_seconds", Type::Timestamp),
                ("current_timestamp_millis", Type::Timestamp),
                ("current_timestamp_micros", Type::Timestamp),
            ],
        ),
        t(
            "MoreComplexTypes",
            &[
                ("key", Type::Int32),
                ("ArrayOfStruct", array(struct_ab())),
                (
                    "StructOfArrayOfStruct",
                    structure(&[
                        ("x", Type::Int64),
                        ("y", struct_ab()),
                        ("z", array(struct_ab())),
                    ]),
                ),
            ],
        ),
        t(
            "DoublyNestedStructTable",
            &[
                ("key", Type::Int32),
                (
                    "doubly_nested_struct",
                    structure(&[
                        ("e", Type::Int32),
                        ("f", structure(&[("c", Type::Int32), ("d", struct_ab())])),
                    ]),
                ),
            ],
        ),
        t(
            "Person",
            &[
                ("id", Type::Int64),
                ("name", Type::String),
                ("gender", Type::String),
                ("birthday", Type::Date),
                ("email", Type::String),
                ("age", Type::Uint32),
                ("data", Type::Bytes),
            ],
        )
        .with_primary_key(vec![0]),
        t(
            "Account",
            &[
                ("id", Type::Int64),
                ("name", Type::String),
                ("balance", Type::Uint64),
            ],
        )
        .with_primary_key(vec![0]),
        t(
            "PersonOwnAccount",
            &[
                ("personId", Type::Int64),
                ("accountId", Type::Int64),
                ("startDate", Type::Timestamp),
            ],
        )
        .with_primary_key(vec![0, 1]),
        t(
            "Transfer",
            &[
                ("txnId", Type::Int64),
                ("fromAccountId", Type::Int64),
                ("toAccountId", Type::Int64),
                ("time", Type::Timestamp),
                ("amount", Type::Uint64),
            ],
        )
        .with_primary_key(vec![0]),
        t(
            "Syndicate",
            &[
                ("syndicateId", Type::Int64),
                ("syndicateName", Type::String),
                ("syndicateData", array(Type::Int64)),
            ],
        )
        .with_primary_key(vec![0]),
        t(
            "TestTableWithSameColumnName",
            &[
                ("id", Type::Int64),
                ("TestTableWithSameColumnName", Type::String),
            ],
        )
        .with_primary_key(vec![0]),
        t(
            "TestValueTableWithSameColumnName",
            &[
                ("id", Type::Int64),
                ("TestValueTableWithSameColumnName", Type::String),
            ],
        )
        .with_primary_key(vec![0]),
        t("Group", &[("id", Type::Int64), ("group", Type::Int64)]).with_primary_key(vec![0]),
        t(
            "DynamicMultiLabelGraphNode",
            &[
                ("id", Type::Int64),
                ("nodeLabelCol", array(Type::String)),
                ("code", Type::Int64),
                ("nodeJsonProp", Type::Json),
            ],
        )
        .with_primary_key(vec![0]),
        t(
            "DynamicSingleLabelGraphEdge",
            &[
                ("id", Type::Int64),
                ("dst_id", Type::Int64),
                ("edgeLabelCol", Type::String),
                ("category", Type::String),
                ("edgeJsonProp", Type::Json),
            ],
        )
        .with_primary_key(vec![0, 1]),
        t(
            "DynamicGraphNode",
            &[
                ("id", Type::Int64),
                ("nodeLabelCol", Type::String),
                ("code", Type::Int64),
                ("nodeJsonProp", Type::Json),
            ],
        )
        .with_primary_key(vec![0]),
        t(
            "DynamicGraphEdge",
            &[
                ("id", Type::Int64),
                ("dst_id", Type::Int64),
                ("edgeLabelCol", Type::String),
                ("category", Type::String),
                ("edgeJsonProp", Type::Json),
            ],
        )
        .with_primary_key(vec![0, 1]),
    ] {
        catalog = catalog.with_table(table);
    }
    catalog.extend(sample_value_tables());
    catalog.extend(sample_measure_tables());
    catalog.extend(sample_view_schemas());
    catalog = catalog.with_table_valued_function(
        SimpleTableValuedFunction::new(
            ["tvf_one_relation_arg_with_fixed_output"],
            vec![TableValuedFunctionSignature {
                arguments: vec![TableValuedFunctionArgument::any_relation()],
                result: TableValuedFunctionResult::RelationWithSchema(vec![
                    Column::new("column_bool", Type::Bool),
                    Column::new("column_bytes", Type::Bytes),
                ]),
            }],
            TableValuedFunctionOutput::Fixed(vec![
                Column::new("column_bool", Type::Bool),
                Column::new("column_bytes", Type::Bytes),
            ]),
        )
        .with_upper_case_sql_name(),
    );
    catalog = catalog
        .with_table_valued_function(
            SimpleTableValuedFunction::new(
                ["tvf_one_relation_one_model_arg_with_fixed_output"],
                vec![TableValuedFunctionSignature {
                    arguments: vec![
                        TableValuedFunctionArgument::relation_with_schema(
                            vec![
                                Column::new("key", Type::Int64),
                                Column::new("value", Type::String),
                            ],
                            false,
                        )
                        .with_name("table_arg"),
                        TableValuedFunctionArgument::any_model().with_name("model_arg"),
                    ],
                    result: TableValuedFunctionResult::RelationWithSchema(vec![
                        Column::new("double", Type::Float64),
                        Column::new("string", Type::String),
                    ]),
                }],
                TableValuedFunctionOutput::Fixed(vec![
                    Column::new("double", Type::Float64),
                    Column::new("string", Type::String),
                ]),
            )
            .with_upper_case_sql_name(),
        )
        .with_table_valued_function(
            SimpleTableValuedFunction::new(
                ["tvf_one_connection_arg_with_fixed_output"],
                vec![TableValuedFunctionSignature {
                    arguments: vec![TableValuedFunctionArgument::any_connection()],
                    result: TableValuedFunctionResult::RelationWithSchema(vec![Column::new(
                        "string",
                        Type::String,
                    )]),
                }],
                TableValuedFunctionOutput::Fixed(vec![Column::new("string", Type::String)]),
            )
            .with_upper_case_sql_name(),
        )
        .with_table_valued_function(
            SimpleTableValuedFunction::new(
                ["tvf_one_relation_arg_one_descriptor"],
                vec![TableValuedFunctionSignature {
                    arguments: vec![
                        TableValuedFunctionArgument::relation_with_schema(
                            vec![Column::new("int64a", Type::Int64)],
                            true,
                        ),
                        TableValuedFunctionArgument::any_descriptor(),
                    ],
                    result: TableValuedFunctionResult::RelationWithSchema(column_bool_and_bytes()),
                }],
                TableValuedFunctionOutput::Fixed(column_bool_and_bytes()),
            )
            .with_upper_case_sql_name(),
        )
        .with_table_valued_function(
            SimpleTableValuedFunction::new(
                ["tvf_one_relation_arg_one_descriptor_resolved_names"],
                vec![TableValuedFunctionSignature {
                    arguments: vec![
                        TableValuedFunctionArgument::relation_with_schema(
                            vec![Column::new("int64a", Type::Int64)],
                            true,
                        ),
                        TableValuedFunctionArgument::descriptor_resolving_names_from(0),
                    ],
                    result: TableValuedFunctionResult::RelationWithSchema(column_bool_and_bytes()),
                }],
                TableValuedFunctionOutput::Fixed(column_bool_and_bytes()),
            )
            .with_upper_case_sql_name(),
        )
        .with_table_valued_function(
            SimpleTableValuedFunction::new(
                ["tvf_one_descriptor_resolved_names_one_relation_arg"],
                vec![TableValuedFunctionSignature {
                    arguments: vec![
                        TableValuedFunctionArgument::descriptor_resolving_names_from(1),
                        TableValuedFunctionArgument::relation_with_schema(
                            vec![
                                Column::new("int64a", Type::Int64),
                                Column::new("int64b", Type::Int64),
                            ],
                            true,
                        ),
                    ],
                    result: TableValuedFunctionResult::RelationWithSchema(column_bool_and_bytes()),
                }],
                TableValuedFunctionOutput::Fixed(column_bool_and_bytes()),
            )
            .with_upper_case_sql_name(),
        );
    for tvf in forward_input_schema_tvfs()
        .into_iter()
        .chain(forward_input_schema_with_appended_columns_tvfs())
        .chain(fixed_output_schema_tvfs())
        .chain(additional_fixed_output_schema_tvfs())
        .chain(optional_argument_tvfs())
        .chain(sql_defined_tvfs())
    {
        catalog = catalog.with_table_valued_function(tvf);
    }
    for function in sample_functions() {
        catalog = catalog.with_function(function);
    }
    for name in SAMPLE_MODELS {
        catalog = catalog.with_model(SimpleModel::new([*name]));
    }
    for path in SAMPLE_CONNECTIONS {
        catalog = catalog.with_connection(SimpleConnection::new(path.iter().copied()));
    }
    for (name, ty) in sample_types_added_by_name() {
        catalog = catalog.with_type([name], ty);
    }
    let aml = aml_property_graph(&catalog);
    catalog = catalog.with_property_graph(aml);
    for table in endpoint_graph_tables() {
        catalog.add_table(table);
    }
    let multi = aml_multi_property_graph(&catalog);
    let composite = aml_composite_key_property_graph(&catalog);
    SampleCatalog {
        objects: catalog
            .with_property_graph(multi)
            .with_property_graph(composite),
    }
}

fn sample_measure_tables() -> [SimpleTable; 3] {
    let measure_table = |name: &str, columns: &[(&str, Type)], measures: &[(&str, Type)]| {
        SimpleTable::new(
            name,
            columns
                .iter()
                .map(|(column, ty)| Column::new(*column, ty.clone()))
                .chain(measures.iter().map(|(measure, result)| {
                    Column::new(
                        *measure,
                        Type::Measure(Arc::new(MeasureType::new(result.clone()))),
                    )
                    .with_writable(false)
                }))
                .collect(),
        )
    };
    [
        measure_table(
            "MeasureTable_SingleKey",
            &[
                ("key", Type::Int64),
                ("country", Type::String),
                ("quantity", Type::Int64),
                ("price", Type::Int64),
            ],
            &[
                ("measure_count_star", Type::Int64),
                ("measure_count_star_per_key", Type::Int64),
                ("measure_count_distinct_key", Type::Int64),
                ("measure_count_key_per_key", Type::Int64),
                ("measure_sum_quantity", Type::Int64),
                ("measure_sum_price", Type::Int64),
                ("measure_sum_price_times_quantity", Type::Int64),
                ("measure_ratio_price_to_quantity", Type::Float64),
                ("measure_ratio_price_to_quantity_per_key", Type::Float64),
                ("measure_complex_ratio_metric", Type::Float64),
            ],
        ),
        measure_table(
            "MeasureTable_TwoKeys",
            &[
                ("KEY1", Type::Int64),
                ("key2", Type::Int64),
                ("Country", Type::String),
                ("Quantity", Type::Int64),
                ("Price", Type::Int64),
            ],
            &[
                ("measure_count_star", Type::Int64),
                ("measure_count_star_per_key", Type::Int64),
                ("measure_count_key_per_key", Type::Int64),
                ("measure_sum_quantity", Type::Int64),
                ("measure_sum_price", Type::Int64),
                ("measure_sum_price_times_quantity", Type::Int64),
                ("measure_ratio_price_to_quantity", Type::Float64),
                ("measure_ratio_price_to_quantity_per_key", Type::Float64),
            ],
        ),
        measure_table(
            "MeasureTable_DifferentNames",
            &[
                ("key_different_name", Type::Int64),
                ("country_different_name", Type::String),
                ("quantity_different_name", Type::Int64),
                ("price_different_name", Type::Int64),
            ],
            &[("measure_count_star_different_name", Type::Int64)],
        ),
    ]
}

fn sample_view_schemas() -> Vec<SimpleTable> {
    [
        t("TwoIntsView", &[("a", Type::Int64), ("b", Type::Int64)]),
        t(
            "UnprojectedColumnView",
            &[("a", Type::Int64), ("b", Type::Int64)],
        ),
        t("ColumnListView", &[("a", Type::Int64), ("b", Type::Int64)]),
        t("CteView", &[("a", Type::Int64), ("b", Type::Int64)]),
        t(
            "OneStructView",
            &[("ab", structure(&[("a", Type::Int64), ("b", Type::Int64)]))],
        ),
        t("OneScalarView", &[("ab", Type::String)]),
        t("ScanTableView", &[("a", Type::Int64), ("b", Type::Int64)]),
        t("ScanViewView", &[("a", Type::Int64), ("b", Type::String)]),
        t("UnspecifiedRightsView", &[("a", Type::Int64)]),
        t(
            "DefinerRightsView",
            &[("a", Type::Int64), ("b", Type::String), ("c", Type::Bool)],
        ),
    ]
    .into_iter()
    .map(|view| view.with_kind(TableKind::View))
    .collect()
}

fn sample_types_added_by_name() -> Vec<(&'static str, Type)> {
    let key_value = structure(&[("Key", Type::Int64), ("Value", Type::String)]);
    vec![
        ("INT64AliasType", Type::Int64),
        ("NameConflictType", key_value.clone()),
        ("TestStruct", key_value),
    ]
}

fn fixed_output_schema(
    name: &str,
    arguments: Vec<TableValuedFunctionArgument>,
    output_schema: Vec<Column>,
) -> SimpleTableValuedFunction {
    fixed_output_schema_path([name], arguments, output_schema)
}

fn fixed_output_schema_path(
    name_path: impl IntoIterator<Item = impl Into<String>>,
    arguments: Vec<TableValuedFunctionArgument>,
    output_schema: Vec<Column>,
) -> SimpleTableValuedFunction {
    fixed_output_schema_apart_from_its_signature(
        name_path,
        arguments,
        output_schema.clone(),
        output_schema,
    )
}

fn fixed_output_schema_apart_from_its_signature(
    name_path: impl IntoIterator<Item = impl Into<String>>,
    arguments: Vec<TableValuedFunctionArgument>,
    declared_result: Vec<Column>,
    output_schema: Vec<Column>,
) -> SimpleTableValuedFunction {
    SimpleTableValuedFunction::new(
        name_path,
        vec![TableValuedFunctionSignature {
            arguments,
            result: TableValuedFunctionResult::RelationWithSchema(declared_result),
        }],
        TableValuedFunctionOutput::Fixed(output_schema),
    )
    .with_upper_case_sql_name()
}

const TVFS_DECLARING_TABLE_OF_NOTHING_AND_RETURNING_TWO_COLUMNS: &[&str] = &[
    "tvf_deprecation_warning",
    "tvf_two_deprecation_warnings",
    "tvf_two_deprecation_warnings_same_kind",
];

fn column_bool_and_bytes() -> Vec<Column> {
    vec![
        Column::new("column_bool", Type::Bool),
        Column::new("column_bytes", Type::Bytes),
    ]
}

fn column_per_pod_type() -> Vec<Column> {
    [
        ("column_bool", Type::Bool),
        ("column_bytes", Type::Bytes),
        ("column_date", Type::Date),
        ("column_double", Type::Float64),
        ("column_float", Type::Float32),
        ("column_int32", Type::Int32),
        ("column_int64", Type::Int64),
        ("column_string", Type::String),
        ("column_time", Type::Time),
        ("column_uint32", Type::Uint32),
        ("column_uint64", Type::Uint64),
    ]
    .into_iter()
    .map(|(name, ty)| Column::new(name, ty))
    .collect()
}

fn forward_input_schema(
    name: &str,
    arguments: Vec<TableValuedFunctionArgument>,
) -> SimpleTableValuedFunction {
    SimpleTableValuedFunction::new(
        [name],
        vec![TableValuedFunctionSignature {
            arguments,
            result: TableValuedFunctionResult::AnyRelation,
        }],
        TableValuedFunctionOutput::ForwardInput,
    )
    .with_upper_case_sql_name()
}

fn forward_input_schema_tvfs() -> Vec<SimpleTableValuedFunction> {
    vec![
        forward_input_schema(
            "tvf_one_relation_arg_output_schema_is_input_schema",
            vec![TableValuedFunctionArgument::any_relation()],
        ),
        forward_input_schema(
            "tvf_one_relation_arg_output_schema_is_input_schema_plus_int64_arg",
            vec![
                TableValuedFunctionArgument::any_relation(),
                TableValuedFunctionArgument::positional(Type::Int64),
            ],
        ),
        forward_input_schema(
            "tvf_two_relation_args_output_schema_is_input_schema",
            vec![
                TableValuedFunctionArgument::any_relation(),
                TableValuedFunctionArgument::any_relation(),
            ],
        ),
        forward_input_schema(
            "tvf_two_relation_args_second_optional_output_schema_is_input_schema",
            vec![
                TableValuedFunctionArgument::any_relation(),
                TableValuedFunctionArgument::any_relation().optional(None),
            ],
        ),
        forward_input_schema(
            "tvf_optional_unnamed_named",
            vec![
                TableValuedFunctionArgument::any_relation(),
                TableValuedFunctionArgument::positional(Type::Bool),
                TableValuedFunctionArgument::positional(Type::String).optional(None),
                TableValuedFunctionArgument::scalar("o1", Type::String).optional(None),
            ],
        ),
        forward_input_schema(
            "tvf_one_relation_arg_output_schema_is_input_schema_deprecation",
            vec![TableValuedFunctionArgument::any_relation()],
        ),
    ]
}

fn forward_input_schema_with_appended_columns(
    name: &str,
    arguments: Vec<TableValuedFunctionArgument>,
    appended_columns: Vec<Column>,
) -> SimpleTableValuedFunction {
    SimpleTableValuedFunction::new(
        [name],
        vec![TableValuedFunctionSignature {
            arguments,
            result: TableValuedFunctionResult::AnyRelation,
        }],
        TableValuedFunctionOutput::ForwardInputWithAppendedColumns(appended_columns),
    )
    .with_upper_case_sql_name()
}

fn forward_input_schema_with_appended_columns_tvfs() -> Vec<SimpleTableValuedFunction> {
    vec![
        forward_input_schema_with_appended_columns(
            "tvf_append_columns",
            vec![TableValuedFunctionArgument::any_relation()],
            [
                ("append_col_int64", Type::Int64),
                ("append_col_int32", Type::Int32),
                ("append_col_uint32", Type::Uint32),
                ("append_col_uint64", Type::Uint64),
                ("append_col_bytes", Type::Bytes),
                ("append_col_bool", Type::Bool),
                ("append_col_float", Type::Float32),
                ("append_col_double", Type::Float64),
                ("append_col_date", Type::Date),
                ("append_col_timestamp", Type::Timestamp),
                ("append_col_numeric", Type::Numeric),
                ("append_col_bignumeric", Type::BigNumeric),
                ("append_col_json", Type::Json),
                ("append_col_string", Type::String),
                ("append_col_uuid", Type::Uuid),
            ]
            .into_iter()
            .map(|(name, ty)| Column::new(name, ty))
            .collect(),
        ),
        forward_input_schema_with_appended_columns(
            "tvf_append_no_column",
            vec![TableValuedFunctionArgument::any_relation()],
            Vec::new(),
        ),
        forward_input_schema_with_appended_columns(
            "tvf_append_columns_any_relation_arg",
            vec![TableValuedFunctionArgument::any_relation().with_name("any_relation_arg")],
            vec![Column::new("append_col_int32", Type::Int32)],
        ),
    ]
}

fn fixed_output_schema_tvfs() -> Vec<SimpleTableValuedFunction> {
    let overloaded_output = vec![
        Column::new("key", Type::Int64),
        Column::new("value", Type::String),
    ];
    let mut functions = vec![
        SimpleTableValuedFunction::new(
            ["tvf_overload_positional_or_named_args"],
            vec![
                TableValuedFunctionSignature {
                    arguments: vec![
                        TableValuedFunctionArgument::scalar("arg_a", Type::Int64).positional_only(),
                        TableValuedFunctionArgument::scalar("arg_b", Type::Int64).positional_only(),
                    ],
                    result: TableValuedFunctionResult::RelationWithSchema(
                        overloaded_output.clone(),
                    ),
                },
                TableValuedFunctionSignature {
                    arguments: vec![
                        TableValuedFunctionArgument::scalar("arg_c", Type::Int64).named_only(),
                        TableValuedFunctionArgument::scalar("arg_d", Type::Int64).named_only(),
                    ],
                    result: TableValuedFunctionResult::RelationWithSchema(
                        overloaded_output.clone(),
                    ),
                },
            ],
            TableValuedFunctionOutput::Fixed(overloaded_output),
        )
        .with_upper_case_sql_name(),
        fixed_output_schema(
            "tvf_exactly_one_arg_type_arbitrary",
            vec![TableValuedFunctionArgument::any_scalar()],
            column_bool_and_bytes(),
        ),
        fixed_output_schema("tvf_no_args", Vec::new(), column_bool_and_bytes()),
        fixed_output_schema("tvf_empty_output_schema", Vec::new(), Vec::new()),
        fixed_output_schema(
            "tvf_no_args_return_all_pod_types",
            Vec::new(),
            column_per_pod_type(),
        ),
    ];
    for name in TVFS_DECLARING_TABLE_OF_NOTHING_AND_RETURNING_TWO_COLUMNS {
        functions.push(fixed_output_schema_apart_from_its_signature(
            [*name],
            Vec::new(),
            Vec::new(),
            column_bool_and_bytes(),
        ));
    }
    for (spelling, ty) in [
        ("bool", Type::Bool),
        ("bytes", Type::Bytes),
        ("date", Type::Date),
        ("double", Type::Float64),
        ("float", Type::Float32),
        ("int32", Type::Int32),
        ("int64", Type::Int64),
        ("string", Type::String),
        ("time", Type::Time),
        ("uint32", Type::Uint32),
        ("uint64", Type::Uint64),
        ("interval", Type::Interval),
    ] {
        functions.push(fixed_output_schema(
            &format!("tvf_exactly_1_{spelling}_arg"),
            vec![TableValuedFunctionArgument::positional(ty)],
            column_bool_and_bytes(),
        ));
    }
    for count in 2..=9usize {
        functions.push(fixed_output_schema(
            &format!("tvf_exactly_{count}_int64_args"),
            vec![TableValuedFunctionArgument::positional(Type::Int64); count],
            column_bool_and_bytes(),
        ));
    }
    functions
}

fn additional_fixed_output_schema_tvfs() -> Vec<SimpleTableValuedFunction> {
    let output = column_bool_and_bytes;
    let relation = |columns: Vec<Column>, extra_input_columns_allowed: bool| {
        TableValuedFunctionArgument::relation_with_schema(columns, extra_input_columns_allowed)
    };
    let fixed = |name: &str, arguments| fixed_output_schema(name, arguments, output());
    let int64_string = || {
        vec![
            Column::new("int64", Type::Int64),
            Column::new("string", Type::String),
        ]
    };
    let key = || vec![Column::new("key", Type::Int64)];
    let functions = vec![
        fixed_output_schema(
            "tvf_no_arg_returning_fixed_output_with_pseudo_columns",
            Vec::new(),
            vec![
                Column::new("column_bool", Type::Bool),
                Column::new("column_bytes", Type::Bytes),
                Column::pseudo("RowId", Type::Int64),
                Column::pseudo("PartitionName", Type::String),
            ],
        ),
        fixed_output_schema(
            "tvf_two_models_with_fixed_output",
            vec![
                TableValuedFunctionArgument::any_model().with_name("model_1"),
                TableValuedFunctionArgument::any_model().with_name("model_2"),
            ],
            vec![Column::new("label", Type::Float64)],
        ),
        fixed_output_schema(
            "tvf_one_connection_one_string_arg_with_fixed_output",
            vec![
                TableValuedFunctionArgument::any_connection(),
                TableValuedFunctionArgument::positional(Type::String),
            ],
            int64_string(),
        ),
        fixed_output_schema(
            "tvf_two_connections_with_fixed_output",
            vec![
                TableValuedFunctionArgument::any_connection(),
                TableValuedFunctionArgument::any_connection(),
            ],
            vec![
                Column::new("double", Type::Float64),
                Column::new("string", Type::String),
            ],
        ),
        fixed(
            "tvf_two_relation_args",
            vec![
                TableValuedFunctionArgument::any_relation(),
                TableValuedFunctionArgument::any_relation(),
            ],
        ),
        fixed(
            "tvf_one_int64_arg_one_relation_arg",
            vec![
                TableValuedFunctionArgument::positional(Type::Int64),
                TableValuedFunctionArgument::any_relation(),
            ],
        ),
        fixed(
            "tvf_one_relation_arg_one_int64_arg",
            vec![
                TableValuedFunctionArgument::any_relation(),
                TableValuedFunctionArgument::positional(Type::Int64),
            ],
        ),
        fixed(
            "tvf_one_relation_arg_int64_string_input_columns",
            vec![relation(int64_string(), true)],
        ),
        fixed(
            "tvf_one_relation_arg_only_int64_string_input_columns",
            vec![relation(int64_string(), false)],
        ),
        fixed(
            "tvf_one_relation_arg_only_int64_struct_int64_input_columns",
            vec![relation(
                vec![
                    Column::new("int64", Type::Int64),
                    Column::new("struct_int64", structure(&[("x", Type::Int64)])),
                ],
                false,
            )],
        ),
        fixed(
            "tvf_two_relation_args_uint64_string_and_date_string_input_columns",
            vec![
                relation(
                    vec![
                        Column::new("uint64", Type::Uint64),
                        Column::new("string", Type::String),
                    ],
                    true,
                ),
                relation(
                    vec![
                        Column::new("date", Type::Date),
                        Column::new("string", Type::String),
                    ],
                    true,
                ),
            ],
        ),
        fixed(
            "tvf_one_relation_arg_required_input_schema_many_types",
            vec![relation(
                vec![
                    Column::new("bool", Type::Bool),
                    Column::new("bytes", Type::Bytes),
                    Column::new("date", Type::Date),
                    Column::new("double", Type::Float64),
                    Column::new("float", Type::Float32),
                    Column::new("int32", Type::Int32),
                    Column::new("int64", Type::Int64),
                    Column::new("string", Type::String),
                    Column::new("time", Type::Timestamp),
                    Column::new("uint32", Type::Uint32),
                    Column::new("uint64", Type::Uint64),
                ],
                true,
            )],
        ),
        fixed(
            "tvf_one_relation_arg_one_date_input_column",
            vec![relation(vec![Column::new("mydate", Type::Date)], true)],
        ),
        fixed(
            "tvf_one_relation_arg_three_int64_input_columns",
            vec![relation(
                vec![
                    Column::new("int64a", Type::Int64),
                    Column::new("int64b", Type::Int64),
                    Column::new("int64c", Type::Int64),
                ],
                true,
            )],
        ),
        fixed(
            "tvf_key_input_column_extra_input_columns_allowed",
            vec![relation(key(), true)],
        ),
        fixed(
            "tvf_key_input_column_extra_input_columns_banned",
            vec![relation(key(), false)],
        ),
        fixed(
            "tvf_filename_input_column_extra_input_columns_allowed",
            vec![relation(vec![Column::new("Filename", Type::String)], true)],
        ),
        fixed(
            "tvf_uint64_input_column_named_uint32",
            vec![relation(vec![Column::new("uint32", Type::Uint64)], true)],
        ),
        fixed(
            "tvf_key_filename_input_columns",
            vec![relation(
                vec![
                    Column::new("Key", Type::Int64),
                    Column::new("Filename", Type::String),
                ],
                true,
            )],
        ),
        fixed(
            "tvf_named_required_scalar_args",
            vec![
                TableValuedFunctionArgument::scalar("format_string", Type::String),
                TableValuedFunctionArgument::scalar("date_string", Type::String),
            ],
        ),
        fixed(
            "tvf_named_required_any_relation_arg",
            vec![TableValuedFunctionArgument::any_relation().with_name("any_relation_arg")],
        ),
        fixed(
            "tvf_named_required_schema_relation_arg",
            vec![relation(output(), false).with_name("schema_relation_arg")],
        ),
        fixed(
            "tvf_named_scalar_and_relation_args",
            vec![
                TableValuedFunctionArgument::scalar("format_string", Type::String),
                relation(output(), false).with_name("schema_relation_arg"),
            ],
        ),
        fixed(
            "tvf_two_relations_arg_two_descriptors_resolved_names",
            vec![
                relation(vec![Column::new("int64a", Type::Int64)], true),
                relation(vec![Column::new("int64b", Type::Int64)], true),
                TableValuedFunctionArgument::descriptor_resolving_names_from(0),
                TableValuedFunctionArgument::descriptor_resolving_names_from(1),
            ],
        ),
        fixed(
            "tvf_one_descriptor_resolved_names_one_relation_arg_ambiguous_naming",
            vec![
                TableValuedFunctionArgument::descriptor_resolving_names_from(1),
                relation(
                    vec![
                        Column::new("int64a", Type::Int64),
                        Column::new("int64b", Type::Int64),
                    ],
                    true,
                ),
            ],
        ),
        fixed(
            "tvf_one_descriptor_resolved_names_one_relation_arg_one_descriptor_arg",
            vec![
                TableValuedFunctionArgument::descriptor_resolving_names_from(1),
                relation(vec![Column::new("int64a", Type::Int64)], true),
                TableValuedFunctionArgument::any_descriptor(),
            ],
        ),
        fixed_output_schema_path(
            ["nested_catalog", "nested_tvf_one"],
            vec![relation(key(), true)],
            key(),
        ),
        fixed_output_schema_path(
            ["nested_catalog", "nested_nested_catalog", "nested_tvf_two"],
            vec![relation(key(), true)],
            key(),
        ),
    ];
    functions
}

fn optional_argument_tvfs() -> Vec<SimpleTableValuedFunction> {
    let any_scalar = || TableValuedFunctionArgument::any_scalar().optional(None);
    let any_table = || TableValuedFunctionArgument::any_relation().optional(None);
    let any_model = || TableValuedFunctionArgument::any_model().optional(None);
    let named_table = |name| any_table().with_name(name);
    let default_string = || {
        TableValuedFunctionArgument::scalar("foobar", Type::String)
            .optional(Some(bigquerysql::resolved::Value::String("default".into())))
    };
    [
        (
            "tvf_named_optional_scalar_args",
            vec![
                TableValuedFunctionArgument::scalar("format_string", Type::String).optional(None),
                TableValuedFunctionArgument::scalar("date_string", Type::String).optional(None),
            ],
        ),
        (
            "tvf_named_optional_any_relation_arg",
            vec![named_table("any_relation_arg")],
        ),
        (
            "tvf_named_optional_any_relation_arg_optional_scalar_arg",
            vec![
                named_table("any_relation_arg"),
                TableValuedFunctionArgument::scalar("format_string", Type::String).optional(None),
            ],
        ),
        (
            "tvf_model_optional_scalar_named_table",
            vec![
                TableValuedFunctionArgument::any_model(),
                any_scalar(),
                named_table("foobar"),
            ],
        ),
        (
            "tvf_optional_scalars_named_table",
            vec![any_scalar(), any_scalar(), named_table("foobar")],
        ),
        (
            "tvf_table_optional_scalar_named_table",
            vec![
                TableValuedFunctionArgument::any_relation(),
                any_scalar(),
                named_table("foobar"),
            ],
        ),
        (
            "tvf_optional_table_optional_scalar_named_table",
            vec![any_table(), any_scalar(), named_table("foobar")],
        ),
        (
            "tvf_scalar_optional_model_named_table",
            vec![
                TableValuedFunctionArgument::any_scalar(),
                any_model(),
                named_table("foobar"),
            ],
        ),
        (
            "tvf_optional_scalar_optional_model_named_table",
            vec![any_scalar(), any_model(), named_table("foobar")],
        ),
        (
            "tvf_optional_scalar_named_tables",
            vec![any_scalar(), named_table("foobar"), named_table("barfoo")],
        ),
        (
            "tvf_optional_scalar_named_model_named_table",
            vec![
                any_scalar(),
                any_model().with_name("foobar"),
                named_table("barfoo"),
            ],
        ),
        (
            "tvf_required_named_optional_required_tables",
            vec![
                TableValuedFunctionArgument::any_relation(),
                TableValuedFunctionArgument::any_relation().with_name("table2"),
                named_table("table3"),
                named_table("table4").named_only(),
            ],
        ),
        (
            "tvf_model_optional_string_optional_table",
            vec![
                TableValuedFunctionArgument::any_model(),
                TableValuedFunctionArgument::positional(Type::String).optional(None),
                any_table(),
            ],
        ),
        (
            "tvf_model_optional_table_named_string_default",
            vec![
                TableValuedFunctionArgument::any_model(),
                any_table(),
                default_string(),
            ],
        ),
        (
            "tvf_optional_table_default_mandatory_string",
            vec![any_table(), default_string().named_only()],
        ),
        (
            "tvf_two_named_only_tables",
            vec![
                named_table("table1").named_only(),
                named_table("table2").named_only(),
            ],
        ),
    ]
    .into_iter()
    .map(|(name, arguments)| fixed_output_schema(name, arguments, column_bool_and_bytes()))
    .collect()
}

fn sql_defined_tvfs() -> Vec<SimpleTableValuedFunction> {
    let a_and_b_int64 = || vec![Column::new("a", Type::Int64), Column::new("b", Type::Int64)];
    let ab = || {
        vec![
            Column::new("a", Type::Int64),
            Column::new("b", Type::String),
        ]
    };
    let ab_table_arg =
        |name: &str| TableValuedFunctionArgument::relation_with_schema(ab(), true).with_name(name);
    let one_int64_arg = |name: &str| vec![TableValuedFunctionArgument::scalar(name, Type::Int64)];
    let result_int64 = || vec![Column::new("result", Type::Int64)];
    vec![
        fixed_output_schema("NullarySelectWithUserId", Vec::new(), a_and_b_int64()),
        fixed_output_schema("NullarySelect", Vec::new(), a_and_b_int64()),
        fixed_output_schema("NullarySelectUnion", Vec::new(), a_and_b_int64()),
        fixed_output_schema("NullarySelectCTE", Vec::new(), a_and_b_int64()),
        fixed_output_schema("NullarySelectFromTvf", Vec::new(), a_and_b_int64()),
        fixed_output_schema(
            "NullarySelectCallingScalarUDF",
            Vec::new(),
            vec![Column::new("pi", Type::Float64)],
        ),
        fixed_output_schema(
            "NullarySelectCallingLambdaArgFunction",
            Vec::new(),
            vec![Column::new("arr", array(Type::Int64))],
        ),
        fixed_output_schema(
            "UnaryScalarArg",
            one_int64_arg("arg0"),
            vec![Column::new("arg0", Type::Int64)],
        ),
        fixed_output_schema(
            "UnaryScalarArgMultipleReferences",
            one_int64_arg("arg0"),
            vec![
                Column::new("ret0", Type::Int64),
                Column::new("ret1", Type::Int64),
            ],
        ),
        fixed_output_schema(
            "BinaryScalarArg",
            vec![
                TableValuedFunctionArgument::scalar("arg0", Type::Int64),
                TableValuedFunctionArgument::scalar("arg1", Type::Int64),
            ],
            vec![
                Column::new("arg0", Type::Int64),
                Column::new("arg1", Type::Int64),
                Column::new("ret2", Type::Int64),
            ],
        ),
        fixed_output_schema(
            "UnaryScalarArgSubqueryReference",
            one_int64_arg("arg0"),
            vec![Column::new("ret0", Type::Int64)],
        ),
        fixed_output_schema(
            "UnaryScalarArgSubqueryWithReference",
            one_int64_arg("arg0"),
            vec![Column::new("ret0", Type::Int64)],
        ),
        fixed_output_schema(
            "ScalarParamUsedAsTVFArgument",
            one_int64_arg("arg0"),
            vec![Column::new("arg0", Type::Int64)],
        ),
        fixed_output_schema("TvfMultiAggNullary", Vec::new(), result_int64()),
        fixed_output_schema(
            "no_arg_tvf_containing_filter_returns_one",
            Vec::new(),
            result_int64(),
        ),
        fixed_output_schema(
            "DefinerRightsTvf",
            one_int64_arg("a"),
            vec![
                Column::new("Key", Type::Int64),
                Column::new("Value", Type::String),
            ],
        ),
        fixed_output_schema(
            "ScalarArgsOfCollatableTypes",
            vec![
                TableValuedFunctionArgument::scalar("arg0", Type::String),
                TableValuedFunctionArgument::scalar("arg1", array(Type::String)),
                TableValuedFunctionArgument::scalar(
                    "arg2",
                    anonymous_structure(&[Type::String, Type::Int64]),
                ),
            ],
            vec![
                Column::new("arg0", Type::String),
                Column::new("arg1", array(Type::String)),
                Column::new("arg2", anonymous_structure(&[Type::String, Type::Int64])),
            ],
        ),
        fixed_output_schema(
            "ScalarArgWithCollatedOutputCols",
            vec![TableValuedFunctionArgument::scalar("arg0", Type::String)],
            collated_output_columns(),
        ),
        fixed_output_schema(
            "UnaryTableArg",
            vec![
                TableValuedFunctionArgument::relation_with_schema(
                    vec![Column::new("a", Type::Int64)],
                    true,
                )
                .with_name("arg0"),
            ],
            vec![Column::new("a", Type::Int64)],
        ),
        fixed_output_schema(
            "UnaryTableArgColumnsUnused",
            vec![
                TableValuedFunctionArgument::relation_with_schema(
                    vec![
                        Column::new("key", Type::Int64),
                        Column::new("value", Type::Int64),
                    ],
                    true,
                )
                .with_name("arg0"),
            ],
            result_int64(),
        ),
        fixed_output_schema("UnaryAbTableArg", vec![ab_table_arg("arg0")], ab()),
        fixed_output_schema(
            "UnaryAbTableArgSelfJoin",
            vec![ab_table_arg("arg0")],
            [ab(), ab()].concat(),
        ),
        fixed_output_schema(
            "UnaryAbTableArgScannedInCTE",
            vec![ab_table_arg("arg0")],
            ab(),
        ),
        fixed_output_schema(
            "BinaryTableArg",
            vec![
                ab_table_arg("arg0"),
                TableValuedFunctionArgument::relation_with_schema(
                    vec![
                        Column::new("c", Type::Int64),
                        Column::new("d", Type::String),
                    ],
                    true,
                )
                .with_name("arg1"),
            ],
            vec![
                Column::new("a", Type::Int64),
                Column::new("b", Type::String),
                Column::new("c", Type::Int64),
                Column::new("d", Type::String),
            ],
        ),
        fixed_output_schema(
            "BinaryAbTableArg",
            vec![ab_table_arg("arg0"), ab_table_arg("arg1")],
            [ab(), ab()].concat(),
        ),
        fixed_output_schema(
            "UnaryAbTableArgWithScalarArgs",
            vec![
                TableValuedFunctionArgument::scalar("x", Type::Int64),
                ab_table_arg("arg0"),
                TableValuedFunctionArgument::scalar("y", Type::String),
            ],
            ab(),
        ),
        fixed_output_schema(
            "TableArgWithCollatedOutputCols",
            vec![
                TableValuedFunctionArgument::relation_with_schema(
                    vec![Column::new("a", Type::String)],
                    true,
                )
                .with_name("arg0"),
            ],
            collated_output_columns(),
        ),
        fixed_output_schema(
            "JoinsTableArgToScannedTable",
            vec![
                TableValuedFunctionArgument::relation_with_schema(
                    vec![
                        Column::new("key", Type::Int64),
                        Column::new("value", Type::Int64),
                    ],
                    true,
                )
                .with_name("arg_table"),
                TableValuedFunctionArgument::scalar("arg_scalar", Type::String),
            ],
            vec![
                Column::new("c", Type::String),
                Column::new("key", Type::Int64),
                Column::new("value", Type::Int64),
            ],
        ),
        fixed_output_schema(
            "TvfMultiAggReferencesScannedTable",
            vec![
                TableValuedFunctionArgument::relation_with_schema(
                    vec![
                        Column::new("key", Type::Int64),
                        Column::new("value", Type::Int64),
                    ],
                    true,
                )
                .with_name("arg_table"),
                TableValuedFunctionArgument::scalar("arg_scalar", Type::Int64),
            ],
            vec![Column::new("result", Type::Float64)],
        ),
        fixed_output_schema(
            "TvfMultiAggScalarArgGroupingConst",
            vec![
                TableValuedFunctionArgument::relation_with_schema(
                    vec![
                        Column::new("key", Type::Int64),
                        Column::new("value", Type::Int64),
                    ],
                    true,
                )
                .with_name("arg_table"),
                TableValuedFunctionArgument::scalar("arg_scalar", Type::Int64),
            ],
            result_int64(),
        ),
        fixed_output_schema(
            "tvf_named_struct_args",
            vec![
                TableValuedFunctionArgument::scalar(
                    "struct_arg1",
                    structure(&[
                        ("field1", array(Type::String)),
                        ("field2", array(Type::String)),
                    ]),
                ),
                TableValuedFunctionArgument::scalar(
                    "struct_arg2",
                    structure(&[
                        ("field1", array(Type::String)),
                        ("field2", array(Type::String)),
                        ("field3", array(Type::String)),
                    ]),
                ),
            ],
            column_bool_and_bytes(),
        ),
        fixed_output_schema(
            "UnaryTableArgAggregatedWithOrderBy",
            vec![
                TableValuedFunctionArgument::relation_with_schema(
                    vec![Column::new("a", Type::Int64)],
                    true,
                )
                .with_name("arg0"),
            ],
            vec![Column::new("arr", array(Type::Int64))],
        ),
    ]
}

fn collated_output_columns() -> Vec<Column> {
    vec![
        Column::new("col_ci", Type::String).with_collation(Collation::UndCi),
        Column::new("col_array_ci", array(Type::String))
            .with_collation(Collation::Children(vec![Collation::UndCi].into())),
        Column::new(
            "col_struct_ci",
            anonymous_structure(&[array(Type::String), Type::Int64]),
        )
        .with_collation(Collation::Children(
            vec![
                Collation::Children(vec![Collation::UndCi].into()),
                Collation::Unspecified,
            ]
            .into(),
        )),
    ]
}

const SAMPLE_FUNCTIONS_GROUP: &str = "sample_functions";

#[derive(Debug)]
pub struct SampleFunction {
    name_path: Vec<String>,
    group: &'static str,
    kind: FunctionKind,
    signatures: Vec<UserDefinedFunctionSignature>,
    volatile: bool,
    sql_parameter_names: Option<&'static [&'static str]>,
    options: Option<CatalogFunctionOptions>,
}

impl SampleFunction {
    pub fn group(&self) -> &'static str {
        self.group
    }
}

impl UserDefinedFunction for SampleFunction {
    fn name_options(&self) -> Option<bigquerysql::catalog::UserDefinedFunctionNameOptions<'_>> {
        Some(bigquerysql::catalog::UserDefinedFunctionNameOptions {
            group: self.group,
            uses_upper_case_sql_name: self.group == SAMPLE_FUNCTIONS_GROUP,
            sql_name_includes_group: true,
        })
    }

    fn catalog_function_options(&self) -> Option<CatalogFunctionOptions> {
        self.options
    }

    fn is_sql_function(&self) -> bool {
        self.sql_parameter_names.is_some()
    }

    fn sql_parameter_name(&self, index: usize) -> Option<&str> {
        self.sql_parameter_names?.get(index).copied()
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn name_path(&self) -> &[String] {
        &self.name_path
    }

    fn kind(&self) -> FunctionKind {
        self.kind
    }

    fn signatures(&self) -> &[UserDefinedFunctionSignature] {
        &self.signatures
    }

    fn is_volatile(&self) -> bool {
        self.volatile
    }
}

fn required(ty: Type) -> UserDefinedArgumentInfo {
    declared(UserDefinedArgumentType::Concrete(ty))
}

fn declared(ty: UserDefinedArgumentType) -> UserDefinedArgumentInfo {
    UserDefinedArgumentInfo {
        name: None,
        ty,
        cardinality: ArgumentCardinality::Required,
        is_not_aggregate: false,
    }
}

fn named(name: &str, ty: Type) -> UserDefinedArgumentInfo {
    UserDefinedArgumentInfo {
        name: Some(name.to_string()),
        ..required(ty)
    }
}

fn signature(
    arguments: impl IntoIterator<Item = UserDefinedArgumentInfo>,
    result_type: Type,
) -> UserDefinedFunctionSignature {
    UserDefinedFunctionSignature {
        arguments: arguments.into_iter().collect(),
        result_type,
    }
}

fn sample_function(
    name: &str,
    group: &'static str,
    kind: FunctionKind,
    signatures: Vec<UserDefinedFunctionSignature>,
) -> SampleFunction {
    SampleFunction {
        name_path: vec![name.to_string()],
        group,
        kind,
        signatures,
        volatile: false,
        sql_parameter_names: None,
        options: None,
    }
}

fn scalar_function(name: &str, overloads: &[(Type, Type)]) -> SampleFunction {
    sample_function(
        name,
        SAMPLE_FUNCTIONS_GROUP,
        FunctionKind::Scalar,
        overloads
            .iter()
            .map(|(argument, result)| signature([required(argument.clone())], result.clone()))
            .collect(),
    )
}

fn sample_functions() -> Vec<SampleFunction> {
    let mut functions: Vec<SampleFunction> = [
        ("bool", Type::Bool),
        ("int32", Type::Int32),
        ("int64", Type::Int64),
        ("uint32", Type::Uint32),
        ("uint64", Type::Uint64),
        ("float", Type::Float32),
        ("double", Type::Float64),
        ("date", Type::Date),
        ("timestamp", Type::Timestamp),
        ("string", Type::String),
        ("bytes", Type::Bytes),
    ]
    .into_iter()
    .map(|(spelling, ty)| scalar_function(&format!("fn_on_{spelling}"), &[(ty, Type::Bool)]))
    .collect();
    functions.push(scalar_function(
        "fn_overloaded_bytes_and_string",
        &[(Type::String, Type::String), (Type::Bytes, Type::Bytes)],
    ));
    for (spelling, ty) in [
        ("date", Type::Date),
        ("timestamp", Type::Timestamp),
        ("time", Type::Time),
        ("datetime", Type::Datetime),
    ] {
        functions.push(scalar_function(
            &format!("fn_overloaded_bytes_and_{spelling}"),
            &[(Type::Bytes, Type::Bool), (ty, Type::Bool)],
        ));
    }
    functions.push(scalar_function(
        "fn_on_int32_array_returns_int32",
        &[(array(Type::Int32), Type::Int32)],
    ));
    functions.push(scalar_function(
        "fn_on_int64_array_returns_int64",
        &[(array(Type::Int64), Type::Int64)],
    ));
    functions.push(scalar_function(
        "fn_on_struct_int32_string",
        &[(struct_ab(), Type::Bool)],
    ));
    functions.push(scalar_function(
        "fn_on_struct_int32_date",
        &[(
            structure(&[("a", Type::Int32), ("b", Type::Date)]),
            Type::Bool,
        )],
    ));
    functions.push(scalar_function(
        "fn_on_struct_int64_string",
        &[(
            structure(&[("a", Type::Int64), ("b", Type::String)]),
            Type::Bool,
        )],
    ));
    functions.extend(concrete_sql_functions());
    functions.extend(concrete_aggregate_functions());
    functions.extend(windowed_functions());
    functions.push(SampleFunction {
        volatile: true,
        ..sample_function(
            "volatile_function",
            SAMPLE_FUNCTIONS_GROUP,
            FunctionKind::Scalar,
            vec![signature([required(Type::Int64)], Type::Int64)],
        )
    });
    functions
}

fn windowed_functions() -> Vec<SampleFunction> {
    let signatures = || {
        vec![
            signature([], Type::Int64),
            signature([declared(UserDefinedArgumentType::Any1)], Type::Int64),
            signature(
                [required(Type::Int64), named("weight", Type::String)],
                Type::Int64,
            ),
        ]
    };
    let windowed =
        |name, kind, ordering, framing, null_handling, order_by_and_limit| SampleFunction {
            options: Some(CatalogFunctionOptions {
                window: Some(WindowSupport {
                    ordering,
                    framing,
                    null_handling,
                }),
                order_by_and_limit,
            }),
            ..sample_function(name, SAMPLE_FUNCTIONS_GROUP, kind, signatures())
        };
    vec![
        windowed(
            "afn_order",
            FunctionKind::Analytic,
            WindowOrdering::Required,
            false,
            false,
            false,
        ),
        windowed(
            "afn_no_order_no_frame",
            FunctionKind::Analytic,
            WindowOrdering::Unsupported,
            false,
            false,
            false,
        ),
        windowed(
            "afn_agg",
            FunctionKind::Aggregate,
            WindowOrdering::Optional,
            true,
            false,
            false,
        ),
        windowed(
            "afn_null_handling",
            FunctionKind::Aggregate,
            WindowOrdering::Optional,
            false,
            true,
            true,
        ),
    ]
}

const LAZY_RESOLUTION_FUNCTION_GROUP: &str = "Lazy_resolution_function";

fn concrete_sql_functions() -> Vec<SampleFunction> {
    let group = LAZY_RESOLUTION_FUNCTION_GROUP;
    let scalar = |name, arguments: Vec<UserDefinedArgumentInfo>, result| {
        sample_function(
            name,
            group,
            FunctionKind::Scalar,
            vec![signature(arguments, result)],
        )
    };
    vec![
        scalar("NullaryPi", vec![], Type::Float64),
        scalar("NullaryWithSubquery", vec![], Type::Bool),
        scalar("NullaryWithCommonTableExpression", vec![], Type::Bool),
        scalar("NullaryWithLambda", vec![], Type::Bool),
        scalar(
            "NullaryWithSqlFunctionCallPreInlined",
            vec![],
            Type::Float64,
        ),
        scalar(
            "NullaryWithSqlFunctionCallNotPreInlined",
            vec![],
            Type::Float64,
        ),
        scalar("UnaryIncrement", vec![named("a", Type::Int64)], Type::Int64),
        scalar(
            "GroupingConstantFromUnnest",
            vec![
                named("arr", array(Type::Int64)),
                named("int64_arg", Type::Int64),
            ],
            Type::Int64,
        ),
        scalar(
            "GroupingConstantFromArg",
            vec![
                named("arr", array(Type::Int64)),
                named("int64_arg", Type::Int64),
            ],
            Type::Int64,
        ),
        scalar("NullaryWithMultilevelAgg", vec![], Type::Int64),
        scalar("NestedNullaryWithMultilevelAgg", vec![], Type::Int64),
        scalar("NullaryUdfContainingFilterReturnsZero", vec![], Type::Int64),
        scalar(
            "UnaryIncrementRefArg",
            vec![required(Type::Int64)],
            Type::Int64,
        ),
        scalar(
            "FloorDiv",
            vec![named("n", Type::Int64), named("d", Type::Int64)],
            Type::Int64,
        ),
        scalar("IgnoresArg", vec![named("a", Type::Int64)], Type::Int64),
        scalar(
            "ReferencesArgsInsideSubquery",
            vec![named("a", Type::Int64), named("b", Type::Int64)],
            Type::Int64,
        ),
        scalar(
            "ReferencesArgInsideCte",
            vec![named("a", Type::Int64)],
            Type::Int64,
        ),
        scalar(
            "ReferencesArgOutsideCte",
            vec![named("a", Type::Int64)],
            Type::Int64,
        ),
        scalar(
            "ReferencesArgInsideLambda",
            vec![named("a", Type::Int64)],
            array(Type::Bool),
        ),
        scalar(
            "ReferencesArgsInsideLateralJoin",
            vec![named("a", Type::Int64), named("b", Type::Int64)],
            Type::Int64,
        ),
        scalar("scalar_function_definer_rights", vec![], Type::Int64),
        sample_function(
            "fn_named_args",
            SAMPLE_FUNCTIONS_GROUP,
            FunctionKind::Scalar,
            vec![signature(
                [
                    named("format_string", Type::String),
                    named("date_string", Type::String),
                ],
                Type::Bool,
            )],
        ),
        sample_function(
            "fn_named_args_two_signatures",
            SAMPLE_FUNCTIONS_GROUP,
            FunctionKind::Scalar,
            vec![
                signature(
                    [
                        named("format_string", Type::String),
                        named("date_string", Type::String),
                    ],
                    Type::Bool,
                ),
                signature(
                    [
                        named("date_string", Type::String),
                        named("format_string", Type::String),
                    ],
                    Type::Bool,
                ),
            ],
        ),
        sample_function(
            "fn_three_named_args_two_signatures",
            SAMPLE_FUNCTIONS_GROUP,
            FunctionKind::Scalar,
            ["format_string", "date_string"]
                .into_iter()
                .map(|last_name| {
                    signature(
                        [
                            required(Type::String),
                            required(Type::String),
                            named(last_name, Type::String),
                        ],
                        Type::Bool,
                    )
                })
                .collect(),
        ),
        sample_function(
            "fn_named_struct_args",
            SAMPLE_FUNCTIONS_GROUP,
            FunctionKind::Scalar,
            vec![signature(
                [
                    named(
                        "struct_arg1",
                        structure(&[
                            ("field1", array(Type::String)),
                            ("field2", array(Type::String)),
                        ]),
                    ),
                    named(
                        "struct_arg2",
                        structure(&[
                            ("field1", array(Type::String)),
                            ("field2", array(Type::String)),
                            ("field3", array(Type::String)),
                        ]),
                    ),
                ],
                array(Type::String),
            )],
        ),
        sample_function(
            "safe_supported_function",
            SAMPLE_FUNCTIONS_GROUP,
            FunctionKind::Scalar,
            vec![signature([], Type::Int64)],
        ),
        sample_function(
            "safe_unsupported_function",
            SAMPLE_FUNCTIONS_GROUP,
            FunctionKind::Scalar,
            vec![signature([], Type::Int64)],
        ),
    ]
}

fn concrete_aggregate_functions() -> Vec<SampleFunction> {
    let aggregate = |name, arguments: Vec<UserDefinedArgumentInfo>, result, parameter_names| {
        let mut function = sample_function(
            name,
            LAZY_RESOLUTION_FUNCTION_GROUP,
            FunctionKind::Aggregate,
            vec![signature(arguments, result)],
        );
        function.sql_parameter_names = Some(parameter_names);
        function
    };
    vec![
        sample_function(
            "sort_count",
            SAMPLE_FUNCTIONS_GROUP,
            FunctionKind::Aggregate,
            vec![signature([], Type::Int64)],
        ),
        sample_function(
            "fn_agg_string_string_collation",
            SAMPLE_FUNCTIONS_GROUP,
            FunctionKind::Aggregate,
            vec![signature(
                [required(Type::String), required(Type::String)],
                Type::Int64,
            )],
        ),
        aggregate(
            "SumOfAggregateArgs",
            vec![named("agg_arg", Type::Int64)],
            Type::Int64,
            &["agg_arg"],
        ),
        aggregate(
            "UdaWithHavingMax",
            vec![
                named("agg_arg", Type::String),
                named("another_agg_arg", Type::Int64),
            ],
            array(Type::String),
            &["agg_arg", "another_agg_arg"],
        ),
        aggregate(
            "UdaWithMultilevelAggMultiArg",
            vec![
                named("arg1", Type::Int64),
                named("arg2", Type::Int64),
                named("arg3", Type::String),
                named("arg4", Type::Bytes),
            ],
            Type::Float64,
            &["arg1", "arg2", "arg3", "arg4"],
        ),
        aggregate(
            "UdaWithWhereFilterModifier",
            vec![named("arg1", Type::Int64), named("arg2", Type::Int64)],
            Type::Int64,
            &["arg1", "arg2"],
        ),
    ]
}

fn declaration(name: &str, ty: Type) -> Arc<InstalledGraphPropertyDeclaration> {
    Arc::new(InstalledGraphPropertyDeclaration::new(name, ty))
}

fn label(
    name: &str,
    properties: &[&Arc<InstalledGraphPropertyDeclaration>],
) -> Arc<InstalledGraphElementLabel> {
    Arc::new(InstalledGraphElementLabel::new(
        name,
        properties.iter().map(|p| Arc::clone(p)).collect(),
    ))
}

fn element(
    input: &Arc<dyn Table>,
    key_columns: Vec<usize>,
    labels: &[&Arc<InstalledGraphElementLabel>],
    definitions: &[(&Arc<InstalledGraphPropertyDeclaration>, usize)],
) -> InstalledGraphElementTable {
    graph_element("aml", input.name(), input, key_columns, labels, definitions)
}

fn graph_element(
    graph: &str,
    name: &str,
    input: &Arc<dyn Table>,
    key_columns: Vec<usize>,
    labels: &[&Arc<InstalledGraphElementLabel>],
    definitions: &[(&Arc<InstalledGraphPropertyDeclaration>, usize)],
) -> InstalledGraphElementTable {
    InstalledGraphElementTable::new(
        name,
        [graph],
        Arc::clone(input),
        key_columns,
        labels.iter().map(|l| Arc::clone(l)).collect(),
        definitions
            .iter()
            .map(|(declaration, column)| {
                InstalledGraphPropertyDefinition::from_input_column(
                    Arc::clone(declaration),
                    *column,
                )
            })
            .collect(),
    )
}

fn endpoint_graph_tables() -> [SimpleTable; 4] {
    [
        t(
            "Entity",
            &[
                ("id", Type::Int64),
                ("namespace", Type::Int64),
                ("version", Type::Int64),
                ("value", Type::String),
            ],
        )
        .with_primary_key(vec![0, 1, 2]),
        t(
            "Relation",
            &[
                ("source_entity_id", Type::Int64),
                ("dest_entity_id", Type::Int64),
                ("namespace", Type::Int64),
                ("type", Type::Int64),
                ("value", Type::String),
            ],
        )
        .with_primary_key(vec![0, 1, 2, 3]),
        t(
            "CompositeKeyEntity",
            &[
                ("key_int", Type::Int64),
                ("key_string", Type::String),
                ("value", Type::String),
            ],
        )
        .with_primary_key(vec![0, 1]),
        t(
            "CompositeKeyRelation",
            &[
                ("source_entity_key_int", Type::Int64),
                ("dest_entity_key_int", Type::Int64),
                ("entity_key_string", Type::String),
                ("value", Type::String),
            ],
        )
        .with_primary_key(vec![0, 1, 2]),
    ]
}

fn aml_multi_property_graph(catalog: &SimpleCatalog) -> SimplePropertyGraph {
    let entity = Catalog::find_table(catalog, &["Entity"]).expect("the graph's input table");
    let relation = Catalog::find_table(catalog, &["Relation"]).expect("the graph's input table");
    let value = declaration("value", Type::String);
    let entity_label = label("Entity", &[&value]);
    let relation_label = label("RelatesTo", &[&value]);
    let node = Arc::new(GraphNodeTable::new(graph_element(
        "aml_multi",
        "Entity",
        &entity,
        vec![0, 2],
        &[&entity_label],
        &[(&value, 3)],
    )));
    let edge = Arc::new(GraphEdgeTable::new(
        graph_element(
            "aml_multi",
            "Relation",
            &relation,
            vec![0, 1, 3],
            &[&relation_label],
            &[(&value, 4)],
        ),
        InstalledGraphNodeTableReference::new(Arc::clone(&node), vec![0, 2], vec![0, 1]),
        InstalledGraphNodeTableReference::new(Arc::clone(&node), vec![1, 2], vec![0, 1]),
    ));
    SimplePropertyGraph::with_schema(
        ["aml_multi"],
        vec![value],
        vec![entity_label, relation_label],
        vec![node],
        vec![edge],
    )
}

fn aml_composite_key_property_graph(catalog: &SimpleCatalog) -> SimplePropertyGraph {
    let entity =
        Catalog::find_table(catalog, &["CompositeKeyEntity"]).expect("the graph's input table");
    let relation =
        Catalog::find_table(catalog, &["CompositeKeyRelation"]).expect("the graph's input table");
    let value = declaration("value", Type::String);
    let entity_label = label("Entity", &[&value]);
    let relation_label = label("RelatesTo", &[&value]);
    let value_label = label("RelatesByValue", &[]);
    let node = Arc::new(GraphNodeTable::new(graph_element(
        "aml_composite_key",
        "CompositeKeyEntity",
        &entity,
        vec![0, 1],
        &[&entity_label],
        &[(&value, 2)],
    )));
    let edge = Arc::new(GraphEdgeTable::new(
        graph_element(
            "aml_composite_key",
            "CompositeKeyRelation",
            &relation,
            vec![0, 1, 2],
            &[&relation_label],
            &[(&value, 3)],
        ),
        InstalledGraphNodeTableReference::new(Arc::clone(&node), vec![2, 0], vec![1, 0]),
        InstalledGraphNodeTableReference::new(Arc::clone(&node), vec![1, 2], vec![0, 1]),
    ));
    let by_value = Arc::new(GraphEdgeTable::new(
        graph_element(
            "aml_composite_key",
            "RelatesByValue",
            &relation,
            vec![0, 1, 2],
            &[&value_label],
            &[],
        ),
        InstalledGraphNodeTableReference::new(Arc::clone(&node), vec![2, 0], vec![1, 0]),
        InstalledGraphNodeTableReference::new(Arc::clone(&node), vec![1, 2, 3], vec![0, 1, 2]),
    ));
    SimplePropertyGraph::with_schema(
        ["aml_composite_key"],
        vec![value],
        vec![entity_label, relation_label, value_label],
        vec![node],
        vec![edge, by_value],
    )
}

fn aml_property_graph(catalog: &SimpleCatalog) -> SimplePropertyGraph {
    let base = |name: &str| {
        Catalog::find_table(catalog, &[name])
            .unwrap_or_else(|_| panic!("the `aml` graph reads the fixture's `{name}` table"))
    };
    let (person_table, account_table) = (base("Person"), base("Account"));
    let (syndicate_table, own_table) = (base("Syndicate"), base("PersonOwnAccount"));
    let transfer_table = base("Transfer");

    let id = declaration("id", Type::Int64);
    let person_id = declaration("personId", Type::Int64);
    let account_id = declaration("accountId", Type::Int64);
    let target_account_id = declaration("targetAccountId", Type::Int64);
    let amount = declaration("amount", Type::Uint64);
    let name = declaration("name", Type::String);
    let birthday = declaration("birthday", Type::Date);
    let balance = declaration("balance", Type::Uint64);
    let age = declaration("age", Type::Uint32);
    let data = declaration("data", Type::Bytes);
    let syndicate_id = declaration("syndicateId", Type::Int64);
    let syndicate_name = declaration("syndicateName", Type::String);
    let syndicate_data = declaration("syndicateData", array(Type::Int64));

    let person_label = label("Person", &[&name, &birthday, &age, &data]);
    let account_label = label("Account", &[&id]);
    let own_label = label("PersonOwnAccount", &[&person_id, &account_id]);
    let transfer_label = label("Transfer", &[&account_id, &target_account_id, &amount]);
    let has_id_label = label("HasId", &[&id]);
    let syndicate_label = label(
        "Syndicate",
        &[&syndicate_id, &syndicate_name, &syndicate_data],
    );

    let person = Arc::new(GraphNodeTable::new(element(
        &person_table,
        vec![0],
        &[&person_label, &has_id_label],
        &[(&name, 1), (&birthday, 3), (&id, 0), (&age, 5), (&data, 6)],
    )));
    let account = Arc::new(GraphNodeTable::new(element(
        &account_table,
        vec![0],
        &[&account_label, &has_id_label],
        &[(&id, 0), (&balance, 2)],
    )));
    let syndicate = Arc::new(GraphNodeTable::new(element(
        &syndicate_table,
        vec![0],
        &[&syndicate_label],
        &[
            (&syndicate_id, 0),
            (&syndicate_name, 1),
            (&syndicate_data, 2),
        ],
    )));

    let own = Arc::new(GraphEdgeTable::new(
        element(
            &own_table,
            vec![0, 1],
            &[&own_label],
            &[(&person_id, 0), (&account_id, 1)],
        ),
        InstalledGraphNodeTableReference::new(Arc::clone(&person), vec![0], vec![0]),
        InstalledGraphNodeTableReference::new(Arc::clone(&account), vec![1], vec![0]),
    ));
    let transfer = Arc::new(GraphEdgeTable::new(
        element(
            &transfer_table,
            vec![0, 1, 2],
            &[&transfer_label],
            &[(&account_id, 1), (&target_account_id, 2), (&amount, 4)],
        ),
        InstalledGraphNodeTableReference::new(Arc::clone(&account), vec![1], vec![0]),
        InstalledGraphNodeTableReference::new(Arc::clone(&account), vec![2], vec![0]),
    ));

    SimplePropertyGraph::with_schema(
        ["aml"],
        vec![
            id,
            person_id,
            account_id,
            target_account_id,
            amount,
            name,
            birthday,
            balance,
            age,
            data,
            syndicate_id,
            syndicate_name,
            syndicate_data,
        ],
        vec![
            person_label,
            account_label,
            own_label,
            transfer_label,
            has_id_label,
            syndicate_label,
        ],
        vec![person, account, syndicate],
        vec![own, transfer],
    )
}

macro_rules! catalog_value_table {
    () => {
        "a catalog value table (`set_is_value_table(true)`) of a value type BigQuery lacks, or \
         with metadata still to transcribe; `SimpleTable::value_table` models the value table \
         itself, as `sample_value_tables` does for its STRUCT, INT32, INT64 and ARRAY siblings. \
         real_bigquery stores no value *table* (CREATE TABLE, VIEW and MATERIALIZED VIEW AS \
         SELECT AS [VALUE|STRUCT] are refused), but a query reads one exactly as it reads these \
         fixtures through a WITH table, whose unaliased name is its range variable: \
         `WITH Int32ValueTable AS (SELECT AS VALUE 1) SELECT Int32ValueTable FROM \
         Int32ValueTable` and `WITH ints AS (SELECT AS VALUE 1) SELECT ints + 1 AS v FROM ints` \
         are accepted and `WITH ints AS (SELECT AS VALUE 1 AS value) SELECT value FROM ints` \
         answers `Unrecognized name: value at [1:50]` (dry runs on bigquerytest-503519, \
         2026-11-07). A stored table function's result is a value table too, but only under an \
         alias: over `CREATE TABLE FUNCTION sq_scratch.tc_vt_scalar() AS (SELECT AS VALUE 1)`, \
         `SELECT t + 1 AS v FROM sq_scratch.tc_vt_scalar() t` executed to 2, while `SELECT \
         tc_vt_scalar FROM sq_scratch.tc_vt_scalar()` answers `Unrecognized name: tc_vt_scalar \
         at [1:8]`. Pinned by `bigquerysql/tests/analyze/from_clause.rs`, \
         `a_catalog_value_tables_range_variable_is_the_value_itself`. PROTO value tables also \
         need implicit field lookup: `scope::struct_field_hits` handles only STRUCT. Modelling \
         `AmbiguousFieldValueTable` and `TestExtraValueTable` as ordinary `t_pseudo` tables \
         produced `Unrecognized name: int32_val2; Did you mean int32_val1?` where upstream's \
         `pseudo_columns.test` expects ambiguous-name errors"
    };
    ($also:literal) => {
        concat!(catalog_value_table!(), ". An independent gap besides: ", $also)
    };
}

const VALUE_TABLE_VIEW: &str = "LoadViews defines this stored SQLView with a value-table \
    output, using SELECT AS STRUCT (AsStructView) or SELECT AS VALUE (AsScalarView). Executed \
    BigQuery CREATE VIEW probes on 2026-10-24 reject both with `CREATE VIEW AS SELECT AS \
    [VALUE|STRUCT] is unsupported`, pinned in query/value-table.yml. A view containing an \
    ordinary named STRUCT column is a different schema; query-local value tables remain \
    supported and do not use these missing catalog objects";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blocker {
    BigQueryLacksTheType,
    BigQueryLacksTheCapability,
    StillToBuild,
}

macro_rules! omissions {
    ($($name:literal $blocker:ident $why:expr),+ $(,)?) => {
        &[$(Omission {
            name: $name,
            blocker: Blocker::$blocker,
            why: $why,
        }),+]
    };
}

#[derive(Debug)]
pub struct Omission {
    pub name: &'static str,
    pub blocker: Blocker,
    pub why: &'static str,
}

pub const UNMODELLED_TABLES: &[Omission] = omissions![
    "KeyValueLazy" BigQueryLacksTheCapability LAZY_COLUMN_LIST_MODE,
    "KeyValueFindOnly" BigQueryLacksTheCapability LAZY_COLUMN_LIST_MODE,
    "TableWithGeneratedColumn" StillToBuild "generated-column expressions; `Column` has no \
        expression body, and upstream's generated columns reach the resolved DML tree",
    "CollatedTableWithProto" BigQueryLacksTheType "PROTO column with a collation annotation",
    "AnnotatedTable" BigQueryLacksTheType "MAP<BYTES, BYTES> column, plus generic annotations",
    "ProtoAnonymizationUid" BigQueryLacksTheType "PROTO column",
    "KitchenSinkWithUidValueTable" BigQueryLacksTheType catalog_value_table!(),
    "TestStructWithUidValueTable" StillToBuild catalog_value_table!(
        "its anonymization user id `a` is a field path inside the value, and \
         `SimpleTable::with_anonymization_user_id_column_path` resolves only a column"
    ),
    "TestWithDoublyNestedStructUidValueTable" StillToBuild catalog_value_table!(
        "its anonymization user id `f.d.a` is a field path inside the value, and \
         `SimpleTable::with_anonymization_user_id_column_path` resolves only a column"
    ),
    "TestWithProtoUidValueTable" BigQueryLacksTheType catalog_value_table!(),
    "TestWithWrongTypeProtoUidValueTable" BigQueryLacksTheType catalog_value_table!(),
    "MapFieldTable" BigQueryLacksTheType "PROTO column",
    "TimeSeriesValueTableWithTimestampPseudoColumn" BigQueryLacksTheType catalog_value_table!(),
    "KitchenSinkValueTableWithTimestampPseudoColumn" BigQueryLacksTheType catalog_value_table!(),
    "MeasureTable_NoRowIdentity" StillToBuild "MEASURE columns",
    "MeasureTable_NonGroupableRowIdentity" StillToBuild "MEASURE columns",
    "MeasureTable_WithPseudoColumns" StillToBuild "MEASURE pseudo-columns",
    "MeasureTable_WithSubqueryMeasureExprs" StillToBuild "MEASURE columns",
    "MeasureTable_WithUdfs" StillToBuild "MEASURE columns",
    "MeasureTable_WithTemplatedUdfs" StillToBuild "MEASURE columns",
    "StructValueTable_WithMeasures" StillToBuild
        catalog_value_table!(
            "MEASURE pseudo-columns, each a SQL expression over a row-identity pseudo-column \
             (`AddTableWithMeasures`), not yet transcribed; `Type::Measure` can type them"
        ),
    "KitchenSinkValueTable_WithMeasures" BigQueryLacksTheType
        catalog_value_table!(
            "MEASURE pseudo-columns, each a SQL expression over a row-identity pseudo-column \
             (`AddTableWithMeasures`), not yet transcribed; `Type::Measure` can type them"
        ),
    "Int64ValueTable_WithMeasures" StillToBuild
        catalog_value_table!(
            "MEASURE pseudo-columns, each a SQL expression over a row-identity pseudo-column \
             (`AddTableWithMeasures`), not yet transcribed; `Type::Measure` can type them"
        ),
    "MeasureTable_WithRewritableExprs" StillToBuild "MEASURE columns",
    "MeasureTable_ComplexExprs" StillToBuild "MEASURE columns",
    "MeasureTable_WithUdas" StillToBuild "MEASURE columns",
    "MeasureTable_SalesFacts" StillToBuild "MEASURE columns",
    "MeasureTable_NoTableKey" StillToBuild "MEASURE columns",
    "MeasureTable_ColumnEmptyRowIdentities" StillToBuild "MEASURE columns",
    "MeasureTable_ColumnInvalidRowIdentityIndex" StillToBuild "MEASURE columns",
    "MeasureTable_ColumnNonGroupableRowIdentity" StillToBuild "MEASURE columns",
    "TestTable" BigQueryLacksTheType "ENUM and PROTO columns",
    "CivilTimeTestTable" BigQueryLacksTheType "PROTO column (CivilTimeTypesSinkPB) — the \
        civil-time values are proto fields, not columns",
    "EnumTable" BigQueryLacksTheType "ENUM columns, and two pseudo-columns",
    "Proto3Table" BigQueryLacksTheType "proto3 PROTO column",
    "Proto3InvalidMapTable" BigQueryLacksTheType "proto3 PROTO column",
    "AllNonKeysNonWritable" BigQueryLacksTheType "PROTO column",
    "ComplexTypes" BigQueryLacksTheType "ENUM and PROTO columns",
    "StructWithKitchenSinkTable" BigQueryLacksTheType "PROTO columns",
    "KitchenSinkValueTable" BigQueryLacksTheType catalog_value_table!(),
    "EmptyMessageValueTable" BigQueryLacksTheType catalog_value_table!(),
    "TableWithTestHopAndTumbleProto" BigQueryLacksTheType "PROTO column",
    "ValueTableWithStructContainingTestHopAndTumbleProto" BigQueryLacksTheType
        catalog_value_table!(),
    "TestBcPBValueProtoTable" BigQueryLacksTheType "PROTO column",
    "TestExtraValueTable" BigQueryLacksTheType catalog_value_table!(),
    "VariantTable" BigQueryLacksTheType "VARIANT column",
    "AmbiguousFieldValueTable" BigQueryLacksTheType catalog_value_table!(),
    "ArrayTypes" BigQueryLacksTheType "ARRAY<PROTO> column (`ProtoArray`); its other nineteen \
        columns are modelled, including the INTERVAL and JSON arrays",
    "SimpleTypesWithStruct" BigQueryLacksTheType "ENUM column",
    "RecursivePBTable" BigQueryLacksTheType "PROTO column",
    "AsStructView" BigQueryLacksTheCapability VALUE_TABLE_VIEW,
    "AsScalarView" BigQueryLacksTheCapability VALUE_TABLE_VIEW,
];

const SAMPLE_FUNCTIONS: &str = "an upstream `sample_functions` catalog function, built \
     from a C++ signature (`new Function(name, \"sample_functions\", ...)`). Concrete scalar \
     and aggregate declarations, and `CatalogFunctionOptions` window and modifier support, \
     are supplied by `sample_functions()`; a row left here has at least one signature \
     attribute neither `UserDefinedFunctionSignature` nor `UserDefinedFunction` models — a \
     templated type other than ANY_1, a lambda, an argument alias, a result-type callback, a \
     named-argument or collation constraint, or a PROTO/ENUM/MAP argument type";

const SAMPLE_FUNCTION_COLLATION: &str = "a generic C++ Function whose default collation policy \
     propagates and checks argument annotations, including the written names in conflicts. \
     UserDefinedFunction exposes no such policy. A SQL body is not an equivalent fixture: \
     BigQuery rejects annotated SQL-UDF inputs even when their collations agree (fresh \
     scratch-function dry runs, 2026-10-24), whereas this sample function propagates them";

const SQL_BODIED: &str = "a templated UDF or UDA upstream defines by analyzing a SQL body \
     while building the sample catalog. Concrete SQL-function signatures are registered \
     without approximating their bodies; every row left here has an ANY TYPE argument whose \
     concrete signature and result must instead be recomputed at its call site";

const TEMPLATED_SQL: &str = "a `TemplatedSQLFunction` from `LoadTemplatedSQLUDFs` \
     (sample_catalog_impl.cc, function group `Templated_SQL_Function`): its declared \
     signature is ARG_KIND_EXPR_ARBITRARY, and both the argument types and the result type \
     are recomputed at every call site by re-analyzing a SQL body — a resolution mode this \
     port has no counterpart for, and not a signature `UserDefinedFunctionSignature` could \
     hold even if it modelled every argument kind";

const LAMBDA_SIGNATURE: &str = "a sample-catalog function with a lambda (`FUNCTION<...>`) \
     argument, which `UserDefinedArgumentType` cannot declare. BigQuery has such signatures. \
     Dry runs on bigquerytest-503519 on 2026-11-07: `SELECT ARRAY_TRANSFORM(ARRAY<INT64>[1, 2], \
     NULL) AS a_1` answers `No matching signature for function ARRAY_TRANSFORM` with \
     `Signature: ARRAY_TRANSFORM(ARRAY<T1>, FUNCTION<T1->T2>)` and `Argument 2: expected \
     FUNCTION<T1->T2>, found NULL at [1:8]`. Every lambda is refused: `SELECT \
     ARRAY_TRANSFORM([1,2], e -> e + 1)` answers `Lambda is not supported at [1:31]`, the gate \
     error of INLINE_LAMBDA_ARGUMENT, which `crate::feature` keeps off. So once the function \
     resolves, a case passing a lambda compares through \
     `applicability::gate_error_for_a_feature_bigquery_lacks`, and a case passing none \
     compares by signature. A routine must still refuse the declaration: `CREATE TEMP FUNCTION \
     f(g FUNCTION<INT64->INT64>) AS (1)` answers `Function-typed arguments in UDFs are not \
     supported`";

const TVF_LAMBDA_ARGUMENT: &str = "a sample-catalog table-valued function with a lambda \
     (`FUNCTION<...>`) argument. No BigQuery table-valued function can take one. `CREATE TABLE \
     FUNCTION sq_scratch.sq_probe_tvf_lambda(g FUNCTION<INT64->INT64>) AS (SELECT 1 AS y)` \
     answers `Function-typed arguments in UDFs are not supported at [1:56]` (dry run, \
     bigquerytest-503519, 2026-11-07), and upstream's own resolver records `Lambda arguments \
     are not implemented for TVF` for this one. Scalar functions differ: BigQuery's \
     ARRAY_TRANSFORM declares a `FUNCTION<T1->T2>` argument, so the lambda-taking sample \
     functions are `LAMBDA_SIGNATURE` gaps rather than omissions";

const ARGUMENT_ALIAS: &str = "a sample-catalog function with an argument declared \
     `set_argument_alias_kind(ARGUMENT_ALIASED)`, the declaration that lets a call write \
     `expr AS alias`. No BigQuery function declares one. ARRAY_ZIP is the only upstream \
     builtin that does (builtin_function_array.cc), and BigQuery lacks it: `SELECT \
     ARRAY_ZIP([1,2] AS a, ['x','y'] AS b)` answers `Function not found: ARRAY_ZIP at [1:8]`. \
     Every function BigQuery has refuses the alias. Dry runs on bigquerytest-503519 on \
     2026-11-07: for `f(1 AS a)`, a SQL UDF with an INT64 parameter, one with an ANY TYPE \
     parameter, and a JavaScript UDF each answer `Unexpected function call argument alias \
     found at f`. A SQL UDA called as `f(v AS a)` answers the same. `SUM(v AS a) OVER ()` \
     answers `Unexpected function call argument alias found at SUM at [1:14]`";

const ARGUMENT_CONSTRAINT_CALLBACKS: &str = "a sample-catalog function over three \
     OPTIONAL arguments whose refusals come from two C++ callbacks in sample_catalog_impl.cc. A \
     `FunctionSignatureOptions::set_constraints` callback refuses NULL arguments and argument \
     lists the signature does not spell. A \
     `FunctionOptions::set_post_resolution_argument_constraint` callback refuses negative INT64 \
     literals with `Argument <name> must not be negative`. No BigQuery routine can declare \
     either callback or an optional argument. Dry runs on bigquerytest-503519 on 2026-11-07: \
     `CREATE TEMP FUNCTION f(x INT64 DEFAULT 1) AS (x); SELECT f()` answers `Function arguments \
     with DEFAULT values are not supported`. `CREATE TEMP FUNCTION f(x INT64 NOT NULL) AS (x)` \
     answers `Syntax error: Expected keyword AGGREGATE but got keyword NULL at [1:36]`. `CREATE \
     TEMP FUNCTION f(x INT64) AS (x); SELECT f(NULL), f(-1)` is accepted. The function is not \
     declined, because some of its cases never trip a callback and test optional and named \
     argument binding, which BigQuery builtins have. Examples are \
     `fn_named_opt_args_nonnull_nonnegative_constraints(\"o1\", 1, 3.14)` and its all-named \
     reordered call. `UserDefinedFunction` binds no named argument to an optional slot yet";

pub const UNMODELLED_FUNCTIONS: &[Omission] = omissions![
    "aggregate_fn_for_argument_alias" BigQueryLacksTheCapability ARGUMENT_ALIAS,
    "analytic_fn_for_argument_alias" BigQueryLacksTheCapability ARGUMENT_ALIAS,
    "b290673529" StillToBuild SQL_BODIED,
    "builtin_rewrites_to_lateral_join" StillToBuild SAMPLE_FUNCTIONS,
    "builtin_rewrites_to_lateral_join_with_tvf" StillToBuild SAMPLE_FUNCTIONS,
    "fn_array_filter" StillToBuild LAMBDA_SIGNATURE,
    "fn_array_transform" StillToBuild LAMBDA_SIGNATURE,
    "fn_const_named_arg" StillToBuild SAMPLE_FUNCTIONS,
    "fn_for_argument_alias" BigQueryLacksTheCapability ARGUMENT_ALIAS,
    "fn_fp_array_reduce" StillToBuild LAMBDA_SIGNATURE,
    "fn_fp_array_sort" StillToBuild LAMBDA_SIGNATURE,
    "fn_fp_ArrayT_T" StillToBuild SAMPLE_FUNCTIONS,
    "fn_fp_ArrayT_T_LAMBDA" StillToBuild LAMBDA_SIGNATURE,
    "fn_fp_lambda_then_named" StillToBuild LAMBDA_SIGNATURE,
    "fn_fp_lambda_then_repeated" StillToBuild LAMBDA_SIGNATURE,
    "fn_fp_named_then_lambda" StillToBuild LAMBDA_SIGNATURE,
    "fn_fp_repeated_arg_then_lambda" StillToBuild LAMBDA_SIGNATURE,
    "fn_fp_repeated_arg_then_lambda_string" StillToBuild LAMBDA_SIGNATURE,
    "fn_fp_T_LAMBDA_RET_T" StillToBuild LAMBDA_SIGNATURE,
    "fn_fp_T_T_LAMBDA" StillToBuild LAMBDA_SIGNATURE,
    "fn_map_type_any_1_2_lambda_any_1_any_2_return_bool" BigQueryLacksTheType SAMPLE_FUNCTIONS,
    "fn_named_args_error_if_positional" StillToBuild SAMPLE_FUNCTIONS,
    "fn_named_args_error_if_positional_second_arg" StillToBuild SAMPLE_FUNCTIONS,
    "fn_named_args_optional" StillToBuild SAMPLE_FUNCTIONS,
    "fn_named_arguments_returns_string" StillToBuild SAMPLE_FUNCTION_COLLATION,
    "fn_named_opt_args_nonnull_nonnegative_constraints" StillToBuild ARGUMENT_CONSTRAINT_CALLBACKS,
    "fn_named_optional_args_error_if_positional" StillToBuild SAMPLE_FUNCTIONS,
    "fn_on_any_array_returns_element" StillToBuild SAMPLE_FUNCTIONS,
    "fn_on_any_enum" BigQueryLacksTheType SAMPLE_FUNCTIONS,
    "fn_on_any_proto" BigQueryLacksTheType SAMPLE_FUNCTIONS,
    "fn_on_any_struct" StillToBuild SAMPLE_FUNCTIONS,
    "fn_on_arbitrary_type_argument" StillToBuild SAMPLE_FUNCTIONS,
    "fn_on_bytes_map_returns_bytes" BigQueryLacksTheType SAMPLE_FUNCTIONS,
    "fn_on_int32_map_returns_int32" BigQueryLacksTheType SAMPLE_FUNCTIONS,
    "fn_on_int64_map_returns_int64" BigQueryLacksTheType SAMPLE_FUNCTIONS,
    "fn_on_KitchenSinkPB" BigQueryLacksTheType SAMPLE_FUNCTIONS,
    "fn_on_TestEnum" BigQueryLacksTheType SAMPLE_FUNCTIONS,
    "fn_optional_any" StillToBuild SAMPLE_FUNCTIONS,
    "fn_optional_any_arg_returns_any" StillToBuild SAMPLE_FUNCTIONS,
    "fn_optional_any_arg_returns_any_array" StillToBuild SAMPLE_FUNCTIONS,
    "fn_optional_named_optional_args" StillToBuild SAMPLE_FUNCTIONS,
    "fn_optional_named_optional_not_null_args" StillToBuild SAMPLE_FUNCTIONS,
    "fn_optional_t1_ret_t1" StillToBuild SAMPLE_FUNCTIONS,
    "fn_overloaded_bytes_and_enum" BigQueryLacksTheType SAMPLE_FUNCTIONS,
    "fn_overloaded_bytes_and_proto" BigQueryLacksTheType SAMPLE_FUNCTIONS,
    "fn_regular_and_named_signatures" StillToBuild SAMPLE_FUNCTIONS,
    "fn_reject_collation" StillToBuild SAMPLE_FUNCTIONS,
    "fn_rep_opt" StillToBuild SAMPLE_FUNCTIONS,
    "fn_repeated_arbitrary_with_optional_named_only" StillToBuild SAMPLE_FUNCTIONS,
    "fn_repeated_arbitrary_with_optional_named_or_positional" StillToBuild SAMPLE_FUNCTIONS,
    "fn_repeated_arbitrary_with_required_named" StillToBuild SAMPLE_FUNCTIONS,
    "fn_repeated_diff_args_optional_named_only" StillToBuild SAMPLE_FUNCTIONS,
    "fn_repeated_diff_args_optional_named_or_positional" StillToBuild SAMPLE_FUNCTIONS,
    "fn_repeated_diff_args_required_named" StillToBuild SAMPLE_FUNCTIONS,
    "fn_repeated_t1_ret_t1" StillToBuild SAMPLE_FUNCTIONS,
    "fn_repeated_t1_t2_with_optional_named_t1" StillToBuild SAMPLE_FUNCTIONS,
    "fn_repeated_with_optional_named_only" StillToBuild SAMPLE_FUNCTIONS,
    "fn_repeated_with_optional_named_or_positional" StillToBuild SAMPLE_FUNCTIONS,
    "fn_repeated_with_required_named" StillToBuild SAMPLE_FUNCTIONS,
    "fn_req_any_array_optional_any_arg_returns_any_arg" StillToBuild SAMPLE_FUNCTIONS,
    "fn_req_any_array_returns_any_arg" StillToBuild SAMPLE_FUNCTIONS,
    "fn_req_opt_unnamed_named" StillToBuild SAMPLE_FUNCTIONS,
    "fn_result_type_from_arg" StillToBuild SAMPLE_FUNCTIONS,
    "fn_to_struct_with_optional_aliases" BigQueryLacksTheCapability ARGUMENT_ALIAS,
    "fn_unnamed_opt_args_nonnull_nonnegative_constraints" StillToBuild
        ARGUMENT_CONSTRAINT_CALLBACKS,
    "nested_catalog.fn_for_argument_alias" BigQueryLacksTheCapability ARGUMENT_ALIAS,
    "nested_udf_templated_typeof_function" StillToBuild TEMPLATED_SQL,
    "REVERSE_ARRAY" StillToBuild SQL_BODIED,
    "SUM_DOUBLE_ARRAY" StillToBuild SQL_BODIED,
    "template_with_typed_arg" StillToBuild SQL_BODIED,
    "templated_scalar_definer_rights" StillToBuild TEMPLATED_SQL,
    "TemplatedUdaCallsRewritableUda" StillToBuild SQL_BODIED,
    "TemplatedUdaCountIfTypeOfIsString" StillToBuild SQL_BODIED,
    "TemplatedUdfContainingFilterReturnsCount" StillToBuild SQL_BODIED,
    "TemplatedUdfExplicitReturnType" StillToBuild SQL_BODIED,
    "TimesTwo" StillToBuild SQL_BODIED,
    "uda_any_and_double_args_return_any" StillToBuild TEMPLATED_SQL,
    "uda_any_and_double_array_args_return_any" StillToBuild TEMPLATED_SQL,
    "uda_any_and_string_args_return_string" StillToBuild TEMPLATED_SQL,
    "uda_invalid_templated_return_int64_aggregate_and_not_aggregate_arg" StillToBuild TEMPLATED_SQL,
    "uda_invalid_templated_return_sum_int64_arg_nested_order_by" StillToBuild TEMPLATED_SQL,
    "uda_templated_aggregate_with_min_collate_function" StillToBuild TEMPLATED_SQL,
    "uda_templated_two_not_aggregate_args" StillToBuild TEMPLATED_SQL,
    "uda_valid_templated_return_int64_aggregate_and_not_aggregate_arg" StillToBuild TEMPLATED_SQL,
    "uda_valid_templated_return_int64_not_aggregate_arg" StillToBuild TEMPLATED_SQL,
    "uda_valid_templated_return_sum_int64_arg" StillToBuild TEMPLATED_SQL,
    "UdaTemplateWithHavingMax" StillToBuild SQL_BODIED,
    "udf_any_and_double_args_return_any" StillToBuild TEMPLATED_SQL,
    "udf_any_and_double_array_args_return_any" StillToBuild TEMPLATED_SQL,
    "udf_any_and_string_args_return_string_arg" StillToBuild TEMPLATED_SQL,
    "udf_call_udf_call_udf_call_udf_templated_analysis_error" StillToBuild TEMPLATED_SQL,
    "udf_call_udf_call_udf_templated_analysis_error" StillToBuild TEMPLATED_SQL,
    "udf_call_udf_templated_analysis_error" StillToBuild TEMPLATED_SQL,
    "udf_call_udf_templated_return_one" StillToBuild TEMPLATED_SQL,
    "udf_call_udf_templated_return_one_twice" StillToBuild TEMPLATED_SQL,
    "udf_calls_deprecation_warning" StillToBuild TEMPLATED_SQL,
    "udf_calls_self_indirectly_1" StillToBuild TEMPLATED_SQL,
    "udf_calls_tvf_calls_same_udf" StillToBuild TEMPLATED_SQL,
    "udf_one_templated_arg_return_date" StillToBuild TEMPLATED_SQL,
    "udf_one_templated_arg_return_int32" StillToBuild TEMPLATED_SQL,
    "udf_one_templated_arg_return_int64" StillToBuild TEMPLATED_SQL,
    "udf_one_templated_arg_return_struct_int64_string" StillToBuild TEMPLATED_SQL,
    "udf_recursive" StillToBuild TEMPLATED_SQL,
    "udf_templated_analysis_error" StillToBuild TEMPLATED_SQL,
    "udf_templated_arg_concat_two_strings" StillToBuild TEMPLATED_SQL,
    "udf_templated_arg_plus_integer" StillToBuild TEMPLATED_SQL,
    "udf_templated_arg_plus_integer_accept_dollars_col_name" StillToBuild TEMPLATED_SQL,
    "udf_templated_arg_proto_field_access" StillToBuild TEMPLATED_SQL,
    "udf_templated_collate_function" StillToBuild TEMPLATED_SQL,
    "udf_templated_collate_function_in_array" StillToBuild TEMPLATED_SQL,
    "udf_templated_collate_function_in_struct" StillToBuild TEMPLATED_SQL,
    "udf_templated_collate_function_return_string" StillToBuild TEMPLATED_SQL,
    "udf_templated_duplicate_arg_names" StillToBuild TEMPLATED_SQL,
    "udf_templated_function_body_empty" StillToBuild TEMPLATED_SQL,
    "udf_templated_function_body_refer_to_parameter" StillToBuild TEMPLATED_SQL,
    "udf_templated_like_any" StillToBuild TEMPLATED_SQL,
    "udf_templated_parse_error" StillToBuild TEMPLATED_SQL,
    "udf_templated_return_42_return_type_int32" StillToBuild TEMPLATED_SQL,
    "udf_templated_return_42_return_type_string" StillToBuild TEMPLATED_SQL,
    "udf_templated_return_999999999999999_return_type_int32" StillToBuild TEMPLATED_SQL,
    "udf_templated_return_any_scalar_arg" StillToBuild TEMPLATED_SQL,
    "udf_templated_return_bool_arg" StillToBuild TEMPLATED_SQL,
    "udf_templated_return_int64_arg" StillToBuild TEMPLATED_SQL,
    "udf_templated_return_one" StillToBuild TEMPLATED_SQL,
    "udf_templated_typeof_function" StillToBuild TEMPLATED_SQL,
    "WrappedAggWithHavingModifier" StillToBuild TEMPLATED_SQL,
    "WrappedAggWithWhereModifier" StillToBuild TEMPLATED_SQL,
];

const GRAPH_DYNAMIC: &str = "a graph whose element tables declare DYNAMIC LABEL and DYNAMIC \
     PROPERTIES (sample_catalog_impl.cc's `LoadPropertyGraphWithDynamicLabelAndProperties`, \
     `LoadPropertyGraphWithDynamicMultiLabelsAndProperties` and \
     `LoadPropertyGraphWithReadOnlyDynamicProperties`), which no BigQuery graph can carry: \
     CREATE PROPERTY GRAPH refuses either clause wherever it appears. Dry runs on \
     bigquerytest-503519 over sq_run_graph_20261107 (2026-11-07), of upstream's own DDL for \
     `aml_dynamic` under another name, `create property graph aml_static_dynamic_both node \
     tables( DynamicGraphNode KEY(id) DEFAULT LABEL PROPERTIES ALL COLUMNS LABEL Entity \
     PROPERTIES(code) DYNAMIC LABEL (nodeLabelCol) DYNAMIC PROPERTIES (nodeJsonProp) ) edge \
     tables( DynamicGraphEdge KEY(id) ... DYNAMIC LABEL (edgeLabelCol) DYNAMIC PROPERTIES \
     (edgeJsonProp) )`, answered `Dynamic label is not supported at [1:167]`; of \
     `aml_dynamic_multi`'s, `create property graph aml_pure_dynamic_multi node tables( \
     DynamicMultiLabelGraphNode DYNAMIC LABEL (nodeLabelCol) DYNAMIC PROPERTIES (nodeJsonProp) \
     ) edge tables( DynamicSingleLabelGraphEdge ... DYNAMIC LABEL (edgeLabelCol) DYNAMIC \
     PROPERTIES (edgeJsonProp) )`, `Dynamic label is not supported at [1:101]`; and with \
     DYNAMIC PROPERTIES alone, `create property graph aml_only_dynamic_props node tables( \
     DynamicGraphNode KEY(id) DEFAULT LABEL PROPERTIES ALL COLUMNS DYNAMIC PROPERTIES \
     (nodeJsonProp) )`, `Dynamic properties are not supported at [1:141]`. \
     smallquery-spectests/testdata/gql/schema-statements/create-property-graph.yml pins both \
     refusals";

const GRAPH_DERIVED_PROPERTY_DEFINITIONS: &str = "the DML schema \
     `LoadAmlDmlSchema` adds on top of `aml` (`LoadAmlDmlNodeTables` and `LoadAmlDmlEdgeTables`, \
     sample_catalog_impl.cc:7951-8495), which is the *only* thing its corpus cases name — every \
     one is a `GRAPH aml_dml` terminal INSERT, a statement `crate::feature` keeps off for \
     BigQuery (SQL_GRAPH_TERMINAL_INSERT). Two of its properties have no representation here: \
     `derived_prop` is defined by the literal `'!'` and `derived_func_prop` by an analyzed \
     `CONCAT(val, '!')`, where `InstalledGraphPropertyDefinition::from_input_column` is the only \
     constructor there is, so a property that is an expression cannot be said at all; and \
     `measure_prop` is a `GraphPropertyDeclaration::Kind::kMeasure`, which \
     `GraphPropertyKind::Measure` can spell but `crate::feature` carries no MEASURE row to give a \
     BigQuery verdict for. `InsertTestTableWithGenCols` adds generated columns, the gap \
     `TableWithGeneratedColumn` is listed for. The rest is expressible (`Column::with_writable` \
     carries `readonly_col`, and the node and edge tables whose keys are missing or unwritable \
     are plain `SimpleTable`s), and that is exactly the trap: supplying `aml_dml` as the base \
     `aml` under another name would take its cases off this list and answer them wrongly";

pub const UNMODELLED_PROPERTY_GRAPHS: &[Omission] = omissions![
    "aml_dml" StillToBuild GRAPH_DERIVED_PROPERTY_DEFINITIONS,
    "aml_dynamic" BigQueryLacksTheCapability GRAPH_DYNAMIC,
    "aml_dynamic_multi" BigQueryLacksTheCapability GRAPH_DYNAMIC,
    "aml_dynamic_read_only" BigQueryLacksTheCapability GRAPH_DYNAMIC,
];

const TVF_VALUE_TABLE_RESULT: &str = "its result relation is a **value table**, which is the \
     one thing `TableValuedFunctionResult` cannot say: `RelationWithSchema` is a `Vec<Column>` \
     with no value-table flag, `Column` has no way to spell the unnamed `$col0` upstream \
     records, and `resolve_tvf` writes `is_value_table_column: false` on every column it \
     mints. The collation on that column is **not** the blocker — \
     `ScalarArgWithCollatedOutputCols`, whose three output columns carry the same `und:ci` \
     annotations, is registered above through `Column::with_collation`";

const TVF_UNTRANSCRIBED: &str = "an unregistered sample-catalog TVF requiring signature \
     triage. Supported shapes include relation, model, connection and descriptor arguments, \
     call-dependent result schemas, collated output columns, and fixed output schemas that \
     differ from the declared result. Deprecation warnings do not block registration: \
     BigQuery emits none. Missing capabilities include some templated argument types, \
     repeated arguments, overloaded optional arguments, re-entrant analysis for result \
     schemas, and value-table results. Register \
     a representable TVF in sample_catalog before removing its omission row";

pub const UNMODELLED_TABLE_VALUED_FUNCTIONS: &[Omission] = omissions![
    "bad_tvf_graph_not_first_argument" StillToBuild TVF_UNTRANSCRIBED,
    "CallsUnaryAbTableArgWithScalarArgsTempl" StillToBuild TVF_UNTRANSCRIBED,
    "definer_rights_templated_tvf" StillToBuild TVF_UNTRANSCRIBED,
    "ScalarArgWithCollatedOutputValueTableCol" StillToBuild TVF_VALUE_TABLE_RESULT,
    "select_all_from_pseudo_columns_value_table" StillToBuild TVF_UNTRANSCRIBED,
    "select_dot_pseudo_columns_from_value_table" StillToBuild TVF_UNTRANSCRIBED,
    "select_pseudo_columns_from_table" StillToBuild TVF_UNTRANSCRIBED,
    "select_pseudo_columns_from_value_table" StillToBuild TVF_UNTRANSCRIBED,
    "select_star_from_pseudo_columns_table" StillToBuild TVF_UNTRANSCRIBED,
    "templated_tvf_containing_filter_returns_one" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_call_tvf_templated_select_one" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_call_tvf_templated_select_one_twice" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_calls_self_indirectly_1" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_calls_udf_calls_same_tvf" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_exactly_one_arg_array_type_any_1" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_exactly_one_arg_array_type_any_2" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_exactly_one_arg_enum_any" BigQueryLacksTheType TVF_UNTRANSCRIBED,
    "tvf_exactly_one_arg_proto_any" BigQueryLacksTheType TVF_UNTRANSCRIBED,
    "tvf_exactly_one_arg_struct_any" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_exactly_one_arg_type_any_1" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_exactly_one_arg_type_any_2" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_graph" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_graph_with_named_arg" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_lookup_table" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_model_evaluation_args" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_model_optional_table_named_struct" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_named_proto_named_table" BigQueryLacksTheType TVF_UNTRANSCRIBED,
    "tvf_named_required_value_table_relation_arg" BigQueryLacksTheType TVF_UNTRANSCRIBED,
    "tvf_named_scalar_args_with_constraints" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_named_struct_named_table" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_no_arg_returning_value_table_with_pseudo_columns" BigQueryLacksTheType TVF_UNTRANSCRIBED,
    "tvf_no_args_value_table_with_anonymization_uid" BigQueryLacksTheType TVF_UNTRANSCRIBED,
    "tvf_no_args_value_table_with_invalid_nested_anonymization_uid" BigQueryLacksTheType
        TVF_UNTRANSCRIBED,
    "tvf_no_args_value_table_with_nested_anonymization_uid" BigQueryLacksTheType TVF_UNTRANSCRIBED,
    "tvf_no_args_with_anonymization_uid" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_no_args_with_nested_anonymization_uid" BigQueryLacksTheType TVF_UNTRANSCRIBED,
    "tvf_one_optional_relation_arg_return_int64_value_table" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_one_relation_arg_input_proto_value_table" BigQueryLacksTheType TVF_UNTRANSCRIBED,
    "tvf_one_relation_arg_int64_input_value_table" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_one_relation_arg_int64_input_value_table_forward_schema" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_one_relation_arg_one_enum_input_column" BigQueryLacksTheType TVF_UNTRANSCRIBED,
    "tvf_one_relation_arg_repeating_any_one_type_args" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_one_relation_arg_repeating_int64_args" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_one_relation_arg_return_proto_value_table" BigQueryLacksTheType TVF_UNTRANSCRIBED,
    "tvf_one_relation_arg_with_anonymization_uid" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_one_templated_arg_with_anonymization_uid" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_optional_relation_named_scalar" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_optional_relation_optional_scalar" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_optional_relations_named_scalar" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_positional_scalar_args_with_constraints" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_recursive" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_relation_arg_scalar_arg_named_lambda" BigQueryLacksTheCapability
        TVF_LAMBDA_ARGUMENT,
    "tvf_repeating_any_one_type_args" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_repeating_arbitrary_type_args" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_repeating_int64_args" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_returning_multiple_row_type" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_returning_row_type" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_returning_row_type_value_table" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_returning_row_type_value_table_with_pseudo" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_templated_analysis_error" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_templated_any_scalar_and_relation_args" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_templated_call_uda_with_multi_agg" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_templated_call_udf_with_multi_agg" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_templated_calls_tvf_deprecation_warning" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_templated_duplicate_output_column_with_required_output_schema" StillToBuild
        TVF_UNTRANSCRIBED,
    "tvf_templated_function_body_empty" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_templated_function_body_not_query" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_templated_function_body_refer_to_parameter" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_templated_missing_output_column_with_required_output_schema" StillToBuild
        TVF_UNTRANSCRIBED,
    "tvf_templated_multi_agg_invalid_grouping_constants" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_templated_multi_agg_valid_grouping_constants" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_templated_multi_agg_valid_grouping_constants_with_struct" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_templated_parse_error" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_templated_return_swapped_cols_plus_extra_required_output_schema" StillToBuild
        TVF_UNTRANSCRIBED,
    "tvf_templated_return_swapped_cols_required_output_schema" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_templated_scalar_arg_concat_string" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_templated_scalar_arg_plus_integer" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_templated_scalar_arg_plus_integer_accept_dollars_col_name" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_templated_scalar_arg_plus_integer_return_dollars_col_name" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_templated_scalar_arg_proto_field_access" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_templated_scalar_date_and_relation_args" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_templated_select_a" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_templated_select_any_scalar_arg" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_templated_select_array_max_function" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_templated_select_as_value_x_with_required_value_table_output_schema" StillToBuild
        TVF_UNTRANSCRIBED,
    "tvf_templated_select_collated_output_column_as_value_table" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_templated_select_collated_output_column_returns_int64_string_col" StillToBuild
        TVF_UNTRANSCRIBED,
    "tvf_templated_select_collated_output_column_returns_value_table_string_col" StillToBuild
        TVF_UNTRANSCRIBED,
    "tvf_templated_select_collated_output_columns_with_collate_function" StillToBuild
        TVF_UNTRANSCRIBED,
    "tvf_templated_select_collated_output_columns_with_collated_column_ref" StillToBuild
        TVF_UNTRANSCRIBED,
    "tvf_templated_select_collated_output_columns_with_relation_arg" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_templated_select_int64_arg" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_templated_select_int64_arg_with_name_ambiguity" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_templated_select_nested_typeof_function" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_templated_select_null_str_with_required_value_table_output_schema" StillToBuild
        TVF_UNTRANSCRIBED,
    "tvf_templated_select_null_with_required_value_table_output_schema" StillToBuild
        TVF_UNTRANSCRIBED,
    "tvf_templated_select_one" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_templated_select_one_missing_col_name" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_templated_select_relation_arg_and_catalog_table" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_templated_select_relation_arg_columns_unused" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_templated_select_relation_arg_using_column_names" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_templated_select_relation_arg_using_select_one" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_templated_select_relation_arg_using_select_star" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_templated_select_scalar_and_relation_args" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_templated_select_scalar_and_relation_args_no_schema" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_templated_select_two_relation_args" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_templated_select_typeof_function" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_templated_select_typeof_function_with_anonymization_info" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_templated_select_x_with_required_output_schema" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_templated_select_x_with_required_value_table_output_schema" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_templated_with_struct_param" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_two_relation_args_return_int64_value_table" StillToBuild TVF_UNTRANSCRIBED,
    "tvf_two_relation_args_return_proto_value_table" BigQueryLacksTheType TVF_UNTRANSCRIBED,
    "TvfMultiAggGroupingConstantsWithStruct" StillToBuild TVF_UNTRANSCRIBED,
    "UnaryAbTableArgWithScalarArgsTempl" StillToBuild TVF_UNTRANSCRIBED,
    "ValueTableArgWithCollatedOutputCols" StillToBuild TVF_UNTRANSCRIBED,
];

pub const CONDITIONALLY_REGISTERED_UPSTREAM: &[&str] = &[
    "ScalarArgsOfCollatableTypes",
    "ScalarArgWithCollatedOutputCols",
];

const DESCRIPTOR_POOL: &str = "a message or enum from `googlesql/testdata/*.proto`, reachable \
     through the descriptor pool installed by `sample_catalog_impl.cc:689` \
     (`SetDescriptorPool(generated_pool())`). `sample_catalog()` has no descriptor pool. \
     The frontend can represent these types with `Type::Proto` and `Type::Enum` and register \
     them through `SimpleCatalog::with_type`; remove an omission only after supplying its type";

const LAZY_COLUMN_LIST_MODE: &str = "a `LazySimpleTable` whose \
     `Table::ColumnListMode` is LAZY or FIND_ONLY (sample_catalog_impl.cc:14001-14011). The \
     mode causes `Star expansion not allowed for table KeyValueFindOnly` and `Returning \
     expressions of type ROW is not allowed`; ordinary two-column tables cannot reproduce \
     those recordings. BigQuery's catalog has no corresponding column-list mode or ROW type: \
     `SELECT CAST(NULL AS ROW)` dry-runs to `Type not \
     found: `ROW` at [1:21]` and `SELECT ROW(1, 2)` to `Function not found: ROW; Did you mean \
     pow?`, while a BigQuery range variable is a STRUCT — `SELECT TYPEOF(t) FROM (SELECT 1 AS x, \
     'a' AS y) AS t` returns `STRUCT<x INT64, y STRING>`, and the service's own refusals say \
     STRUCT too (`Grouping by expressions of type STRUCT containing JSON is not allowed at \
     [1:59]` over a piped `GROUP BY t`). BigQuery accepts `SELECT t FROM \
     sq_scratch.sweep AS t` and `FROM sq_scratch.sweep AS t |> SELECT t`, both outright, so \
     reproducing the ROW refusal would reject supported SQL. See also `crate::feature`'s \
     ROW_TYPE verdict. These cases fail catalog lookup before reaching feature gates";

const DESCRIPTOR_POOL_SUBCATALOG: &str = "reached through a sub-catalog \
     `sample_catalog_impl.cc` builds — `nested_catalog`, which re-registers three \
     `googlesql_test` types under their full names (line 3365-3371), and \
     `alt_descriptor_pool`, a second catalog carrying a duplicate copy of the same pool \
     (line 695-700) so that two distinct types can share a name. The written path is its own \
     catalog object: an `alt_descriptor_pool` name resolves to a distinct type from the bare name";

const DECLARATIVE: &str = "a mock declarative type `SampleCatalogImpl::LoadTypes` builds \
     through `MakeDeclarativeType` (sample_catalog_impl.cc:920-1024). Both the fixture and \
     the frontend lack this type: there is no `Type::Declarative`. Cases are classified as \
     fixture gaps until their catalog types exist, so the frontend gap is not counted in \
     the ranked implementation or feature reports";

pub const UNMODELLED_TYPES: &[Omission] = omissions![
    "alt_descriptor_pool.googlesql_test.TestEnum" BigQueryLacksTheType DESCRIPTOR_POOL_SUBCATALOG,
    "alt_descriptor_pool.googlesql_test.TestExtraPB" BigQueryLacksTheType
        DESCRIPTOR_POOL_SUBCATALOG,
    "DeclArray" StillToBuild DECLARATIVE,
    "DeclDelegatedButUnsupportedEquality" StillToBuild DECLARATIVE,
    "DeclExplicitCoercion" StillToBuild DECLARATIVE,
    "DeclInt" StillToBuild DECLARATIVE,
    "DeclStruct" StillToBuild DECLARATIVE,
    "DeclTypeAllPropertiesDisallowed" StillToBuild DECLARATIVE,
    "googlesql.functions.RoundingMode" BigQueryLacksTheType ROUNDING_MODE_DESCRIPTOR_PATH,
    "googlesql_test.AnotherTestEnum" BigQueryLacksTheType DESCRIPTOR_POOL,
    "googlesql_test.EmptyMessage" BigQueryLacksTheType DESCRIPTOR_POOL,
    "googlesql_test.KeyValueStruct" BigQueryLacksTheType DESCRIPTOR_POOL,
    "googlesql_test.KitchenSinkPB" BigQueryLacksTheType DESCRIPTOR_POOL,
    "googlesql_test.KitchenSinkPB.Nested" BigQueryLacksTheType DESCRIPTOR_POOL,
    "googlesql_test.NullableInt" BigQueryLacksTheType DESCRIPTOR_POOL,
    "googlesql_test.Proto3KitchenSink" BigQueryLacksTheType DESCRIPTOR_POOL,
    "googlesql_test.Proto3KitchenSink.TestMapEntry" BigQueryLacksTheType DESCRIPTOR_POOL,
    "googlesql_test.RecursivePB" BigQueryLacksTheType DESCRIPTOR_POOL,
    "googlesql_test.SimpleProto3Message" BigQueryLacksTheType DESCRIPTOR_POOL,
    "googlesql_test.TestApproxDistanceFunctionOptionsProto" BigQueryLacksTheType
        "sample_catalog_impl.cc:639,838 installs test_schema.proto's synthetic distance-options \
         message. BigQuery dry runs reject NEW googlesql_test.TestApproxDistanceFunctionOptionsProto() \
         with Type not found at [1:12] (bigquerytest-503519, 2026-11-04); VECTOR_SEARCH uses \
         STRING options, pinned by functions/vector-search-signatures.yml",
    "googlesql_test.TestBcPB" BigQueryLacksTheType DESCRIPTOR_POOL,
    "googlesql_test.TestEnum" BigQueryLacksTheType DESCRIPTOR_POOL,
    "googlesql_test.TestExtraPB" BigQueryLacksTheType DESCRIPTOR_POOL,
    "googlesql_test.TestInvalidTypeAnnotations" BigQueryLacksTheType DESCRIPTOR_POOL,
    "googlesql_test.TestOptionalFields.Nested" BigQueryLacksTheType DESCRIPTOR_POOL,
    "nested_catalog.googlesql_test.KitchenSinkPB" BigQueryLacksTheType DESCRIPTOR_POOL_SUBCATALOG,
    "nested_catalog.googlesql_test.TestEnum" BigQueryLacksTheType DESCRIPTOR_POOL_SUBCATALOG,
];

const ROUNDING_MODE_DESCRIPTOR_PATH: &str = "the descriptor path of the enum whose *builtin* \
     name is ROUNDING_MODE, and the two spellings are charged to opposite sides on purpose. \
     The short name is inserted with the third-argument ROUND signatures by \
     `common/builtin_function_internal_3.cc:2473-2504` behind FEATURE_ROUND_WITH_ROUNDING_MODE \
     — a builtin the resolver sees with no sample catalog in sight, so its cases stay the \
     port's. `type_factory.cc:1725` is **not** that registration and citing it would send a \
     reader to the wrong file: that map is the *deserializer's*, read by \
     `GetOpaqueEnumTypeFromSqlName`, which nothing but `type_deserializer.cc` calls. That is \
     also what leaves the dotted spelling with exactly one route — a descriptor pool — and \
     this catalog's is the sample catalog's doing";

const SAMPLE_MODELS: &[&str] = &[
    "OneDoubleModel",
    "OneDoubleOneStringModel",
    "OneDoubleTwoOutputModel",
];

const SAMPLE_CONNECTIONS: &[&[&str]] = &[
    &["connection1"],
    &["connection2"],
    &["connection3"],
    &["NestedConnection"],
    &["$connection_default"],
    &["nested_catalog", "connection1"],
    &["nested_catalog", "connection2"],
    &["nested_catalog", "NestedConnection"],
];

macro_rules! constant_path {
    () => {
        "a sub-catalog `SampleCatalogImpl::LoadNestedCatalogs` fills with named constants, so \
         an expression path that starts with this name resolves to one of them. A BigQuery \
         expression reaches a value by name only through a column, a range variable, a \
         function or lambda parameter or a script variable, each named by one identifier, so \
         no catalog path leads to a value and the service reports the path's first name \
         unrecognized"
    };
    ($also:literal) => {
        concat!(constant_path!(), ". ", $also)
    };
}

// Each name is the first name of an expression path that upstream resolves to a named
// constant (`SampleCatalogImpl::LoadConstants`, `LoadNestedCatalogs`), because
// `Unrecognized name` reports nothing past it. A one-name constant of a type the fixture can
// model is absent: the port resolves a BigQuery script variable as such a constant, so
// declaring one is fixture work.
pub const UNMODELLED_CONSTANTS: &[Omission] = omissions![
    "JSON_ENUM" BigQueryLacksTheType "ENUM<googlesql.functions.DifferentialPrivacyReportFormat> \
        constant",
    "PROTO_ENUM" BigQueryLacksTheType "ENUM<googlesql.functions.DifferentialPrivacyReportFormat> \
        constant",
    "TestConstantProto" BigQueryLacksTheType "PROTO<googlesql_test.KitchenSinkPB> constant",
    "name_conflict_table" BigQueryLacksTheCapability constant_path!(
        "The name is also a table still to build (UNMODELLED_TABLES); where a query reads that \
         table, the name is a range variable and the recorded tree holds no constant"
    ),
    "nested_catalog" BigQueryLacksTheCapability constant_path!(),
    "nested_catalog_with_constant" BigQueryLacksTheCapability constant_path!(),
];

#[test]
fn the_fixture_supplies_every_sample_catalog_model_and_connection() {
    let catalog = sample_catalog();
    for name in SAMPLE_MODELS {
        assert!(
            catalog.find_model(&[*name]).is_ok(),
            "`{name}` is one of the three models `SampleCatalogImpl::LoadTables` builds and \
             hands to `catalog_->AddOwnedModel` (sample_catalog_impl.cc:1355-1369), and the \
             fixture supplies all three rather than declining any, because a model reaches \
             an analyzer as a *name* and nothing else. \
             Upstream's `Model` interface (public/catalog.h) does declare NumInputs, GetInput, \
             NumOutputs, GetOutput, FindInputByName and FindOutputByName — and not one of the \
             six has a reader anywhere under `analyzer/`. A model arrives as a pointer the \
             resolver stores, matched against a signature whose `TVFModelArgument::DebugString` \
             is the constant \"ANY MODEL\" (public/table_valued_function.cc:620), and printed \
             by its `Name()` alone (`Model(model=X)` is the whole node). So `SimpleModel::new`, \
             which carries only a name path, is not an approximation of one: it is everything \
             a resolved tree can distinguish",
        );
    }
    for path in SAMPLE_CONNECTIONS {
        assert!(
            catalog.find_connection(path).is_ok(),
            "`{}` is one of the connections `SampleCatalogImpl::LoadConnections` registers \
             (sample_catalog_impl.cc:13071-13093 for the five top-level ones, :3283-3289 for \
             the three it also adds to `nested_catalog`), and the fixture supplies all of \
             them rather than declining any. The case for a bare name is stronger here than \
             for models: upstream's `Connection` interface (public/catalog.h:1354-1378) is \
             `Name()` and `FullName()` and nothing else at all, so `SimpleConnection::new` is \
             the whole of it. Every row is spellable and \
             every row is reached by a query in \
             `outcome::a_sample_catalog_model_or_connection_resolves_against_the_fixture`, \
             `$connection_default` included: `connection default` is refused with `CONNECTION \
             DEFAULT is not supported` before any lookup, but a backticked \
             ``connection `$connection_default` `` parses and resolves through this catalog \
             today, which is the same entry upstream's `ResolveDefaultConnection` reads with \
             `FindConnection` on that one-element path \
             (analyzer/resolver_query.cc:18776-18781). One thing to know before porting `WITH \
             CONNECTION DEFAULT`: that site answers a miss with `Default connection not \
             found`, not `Connection not found: $connection_default`. The two-component \
             rows are safe in a way the nested \
             *tables* are not: `find_connection` matches the whole path \
             (`catalog.rs::path_matches`) where `find_table` keys on the last element alone, \
             so registering `nested_catalog.connection2` does not also make a bare \
             `connection2` resolve by accident",
            path.join("."),
        );
    }
    for path in [
        ["nested_catalog", "connection3"],
        ["nested_catalog", "$connection_default"],
    ] {
        assert!(
            matches!(catalog.find_connection(&path), Err(CatalogError::NotFound)),
            "`{}` is a top-level connection upstream does **not** also add to \
             `nested_catalog` — that catalog gets connection1, connection2 and \
             NestedConnection and nothing else (sample_catalog_impl.cc:3283-3289). Supplying \
             it here would resolve a path upstream reports missing, which is the divergence \
             this fixture exists to avoid",
            path.join("."),
        );
    }
}

#[test]
fn graph_fixtures_preserve_reordered_nonkey_and_extended_endpoint_columns() {
    let catalog = sample_catalog();
    for (
        graph_name,
        edge_name,
        node_key,
        edge_key,
        source_edge,
        source_node,
        destination_edge,
        destination_node,
    ) in [
        (
            "aml_multi",
            "Relation",
            vec![0, 2],
            vec![0, 1, 3],
            vec![0, 2],
            vec![0, 1],
            vec![1, 2],
            vec![0, 1],
        ),
        (
            "aml_composite_key",
            "CompositeKeyRelation",
            vec![0, 1],
            vec![0, 1, 2],
            vec![2, 0],
            vec![1, 0],
            vec![1, 2],
            vec![0, 1],
        ),
        (
            "aml_composite_key",
            "RelatesByValue",
            vec![0, 1],
            vec![0, 1, 2],
            vec![2, 0],
            vec![1, 0],
            vec![1, 2, 3],
            vec![0, 1, 2],
        ),
    ] {
        let graph = Catalog::find_property_graph(&catalog, &[graph_name]).unwrap();
        let edge = graph
            .edge_tables()
            .iter()
            .find(|table| table.name() == edge_name)
            .unwrap();
        assert_eq!(edge.element().key_columns(), edge_key);
        assert_eq!(edge.source().node_table().element().key_columns(), node_key);
        assert_eq!(edge.source().edge_columns(), source_edge);
        assert_eq!(edge.source().node_columns(), source_node);
        assert_eq!(edge.destination().edge_columns(), destination_edge);
        assert_eq!(
            edge.destination().node_columns(),
            destination_node,
            "LoadMultiSrcDstEdgePropertyGraphs and LoadCompositeKeyPropertyGraphs in sample_catalog_impl.cc deliberately distinguish endpoint references from graph element keys"
        );
    }
}

#[test]
fn every_type_upstream_adds_by_name_resolves_under_both_spellings() {
    let catalog = sample_catalog();
    let registered = sample_types_added_by_name();
    for (name, ty) in &registered {
        let split: Vec<&str> = name.split('.').collect();
        assert_eq!(
            (
                Catalog::find_type(&catalog, &[*name]),
                Catalog::find_type(&catalog, &split)
            ),
            (Ok(ty.clone()), Ok(ty.clone())),
            "`{name}` must resolve to the registered type as both one identifier and a dotted \
             path. Type equality matters: INT64AliasType is INT64 itself, not a named wrapper.",
        );
    }
    assert_eq!(
        registered.len(),
        3,
        "`AnotherTestStruct` is a fourth `AddType` (sample_catalog_impl.cc:2925) and is \
         absent: upstream registers `struct_TestStruct` under it rather than the \
         `STRUCT<K INT32, v BYTES>` built immediately before it. No analyzer corpus case names \
         it, so the fixture does not model this ambiguous registration.",
    );
}

#[test]
fn modelled_measure_tables_carry_result_types_rather_than_definitions() {
    let catalog = sample_catalog();
    for (table, measures) in [
        ("MeasureTable_SingleKey", 10),
        ("MeasureTable_TwoKeys", 8),
        ("MeasureTable_DifferentNames", 1),
    ] {
        assert!(
            UNMODELLED_TABLES
                .iter()
                .all(|omission| omission.name != table)
        );
        let columns = catalog
            .find_table(&[table])
            .unwrap_or_else(|_| panic!("{table} is modelled"))
            .columns()
            .iter()
            .filter(|column| matches!(column.ty(), Type::Measure(_)))
            .count();
        assert_eq!(
            columns, measures,
            "{table}: the analyzer tier compares the tree from before the measure type \
             rewriter, which depends on a measure's result type and not its definition. BigQuery \
             accepts the corpus queries over GRAPH_EXPAND measures of the same result types, \
             including stand-ins for the COUNT(*) and GROUP BY definitions it refuses to declare \
             (dry runs over sq_run_measures_20261107.mg, bigquerytest-503519, 2026-11-07 and \
             2026-11-08)",
        );
    }
}

#[test]
fn unmodelled_measure_tables_are_not_an_absent_bigquery_type() {
    let fixtures = [
        "MeasureTable_NoRowIdentity",
        "MeasureTable_NonGroupableRowIdentity",
        "MeasureTable_WithPseudoColumns",
        "MeasureTable_WithSubqueryMeasureExprs",
        "MeasureTable_WithUdfs",
        "MeasureTable_WithTemplatedUdfs",
        "StructValueTable_WithMeasures",
        "Int64ValueTable_WithMeasures",
        "MeasureTable_WithRewritableExprs",
        "MeasureTable_ComplexExprs",
        "MeasureTable_WithUdas",
        "MeasureTable_SalesFacts",
        "MeasureTable_NoTableKey",
        "MeasureTable_ColumnEmptyRowIdentities",
        "MeasureTable_ColumnInvalidRowIdentityIndex",
        "MeasureTable_ColumnNonGroupableRowIdentity",
    ];
    for name in fixtures {
        let fixture = UNMODELLED_TABLES
            .iter()
            .find(|fixture| fixture.name == name)
            .expect("the inventoried fixture is not transcribed yet");
        assert_eq!(
            fixture.blocker,
            Blocker::StillToBuild,
            "{name}: executed graph measure creation and AGG probes establish a real BigQuery \
             type; a catalog fixture's broader stored-column or aggregate capabilities need \
             a separate applicability audit (gql/schema-statements/measure-properties.yml)",
        );
    }
    assert_eq!(
        UNMODELLED_TABLES
            .iter()
            .find(|fixture| fixture.name == "KitchenSinkValueTable_WithMeasures")
            .unwrap()
            .blocker,
        Blocker::BigQueryLacksTheType,
        "the twentieth measure fixture has a PROTO row, independently of its measure columns",
    );
}

#[test]
fn every_omission_out_of_bigquerys_reach_is_counted() {
    let lists: [(&str, &[Omission]); 6] = [
        ("tables", UNMODELLED_TABLES),
        ("types", UNMODELLED_TYPES),
        ("functions", UNMODELLED_FUNCTIONS),
        ("table-valued functions", UNMODELLED_TABLE_VALUED_FUNCTIONS),
        ("property graphs", UNMODELLED_PROPERTY_GRAPHS),
        ("constants", UNMODELLED_CONSTANTS),
    ];
    let count = |list: &[Omission], blocker: Blocker| {
        list.iter()
            .filter(|omission| omission.blocker == blocker)
            .count()
    };
    let census: Vec<(&str, usize, usize)> = lists
        .iter()
        .map(|(what, list)| {
            (
                *what,
                count(list, Blocker::BigQueryLacksTheType),
                count(list, Blocker::BigQueryLacksTheCapability),
            )
        })
        .collect();
    assert_eq!(
        census,
        [
            ("tables", 29, 4),
            ("types", 21, 0),
            ("functions", 10, 5),
            ("table-valued functions", 13, 1),
            ("property graphs", 0, 3),
            ("constants", 3, 3),
        ],
        "each of these rows takes its cases out of the denominator entirely, so the counts are \
         pinned rather than left to drift: moving one is a claim about what BigQuery has, and \
         belongs in a commit that says which object moved and what the service answered for it. \
         The two columns are the two arguments and are counted apart so that neither can absorb \
         the other silently — a type the service has no name for (a proto, an enum, a MAP, a \
         VARIANT), and a catalog capability it has no counterpart for at all. The property graphs' \
         capability column is the three graphs with DYNAMIC LABEL and DYNAMIC PROPERTIES, which \
         BigQuery's CREATE PROPERTY GRAPH refuses (see `GRAPH_DYNAMIC`); `aml_dml` stays one this \
         fixture has not transcribed, not one BigQuery could not be asked about. The tables' capability column contains `KeyValueLazy` \
         and `KeyValueFindOnly`, whose `ColumnListMode` makes upstream hand back a ROW-typed value \
         table (see `LAZY_COLUMN_LIST_MODE`), and `AsStructView` and `AsScalarView`, whose stored \
         value-table definitions BigQuery rejects (see `VALUE_TABLE_VIEW`). The constants' is the three \
         sub-catalogs whose names start a catalog path to a constant. The functions' is the five \
         with aliased arguments (`ARGUMENT_ALIAS`, `nested_catalog.fn_for_argument_alias` among \
         them). The table-valued functions' is the one lambda-taking TVF \
         (`TVF_LAMBDA_ARGUMENT`). The lambda-taking scalar functions are not in it: BigQuery's \
         ARRAY_TRANSFORM declares a FUNCTION-typed argument (`LAMBDA_SIGNATURE`)",
    );
    assert_eq!(
        count(UNMODELLED_CONSTANTS, Blocker::StillToBuild),
        0,
        "`Unrecognized name` has no gap reason, because it also reports columns: a constant \
         still to build would leave its rows charged to the port as ordinary comparisons \
         rather than on the catalog worklist",
    );
}

#[test]
fn the_deprecation_warning_tvfs_are_registered_with_the_shape_upstream_gives_them() {
    let catalog = sample_catalog();
    let name = "tvf_one_relation_arg_output_schema_is_input_schema_deprecation";
    let found = catalog
        .find_table_valued_function(&[name])
        .expect("the one deprecation-warning TVF nothing else blocks is supplied");
    assert_eq!(
        found.signatures(),
        [TableValuedFunctionSignature {
            arguments: vec![TableValuedFunctionArgument::any_relation()],
            result: TableValuedFunctionResult::AnyRelation,
        }],
        "upstream builds {name} as an ordinary `ForwardInputSchemaToOutputSchemaTVF` over one ANY \
         TABLE with `SetAdditionalDeprecationWarnings` on top \
         (`testdata/sample_catalog_impl.cc:11051-11060`). The warnings are deliberately not \
         modelled, because **no BigQuery observation distinguishes a signature that carries them \
         from one that does not**. Measured 2026-08-10 on bigquerytest-503519 with the one \
         statement upstream attaches a warning to unconditionally \
         (`analyzer/resolver_query.cc:1966-1968`, `DeprecationWarning::PIPE_WINDOW`, `The pipe \
         WINDOW operator is deprecated; Use EXTEND instead`): `FROM sq_scratch.sweep |> WINDOW \
         SUM(c_int64) OVER () AS w` is accepted, and its dry-run reply carries key for key what a \
         dry run of `SELECT 1` carries — no `errors` array and no warning field. Run for **real**, \
         the same statement answers `errors: null` and the job resource's `status` is \
         `{{\"state\": \"DONE\"}}` with no `errors` list, so the warning is absent from the one \
         place a dry run has no field for. Growing `TableValuedFunctionSignature` a \
         deprecation-warning field would therefore be building to match upstream's dump text \
         rather than the service. What that costs is visible and bounded: this name's case fails \
         on upstream's ` (1 deprecation warning)` trailer on the `+-tvf=` line and on the \
         `DEPRECATION WARNING:` block under the tree, a known dump-text divergence carried in \
         `data/analyzer/cases.txt` rather than excused, and the trailer is the one thing \
         `every_transcribed_tvf_signature_is_the_one_the_corpus_records` folds away",
    );
    for apart in TVFS_DECLARING_TABLE_OF_NOTHING_AND_RETURNING_TWO_COLUMNS {
        let found = catalog
            .find_table_valued_function(&[apart])
            .unwrap_or_else(|error| panic!("`{apart}` should be in the fixture: {error}"));
        assert_eq!(
            found.signatures(),
            [TableValuedFunctionSignature {
                arguments: Vec::new(),
                result: TableValuedFunctionResult::RelationWithSchema(Vec::new()),
            }],
            "{apart}'s catalog signature is the `() -> TABLE<>` upstream declares and nothing \
             else — supplying the two columns here instead would spell a signature upstream never \
             declared, under upstream's name, which is what \
             `every_transcribed_tvf_signature_is_the_one_the_corpus_records` reads",
        );
        let fixed = found
            .as_any()
            .downcast_ref::<SimpleTableValuedFunction>()
            .expect("upstream builds all three as FixedOutputSchemaTVF");
        assert_eq!(
            fixed.output(),
            &TableValuedFunctionOutput::Fixed(column_bool_and_bytes()),
            "{apart} hands every call `output_schema_two_types` whatever its signature declares, \
             which is the second member `FixedOutputSchemaTVF` keeps and \
             `FixedOutputSchemaTVF::Resolve` reads instead of `concrete_signature` \
             (`public/table_valued_function.cc:680-697`). Collapsing the two would answer \
             `SELECT * would expand to zero columns` on every one of these names' recordings",
        );
    }
}

#[test]
fn every_supplied_sample_function_is_reachable_under_the_name_the_corpus_writes() {
    let catalog = sample_catalog();
    let supplied: Vec<(String, FunctionKind)> = sample_functions()
        .iter()
        .map(|function| (function.name_path().join("."), function.kind()))
        .collect();
    assert_eq!(
        supplied.len(),
        59,
        "a count says one of the sample-catalog functions was dropped while editing: 21 direct \
         `sample_functions` signatures, 21 scalar SQL functions, four SQL aggregate functions, \
         eight other concrete catalog functions, the volatile scalar function, and the four \
         windowed `afn_` functions",
    );
    for (name, kind) in &supplied {
        let found = catalog
            .find_function(&[name.as_str()])
            .unwrap_or_else(|error| panic!("`{name}` should be in the fixture: {error}"));
        assert_eq!(found.name_path(), [name.clone()].as_slice());
        assert_eq!(
            found.kind(),
            *kind,
            "the fixture keeps the scalar/aggregate distinction upstream's catalog declares",
        );
    }
    for written in ["FN_ON_DATE", "fn_on_bool", "Fn_Overloaded_Bytes_And_Time"] {
        assert!(
            catalog.find_function(&[written]).is_ok(),
            "a corpus case writes the name in its own case — `fn_on_DATE` is upstream's own \
             spelling in coercion.test for a function registered as `fn_on_date` — so the \
             lookup this fixture is read through has to be case-insensitive",
        );
    }
}

#[test]
fn nested_collation_fixture_preserves_upstream_field_paths() {
    use crate::reference::dump::collation_debug_string;

    let catalog = sample_catalog();
    let table = catalog.find_table(&["ComplexCollatedTable"]).unwrap();
    let actual: Vec<_> = table
        .columns()
        .iter()
        .map(|column| {
            (
                column.name(),
                column.ty().debug_string(),
                collation_debug_string(column.collation()),
            )
        })
        .collect();
    let expected = [
        ("string_no_collation", "STRING", "_"),
        (
            "array_of_struct_ci",
            "ARRAY<STRUCT<a BOOL, b STRING>>",
            "[[_,und:ci]]",
        ),
        (
            "struct_with_array_of_struct_ci",
            "STRUCT<a INT32, b ARRAY<STRUCT<a BOOL, b STRING>>>",
            "[_,[[_,und:ci]]]",
        ),
        (
            "struct_of_struct_ci",
            "STRUCT<c INT32, d STRUCT<a INT32, b STRING>>",
            "[_,[_,und:ci]]",
        ),
        (
            "struct_with_string_ci_binary",
            "STRUCT<a STRING, b STRING>",
            "[und:ci,binary]",
        ),
        (
            "struct_of_double_and_string_ci_and_array_ci",
            "STRUCT<a DOUBLE, b STRING, c ARRAY<STRING>>",
            "[_,und:ci,[und:ci]]",
        ),
    ];
    assert_eq!(
        actual,
        expected.map(|(name, ty, collation)| (name, ty.to_string(), collation.to_string())),
        "sample_catalog_impl.cc's LoadCollatedTables declares these six columns in order; \
         INT32 and the collation named binary are reference metadata, not SQL types or \
         collation names enabled on BigQuery",
    );
}

#[test]
fn anonymous_pseudo_columns_stay_outside_named_and_star_projections() {
    let catalog = sample_catalog();
    let table = catalog.find_table(&["AnonymousPseudoColumn"]).unwrap();
    assert_eq!(table.columns().len(), 2);
    let anonymous = &table.columns()[1];
    assert_eq!(anonymous.name(), "");
    assert_eq!(anonymous.ty(), &Type::String);
    assert!(anonymous.is_pseudo_column());
    for sql in [
        "SELECT key FROM AnonymousPseudoColumn",
        "SELECT * FROM AnonymousPseudoColumn",
        "SELECT p.* FROM AnonymousPseudoColumn AS p",
    ] {
        let analysis = bigquerysql::analyze(sql, &catalog).unwrap();
        let bigquerysql::resolved::Statement::Query(query) = analysis.statement() else {
            panic!("a table read must be a query");
        };
        assert_eq!(query.output_columns.len(), 1, "{sql}");
        assert_eq!(query.output_columns[0].name.as_ref(), "key", "{sql}");
        assert_eq!(query.output_columns[0].column.ty, Type::Int32, "{sql}");
    }
    for sql in [
        "SELECT `$col2` FROM AnonymousPseudoColumn",
        "SELECT p.`$col2` FROM AnonymousPseudoColumn AS p",
    ] {
        assert!(bigquerysql::analyze(sql, &catalog).is_err(), "{sql}");
    }
}

#[test]
fn nested_table_aliases_share_identity_only_at_registered_paths() {
    let catalog = sample_catalog();
    let original = catalog.find_table(&["KeyValue"]).unwrap();
    for path in [
        vec!["nested_catalog", "NestedKeyValue"],
        vec!["NESTED_CATALOG", "nestedkeyvalue"],
        vec!["recursive_catalog", "nested_catalog", "NestedKeyValue"],
        vec![
            "recursive_catalog",
            "recursive_catalog",
            "nested_catalog",
            "NestedKeyValue",
        ],
    ] {
        let alias = catalog.find_table(&path).unwrap();
        assert!(
            Arc::ptr_eq(&original, &alias),
            "LoadNestedCatalogs registers the existing KeyValue object at {path:?}",
        );
        assert_eq!(alias.name(), "KeyValue");
    }
    for path in [
        vec!["NestedKeyValue"],
        vec!["nested_catalog.NestedKeyValue"],
        vec!["recursive_catalog", "nested_catalog.NestedKeyValue"],
        vec!["other_catalog", "NestedKeyValue"],
        vec!["nested_catalog", "other_catalog", "NestedKeyValue"],
        vec!["recursive_catalog", "NestedKeyValue"],
        vec!["recursive_catalog", "bad name", "NestedKeyValue"],
    ] {
        assert!(
            matches!(catalog.find_table(&path), Err(CatalogError::NotFound)),
            "a nested table alias must not leak to an unregistered path: {path:?}",
        );
    }
}

#[test]
fn nested_table_aliases_bind_the_written_range_name() {
    let catalog = sample_catalog();
    for sql in [
        "SELECT NestedKeyValue.Key FROM nested_catalog.NestedKeyValue",
        "SELECT k.Key FROM nested_catalog.NestedKeyValue AS k",
        "SELECT NestedKeyValue.Key FROM recursive_catalog.recursive_catalog.nested_catalog.NestedKeyValue",
    ] {
        let analysis = bigquerysql::analyze(sql, &catalog).unwrap();
        let bigquerysql::resolved::Statement::Query(query) = analysis.statement() else {
            panic!("a table read must be a query");
        };
        assert_eq!(query.output_columns.len(), 1);
        let column = &query.output_columns[0].column;
        assert_eq!(column.ty, Type::Int64);
        assert_eq!(column.table_name.as_ref(), "KeyValue");
    }
    assert!(
        bigquerysql::analyze(
            "SELECT KeyValue.Key FROM nested_catalog.NestedKeyValue",
            &catalog
        )
        .is_err()
    );
}

#[test]
fn sample_views_keep_their_analyzed_output_schema_and_view_category() {
    let catalog = sample_catalog();
    for (name, body) in [
        ("TwoIntsView", "SELECT 1 a, 2 b"),
        (
            "UnprojectedColumnView",
            "SELECT a, b FROM (SELECT 1 AS a, 2 AS b, 3 AS c)",
        ),
        ("ColumnListView", "SELECT 1 AS a, 2 AS b"),
        ("CteView", "WITH t AS (SELECT 1 a, 2 b) SELECT * FROM t"),
        ("OneStructView", "SELECT STRUCT(1 AS a, 2 AS b) AS ab"),
        ("OneScalarView", "SELECT '123' AS ab"),
        (
            "ScanTableView",
            "SELECT key AS a, value AS b FROM TwoIntegers",
        ),
        ("ScanViewView", "SELECT a, 'b' AS b FROM ScanTableView"),
        ("UnspecifiedRightsView", "SELECT 1 AS a"),
        ("DefinerRightsView", "SELECT 1 AS a, 'x' AS b, false AS c"),
    ] {
        let view = catalog.find_table(&[name]).unwrap();
        assert_eq!(view.kind(), Some(TableKind::View), "{name}");
        let analysis = bigquerysql::analyze(body, &catalog).unwrap();
        let bigquerysql::resolved::Statement::Query(query) = analysis.statement() else {
            panic!("a sample view body must be a query");
        };
        assert_eq!(
            view.columns()
                .iter()
                .map(|column| (column.name(), column.ty()))
                .collect::<Vec<_>>(),
            query
                .output_columns
                .iter()
                .map(|column| (column.name.as_ref(), &column.column.ty))
                .collect::<Vec<_>>(),
            "{name}: the pre-rewrite analyzer recording scans the view schema; its inlined body belongs to the separate [REWRITTEN AST] section",
        );
    }
    assert_eq!(
        catalog.find_table(&["KeyValue"]).unwrap().kind(),
        Some(TableKind::BaseTable)
    );
}

#[test]
fn name_conflict_table_columns_resolve_before_the_unmodelled_constant_path() {
    let catalog = sample_catalog();
    for sql in [
        "SELECT a, name_conflict_field FROM name_conflict_table",
        "SELECT name_conflict_table.a, name_conflict_table.name_conflict_field FROM name_conflict_table",
        "SELECT t.a, t.name_conflict_field FROM name_conflict_table AS t",
    ] {
        let analysis = bigquerysql::analyze(sql, &catalog).unwrap();
        let bigquerysql::resolved::Statement::Query(query) = analysis.statement() else {
            panic!("a table read must be a query");
        };
        assert_eq!(query.output_columns.len(), 2);
        for column in &query.output_columns {
            assert_eq!(column.column.ty, Type::String);
            assert_eq!(column.column.table_name.as_ref(), "name_conflict_table");
        }
    }
}

#[test]
fn a_declined_constant_shares_a_table_name_only_where_its_why_says_so() {
    let catalog = sample_catalog();
    for Omission { name, why, .. } in UNMODELLED_CONSTANTS {
        let a_table = catalog.find_table(&[*name]).is_ok()
            || UNMODELLED_TABLES
                .iter()
                .any(|table| table.name.eq_ignore_ascii_case(name));
        assert_eq!(
            a_table,
            why.contains("also a table"),
            "{name}: `Unrecognized name` reports a range variable over a table as readily as \
             the first name of a constant path, so a declined name that is also a table says \
             so in its why, and one that is not does not ({why})",
        );
    }
}

#[test]
fn the_fixture_and_the_omission_list_do_not_overlap() {
    let catalog = sample_catalog();
    for Omission { name, why, .. } in UNMODELLED_TABLES {
        assert!(
            matches!(catalog.find_table(&[*name]), Err(CatalogError::NotFound)),
            "{name} is both supplied and listed as unmodelled ({why})",
        );
    }
    for Omission { name, why, .. } in UNMODELLED_FUNCTIONS {
        assert!(
            matches!(catalog.find_function(&[*name]), Err(CatalogError::NotFound)),
            "{name} is both supplied and listed as unmodelled ({why})",
        );
    }
    for Omission { name, why, .. } in UNMODELLED_PROPERTY_GRAPHS {
        assert!(
            matches!(
                catalog.find_property_graph(&[*name]),
                Err(CatalogError::NotFound)
            ),
            "{name} is both supplied and listed as unmodelled ({why})",
        );
    }
    for Omission { name, why, .. } in UNMODELLED_TABLE_VALUED_FUNCTIONS {
        assert!(
            matches!(
                catalog.find_table_valued_function(&[*name]),
                Err(CatalogError::NotFound)
            ),
            "{name} is both supplied and listed as unmodelled ({why})",
        );
    }
    for Omission { name, why, .. } in UNMODELLED_TYPES {
        let split: Vec<&str> = name.split('.').collect();
        assert!(
            matches!(catalog.find_type(&[*name]), Err(CatalogError::NotFound))
                && matches!(catalog.find_type(&split), Err(CatalogError::NotFound)),
            "{name} is both supplied and listed as unmodelled ({why}). Both a one-component \
             lookup and a dot-split path are tried: upstream registers a proto full name as a \
             single dotted key, while a query naming it writes a multi-component path, and a \
             fixture supplying either shape would otherwise slip past this check",
        );
    }
    for Omission { name, why, .. } in UNMODELLED_CONSTANTS {
        assert!(
            matches!(catalog.find_constant(&[*name]), Err(CatalogError::NotFound)),
            "{name} is both supplied and listed as unmodelled ({why})",
        );
    }
}

#[cfg(test)]
const AML_PROPERTY_BINDINGS: &[(&str, &str, &str)] = &[
    ("Person", "name", "name"),
    ("Person", "birthday", "birthday"),
    ("Person", "id", "id"),
    ("Person", "age", "age"),
    ("Person", "data", "data"),
    ("Account", "id", "id"),
    ("Account", "balance", "balance"),
    ("Syndicate", "syndicateId", "syndicateId"),
    ("Syndicate", "syndicateName", "syndicateName"),
    ("Syndicate", "syndicateData", "syndicateData"),
    ("PersonOwnAccount", "personId", "personId"),
    ("PersonOwnAccount", "accountId", "accountId"),
    ("Transfer", "accountId", "fromAccountId"),
    ("Transfer", "targetAccountId", "toAccountId"),
    ("Transfer", "amount", "amount"),
];

#[cfg(test)]
const AML_REBINDINGS: &[(&str, &str, &str)] = &[
    ("Transfer", "accountId", "fromAccountId"),
    ("Transfer", "targetAccountId", "toAccountId"),
];

#[cfg(test)]
const AML_KEY_COLUMNS: &[(&str, &[&str])] = &[
    ("Person", &["id"]),
    ("Account", &["id"]),
    ("Syndicate", &["syndicateId"]),
    ("PersonOwnAccount", &["personId", "accountId"]),
    ("Transfer", &["txnId", "fromAccountId", "toAccountId"]),
];

#[cfg(test)]
struct AmlEndpoint {
    edge_table: &'static str,
    is_source: bool,
    node_table: &'static str,
    edge_columns: &'static [&'static str],
    node_columns: &'static [&'static str],
}

#[cfg(test)]
const fn endpoint(
    edge_table: &'static str,
    is_source: bool,
    node_table: &'static str,
    edge_columns: &'static [&'static str],
    node_columns: &'static [&'static str],
) -> AmlEndpoint {
    AmlEndpoint {
        edge_table,
        is_source,
        node_table,
        edge_columns,
        node_columns,
    }
}

#[cfg(test)]
const AML_ENDPOINTS: &[AmlEndpoint] = &[
    endpoint("PersonOwnAccount", true, "Person", &["personId"], &["id"]),
    endpoint(
        "PersonOwnAccount",
        false,
        "Account",
        &["accountId"],
        &["id"],
    ),
    endpoint("Transfer", true, "Account", &["fromAccountId"], &["id"]),
    endpoint("Transfer", false, "Account", &["toAccountId"], &["id"]),
];

#[cfg(test)]
fn aml_graph() -> Arc<dyn PropertyGraph> {
    sample_catalog()
        .find_property_graph(&["aml"])
        .expect("the fixture registers the `aml` property graph")
}

#[cfg(test)]
fn aml_element(graph: &dyn PropertyGraph, name: &str) -> InstalledGraphElementTable {
    graph
        .find_node_table(name)
        .map(|node| node.element().clone())
        .or_else(|| graph.find_edge_table(name).map(|e| e.element().clone()))
        .unwrap_or_else(|| panic!("the `aml` graph has an element table named {name}"))
}

#[cfg(test)]
fn column_names(table: &InstalledGraphElementTable, offsets: &[usize]) -> Vec<String> {
    offsets
        .iter()
        .map(|at| table.input_table().columns()[*at].name().to_string())
        .collect()
}

#[test]
fn every_transcribed_aml_column_offset_selects_the_column_upstream_binds() {
    let graph = aml_graph();
    let mut listed: Vec<(&str, &str)> = Vec::new();
    for (element, property, column) in AML_PROPERTY_BINDINGS {
        let table = aml_element(graph.as_ref(), element);
        let definition = table
            .find_property_definition(property)
            .unwrap_or_else(|| panic!("{element} defines the property {property}"));
        let GraphPropertyValue::InputColumn(input_column) = definition.value() else {
            panic!("the fixture defines {element}.{property} over a plain column")
        };
        assert_eq!(
            column_names(&table, &[*input_column]),
            [(*column).to_string()],
            "the fixture's property definitions carry raw column offsets that real readers \
             consult — element-table construction type-checks each offset \
             (`bigquerysql/src/catalog/graph.rs`) and `graph_expand_table_columns` \
             (`bigquerysql/src/analyzer/tvf.rs`) derives schema from them — so \
             `{element}.{property}` must bind the base-table column `{column}` \
             (sample_catalog_impl.cc, LoadBasicAmlPropertyGraphImpl)",
        );
        listed.push((element, property));
    }
    let rebound: Vec<(&str, &str, &str)> = AML_PROPERTY_BINDINGS
        .iter()
        .filter(|(_, property, column)| property != column)
        .copied()
        .collect();
    assert_eq!(
        rebound, AML_REBINDINGS,
        "upstream deliberately binds two `Transfer` properties to differently named \
         columns (sample_catalog_impl.cc: accountId ← fromAccountId, targetAccountId ← \
         toAccountId) and rebinds nothing else, so a property name is otherwise its \
         column's name. A new disagreement is a transcription slip until this list says \
         it is not",
    );
    for (name, _) in AML_KEY_COLUMNS {
        let table = aml_element(graph.as_ref(), name);
        let covered = table
            .property_definitions()
            .iter()
            .map(|definition| definition.declaration().name())
            .all(|property| {
                listed
                    .iter()
                    .any(|(e, p)| e == name && p.eq_ignore_ascii_case(property))
            });
        assert!(
            covered && table.property_definitions().len() == count_listed(&listed, name),
            "AML_PROPERTY_BINDINGS must name every property definition on {name}, or a \
             definition could be added, dropped or rebound without this test noticing",
        );
    }
}

#[cfg(test)]
fn count_listed(listed: &[(&str, &str)], element: &str) -> usize {
    listed.iter().filter(|(e, _)| *e == element).count()
}

#[test]
fn every_transcribed_aml_key_and_endpoint_names_the_columns_upstream_names() {
    let graph = aml_graph();
    for (name, key) in AML_KEY_COLUMNS {
        let table = aml_element(graph.as_ref(), name);
        assert_eq!(
            column_names(&table, table.key_columns()),
            *key,
            "{name}'s key columns are offsets nothing in a MATCH query reads; upstream \
             declares them as {key:?} (sample_catalog_impl.cc, \
             LoadBasicAmlPropertyGraphImpl)",
        );
    }
    for AmlEndpoint {
        edge_table: name,
        is_source,
        node_table,
        edge_columns,
        node_columns,
    } in AML_ENDPOINTS
    {
        let edge = graph
            .find_edge_table(name)
            .unwrap_or_else(|| panic!("the `aml` graph has an edge table named {name}"));
        let end = if *is_source {
            edge.source()
        } else {
            edge.destination()
        };
        let which = if *is_source { "SOURCE" } else { "DESTINATION" };
        assert_eq!(
            end.node_table().name(),
            *node_table,
            "{name}'s {which} references the {node_table} node table",
        );
        assert_eq!(
            column_names(edge.element(), end.edge_columns()),
            *edge_columns,
            "an edge endpoint is two offset lists that only graph DML reads, so swapping \
             {name}'s SOURCE and DESTINATION leaves the whole corpus byte-identical. \
             Upstream joins {name}'s {which} on {edge_columns:?} \
             (sample_catalog_impl.cc, LoadBasicAmlPropertyGraphImpl)",
        );
        assert_eq!(
            column_names(end.node_table().element(), end.node_columns()),
            *node_columns,
            "{name}'s {which} meets {node_table} on {node_columns:?}",
        );
    }
}

#[test]
fn a_name_googlesql_answers_without_the_sample_catalog_is_never_declined() {
    let declined = |list: &[Omission], name: &str| {
        list.iter()
            .any(|omission| omission.name.eq_ignore_ascii_case(name))
    };
    for name in ["vector_search", "tumble", "hop"] {
        assert!(
            !declined(UNMODELLED_TABLE_VALUED_FUNCTIONS, name),
            "`{name}` is a GoogleSQL *builtin* TVF (`common/builtin_tvfs.cc` for \
             vector_search, `common/builtin_function_time_series.cc` for tumble and hop) \
             that sample_catalog_impl.cc never registers, and the corpus records it \
             resolving — BigQuery has VECTOR_SEARCH too. Declining it would misclassify \
             missing builtin support as a catalog fixture gap.",
        );
    }
    for name in ["amt", "unknown"] {
        assert!(
            !declined(UNMODELLED_PROPERTY_GRAPHS, name),
            "upstream reports `{name}` missing itself (`Property graph not found: amt; Did \
             you mean aml?`, where BigQuery answers `Not found: Property graph \
             bigquerytest-503519:sq_scratch.amt`), so a case that answers differently is \
             measuring this port's message, not the fixture's contents",
        );
    }
    for name in [
        "int32",
        "INT32",
        "uint32",
        "uint64",
        "float",
        "double",
        "FLOAT32",
        "UUID",
        "VECTOR",
        "ROUNDING_MODE",
        "MEASURE",
        "TOKENLIST",
    ] {
        assert!(
            !declined(UNMODELLED_TYPES, name),
            "`{name}` is not a sample-catalog omission. Simple builtin types come from \
             SimpleTypeNameInfoMap (public/types/simple_type.cc); ROUNDING_MODE and VECTOR \
             come from builtin function registration. Product modes and language features \
             govern their availability. MEASURE is not a spellable simple type name. \
             Classifying these as fixture debt hides frontend gaps",
        );
    }
}

#[test]
fn no_declined_function_name_is_one_this_port_ships_as_a_builtin() {
    let empty = SimpleCatalog::new();
    let resolved: Vec<&str> = UNMODELLED_FUNCTIONS
        .iter()
        .filter(|Omission { name, .. }| {
            !matches!(bigquerysql::analyze(&format!("select {name}()"), &empty),
                Err(e) if e.upstream_string().starts_with("ERROR: Function not found: "))
        })
        .map(|omission| omission.name)
        .collect();
    assert!(
        resolved.is_empty(),
        "omitted sample-catalog functions must answer `Function not found` against an empty \
         catalog. A different answer may indicate a builtin or an incorrect rejection, \
         neither of which is a fixture gap: {resolved:?}",
    );
}

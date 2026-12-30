use crate::schema::table;
use bigquerysql::catalog::{
    SimpleTableValuedFunction, TableKind, TableValuedFunctionArgument as Argument,
    TableValuedFunctionArgumentKind as Kind, TableValuedFunctionResult as TableResult,
    TableValuedFunctionSignature as Signature,
};
use bigquerysql::resolved as r;
use bigquerysql::types::StructField;
use bigquerysql::{Column, ErrorKind, SimpleCatalog, SimpleTable, Type, parse};

pub(crate) fn catalog() -> SimpleCatalog {
    let any_table = || Argument::new(Kind::AnyRelation);
    let int64 = || Argument::positional(Type::Int64);
    let named = |name: &str| Argument::scalar(name, Type::Int64);
    let shaped =
        |columns: &[(&str, Type)]| Argument::new(Kind::RelationWithSchema(schema(columns)));
    let two = || Some(r::Value::Int64(2));
    let key_value = [("Key", Type::Int64), ("Value", Type::String)];
    let bool_and_bytes = [("column_bool", Type::Bool), ("column_bytes", Type::Bytes)];
    let collatable = collatable();
    let out = [("out", Type::Int64)];
    let field = |name| StructField::named(name, Type::Int64);
    let one_struct = [("", Type::Struct(vec![field("a"), field("b")].into()))];

    let mut catalog = SimpleCatalog::new()
        .with_connection("$connection_default")
        .with_table(SimpleTable::new("KeyValue", schema(&key_value)))
        .with_model("nested_catalog.OneDoubleModel")
        .with_connection("nested_catalog.NestedConnection")
        .with_table(SimpleTable {
            embedded_columns: vec!["text".to_owned()],
            ..table(
                "documents",
                "text STRING, embedding STRUCT<result ARRAY<FLOAT64>, status STRING>",
            )
        })
        .with_table(SimpleTable {
            is_external_object_table: true,
            ..table("objects", "uri STRING, size INT64")
        })
        .with_table(SimpleTable {
            kind: TableKind::View,
            ..table("a_view", "x INT64, v ARRAY<FLOAT64>")
        })
        .with_table_valued_function(fixed("AsWritten", vec![any_table().with_name("t")], &out))
        .with_table_valued_function(SimpleTableValuedFunction {
            output_columns: schema(&bool_and_bytes),
            ..fixed("declares_no_columns", Vec::new(), &[])
        });
    for (name, arguments, output) in [
        (
            "tvf_one_relation_arg_with_fixed_output",
            vec![any_table()],
            &bool_and_bytes[..],
        ),
        (
            "ScalarArgsOfCollatableTypes",
            collatable
                .iter()
                .map(|(name, ty)| Argument::scalar(*name, ty.clone()))
                .collect(),
            &collatable,
        ),
        (
            "named_relation_arg",
            vec![any_table().with_name("table")],
            &out,
        ),
        ("key_value_shaped", vec![shaped(&key_value)], &out),
        (
            "score_shaped",
            vec![shaped(&[("Score", Type::Float64)])],
            &out,
        ),
        ("scalar_only", vec![int64()], &out),
        ("one_value", Vec::new(), &[("", Type::Int64)]),
        ("one_struct", Vec::new(), &one_struct),
        (
            "positional_only",
            vec![named("value").positional_only()],
            &out,
        ),
        ("named_only", vec![named("value").named_only()], &out),
        (
            "optional_scalars",
            vec![
                named("lo"),
                named("hi").optional(two()),
                named("finish").optional(two()),
            ],
            &out,
        ),
        (
            "relation_and_optional_scalar",
            vec![any_table(), int64().optional(two())],
            &out,
        ),
    ] {
        catalog = catalog.with_table_valued_function(fixed(name, arguments, output));
    }
    for (name, appended) in [
        ("forward_input", &[][..]),
        (
            "tvf_append_columns",
            &[
                ("append_col_int64", Type::Int64),
                ("append_col_string", Type::String),
            ],
        ),
    ] {
        let signature = Signature {
            arguments: vec![any_table()],
            result: TableResult::AnyRelation,
        };
        catalog = catalog.with_table_valued_function(SimpleTableValuedFunction {
            output_columns: schema(appended),
            ..SimpleTableValuedFunction::new([name], signature)
        });
    }
    catalog
}

fn schema(columns: &[(&str, Type)]) -> Vec<Column> {
    let column = |(name, ty): &(&str, Type)| Column::new(*name, ty.clone());
    columns.iter().map(column).collect()
}

fn collatable() -> [(&'static str, Type); 3] {
    let field = |ty| StructField { name: None, ty };
    [
        ("arg0", Type::String),
        ("arg1", Type::Array(Type::String.into())),
        (
            "arg2",
            Type::Struct(vec![field(Type::String), field(Type::Int64)].into()),
        ),
    ]
}

fn fixed(
    name: &str,
    arguments: Vec<Argument>,
    output: &[(&str, Type)],
) -> SimpleTableValuedFunction {
    let signature = Signature {
        arguments,
        result: TableResult::RelationWithSchema(schema(output)),
    };
    SimpleTableValuedFunction::new([name], signature)
}

#[test]
fn nested_relation_arguments_are_bounded_by_the_parsers_depth_guard() {
    // The depth guard, not the byte budget, must refuse the chain, or acceptance would
    // depend on the build profile.
    crate::stack_budget::on_the_parser_stack_budget(|| {
        let mut deep = String::from("SELECT * FROM KeyValue");
        for _ in 0..600 {
            deep = format!("tvf_one_relation_arg_with_fixed_output(TABLE {deep})");
        }
        let error = parse(&format!("SELECT * FROM {deep}")).expect_err("too deep");
        assert_eq!(error.kind(), ErrorKind::Parse, "{error:?}");
    });
}

use super::analyzed_against;
use crate::schema::{columns, table};
use bigquerysql::catalog::{
    SimpleConnection, SimpleModel, SimpleTableValuedFunction, TableValuedFunction,
    TableValuedFunctionArgument as Argument, TableValuedFunctionOutput as Output,
    TableValuedFunctionResult as TableResult, TableValuedFunctionSignature as Signature,
};
use bigquerysql::resolved as r;
use bigquerysql::resolved::validate::{ViolationKind, validate};
use bigquerysql::resolved::visit::{NodeMut, VisitableMut as _};
use bigquerysql::types::StructField;
use bigquerysql::{Column, ErrorKind, SimpleCatalog, SimpleTable, Type, parse};

pub(crate) fn catalog() -> SimpleCatalog {
    let any_table = Argument::any_relation;
    let int64 = || Argument::positional(Type::Int64);
    let named = |name: &str| Argument::scalar(name, Type::Int64);
    let shaped = |columns: &[(&str, Type)]| Argument::relation_with_schema(schema(columns), false);
    let resolving = Argument::descriptor_resolving_names_from;
    let string = |value: &str| Some(r::Value::String(value.into()));
    let two = || Some(r::Value::Int64(2));
    let key_value = [("Key", Type::Int64), ("Value", Type::String)];
    let bool_and_bytes = [("column_bool", Type::Bool), ("column_bytes", Type::Bytes)];
    let collatable = collatable();
    let out = [("out", Type::Int64)];

    let mut catalog = SimpleCatalog::new()
        .with_table(SimpleTable::new("KeyValue", schema(&key_value)))
        .with_model(SimpleModel::new(["nested_catalog", "OneDoubleModel"]))
        .with_connection(SimpleConnection::new([
            "nested_catalog",
            "NestedConnection",
        ]))
        .with_table(
            SimpleTable::new(
                "documents",
                columns("text STRING, embedding STRUCT<result ARRAY<FLOAT64>, status STRING>"),
            )
            .with_vector_search_embedding("text", "embedding"),
        )
        .with_table(table("objects", "uri STRING, size INT64").external_object_table())
        .with_table_valued_function(fixed("AsWritten", vec![any_table().with_name("t")], &out))
        .with_table_valued_function(SimpleTableValuedFunction::new(
            ["declares_no_columns"],
            Signature {
                arguments: Vec::new(),
                result: TableResult::RelationWithSchema(Vec::new()),
            },
            Output::Fixed(schema(&bool_and_bytes)),
        ))
        .with_table_valued_function(HostFunction::new("appends_an_offset"))
        .with_table_valued_function(HostFunction::new("refuses_without_a_reason"));
    for (name, arguments, output) in [
        (
            "tvf_one_relation_arg_with_fixed_output",
            vec![any_table()],
            &bool_and_bytes[..],
        ),
        (
            "tvf_one_descriptor_resolved_names_one_relation_arg",
            vec![
                resolving(1),
                shaped(&[("int64a", Type::Int64), ("int64b", Type::Int64)]),
            ],
            &bool_and_bytes,
        ),
        (
            "tvf_one_relation_arg_one_descriptor_resolved_names",
            vec![shaped(&[("int64a", Type::Int64)]), resolving(0)],
            &bool_and_bytes,
        ),
        (
            "tvf_one_relation_arg_one_descriptor",
            vec![
                shaped(&[("int64a", Type::Int64)]),
                Argument::any_descriptor(),
            ],
            &bool_and_bytes,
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
            "key_value_shaped_taking_extras",
            vec![Argument::relation_with_schema(schema(&key_value), true)],
            &out,
        ),
        (
            "score_shaped",
            vec![shaped(&[("Score", Type::Float64)])],
            &out,
        ),
        ("scalar_only", vec![int64()], &out),
        (
            "takes_a_model",
            vec![
                any_table().with_name("table_arg"),
                Argument::any_model().with_name("model_arg"),
            ],
            &out,
        ),
        ("takes_a_connection", vec![Argument::any_connection()], &out),
        (
            "descriptor_over_a_scalar_slot",
            vec![int64(), resolving(0)],
            &out,
        ),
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
            "optional_relation_and_mode",
            vec![
                Argument::any_scalar().optional(None),
                any_table().with_name("input").optional(None),
                Argument::scalar("mode", Type::String)
                    .named_only()
                    .optional(string("default")),
            ],
            &out,
        ),
        (
            "optional_scalar_relation_model",
            vec![
                Argument::positional(Type::String).optional(None),
                any_table().optional(None),
                Argument::any_model().optional(None),
            ],
            &out,
        ),
        (
            "optional_named_only_relation",
            vec![any_table().with_name("input").named_only().optional(None)],
            &out,
        ),
        (
            "relation_and_optional_scalar",
            vec![any_table(), int64().optional(two())],
            &out,
        ),
        (
            "untyped_string_default",
            vec![Argument::any_scalar().optional(string("text"))],
            &out,
        ),
        (
            "mistyped_default",
            vec![int64().optional(string("text"))],
            &out,
        ),
        (
            "optional_model_and_mode",
            vec![
                Argument::any_model().optional(None),
                Argument::scalar("mode", Type::String).optional(None),
            ],
            &out,
        ),
        (
            "descriptor_of_an_optional_relation",
            vec![resolving(1), any_table().optional(None)],
            &out,
        ),
        (
            "relation_descriptor_optional_scalar",
            vec![any_table(), resolving(0), int64().optional(None)],
            &out,
        ),
    ] {
        catalog = catalog
            .with_table_valued_function(fixed(name, arguments, output).with_upper_case_sql_name());
    }
    for (name, output) in [
        ("forward_input", Output::ForwardInput),
        (
            "tvf_append_columns",
            Output::ForwardInputWithAppendedColumns(schema(&[
                ("append_col_int64", Type::Int64),
                ("append_col_string", Type::String),
            ])),
        ),
    ] {
        catalog = catalog.with_table_valued_function(
            SimpleTableValuedFunction::new([name], any_relation_to_any_relation(), output)
                .with_upper_case_sql_name(),
        );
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
    SimpleTableValuedFunction::new([name], signature, Output::Fixed(schema(output)))
}

fn any_relation_to_any_relation() -> Signature {
    Signature {
        arguments: vec![Argument::any_relation()],
        result: TableResult::AnyRelation,
    }
}

/// A function whose own code gives the output: its input and an `offset` column, or none for the
/// name `refuses_without_a_reason`.
#[derive(Debug)]
struct HostFunction {
    name_path: Vec<String>,
    signature: Signature,
}

impl HostFunction {
    fn new(name: &str) -> Self {
        Self {
            name_path: vec![name.to_owned()],
            signature: any_relation_to_any_relation(),
        }
    }
}

impl TableValuedFunction for HostFunction {
    fn name_path(&self) -> &[String] {
        &self.name_path
    }

    fn signature(&self) -> &Signature {
        &self.signature
    }

    fn uses_upper_case_sql_name(&self) -> bool {
        false
    }

    fn unsupported_call_reason(&self) -> Option<String> {
        None
    }

    fn resolve(&self, actual_arguments: &[r::ConcreteTvfArgument]) -> Option<Vec<Column>> {
        match actual_arguments {
            [r::ConcreteTvfArgument::Relation(input)]
                if self.name_path[0] == "appends_an_offset" =>
            {
                Some([&input[..], &[Column::new("offset", Type::Int64)]].concat())
            }
            _ => None,
        }
    }
}

#[test]
fn removing_a_required_or_defaulted_slot_invalidates_the_tree() {
    for sql in [
        "SELECT * FROM scalar_only(1)",
        "SELECT * FROM optional_scalars(1, 2, 3)",
    ] {
        let mut statement = analyzed_against(&catalog(), sql);
        statement.for_each_node_mut(|node| {
            if let NodeMut::Scan(r::Scan::Tvf(scan)) = node {
                scan.argument_list.pop();
                scan.signature.arguments.pop();
            }
        });
        let violations = validate(&statement);
        assert!(
            violations
                .iter()
                .any(|violation| violation.kind == ViolationKind::LengthMismatch),
            "for `{sql}`: {violations:?}"
        );
    }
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

#[test]
fn a_function_whose_output_contradicts_its_signature_cannot_be_built() {
    let any = Argument::any_relation;
    let columns = || schema(&[("a", Type::Int64)]);
    let twice = || schema(&[("a", Type::Int64), ("a", Type::String)]);
    let declared = || TableResult::RelationWithSchema(columns());
    let not_a_relation_first = vec![Argument::positional(Type::Int64), any()];
    let fixed_schema = vec![Argument::relation_with_schema(columns(), false)];
    let appended = Output::ForwardInputWithAppendedColumns;
    let forwarded = "f: a forwarded output needs a signature that takes a table first";
    for (path, arguments, result, output, message) in [
        (
            &[][..],
            vec![],
            declared(),
            Output::Fixed(columns()),
            "a TVF name path is never empty",
        ),
        (
            &["f"],
            vec![any()],
            TableResult::AnyRelation,
            Output::Fixed(columns()),
            "f: a fixed output needs a signature that returns a fixed schema",
        ),
        (
            &["f"],
            not_a_relation_first,
            TableResult::AnyRelation,
            Output::ForwardInput,
            forwarded,
        ),
        (
            &["f"],
            vec![any()],
            declared(),
            Output::ForwardInput,
            forwarded,
        ),
        (
            &["f"],
            vec![any()],
            TableResult::AnyRelation,
            appended(twice()),
            "f: appends the column a twice",
        ),
        (
            &["f"],
            fixed_schema,
            TableResult::AnyRelation,
            appended(columns()),
            "f: appended columns need a signature that takes a table of any schema first",
        ),
    ] {
        let signature = Signature { arguments, result };
        let built = std::panic::catch_unwind(|| {
            SimpleTableValuedFunction::new(path.iter().copied(), signature, output)
        });
        let panic = built.expect_err(message);
        let said = panic
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| panic.downcast_ref::<&str>().copied());
        assert!(
            said.is_some_and(|said| said.contains(message)),
            "{said:?} is not {message:?}"
        );
    }
}

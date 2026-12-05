use super::{analyzed_against, assert_well_formed};

use bigquerysql::resolved::visit::{Node, NodeMut, Visitable, VisitableMut};
use bigquerysql::{
    Column, Error, SimpleCatalog, SimpleTable, Type,
    catalog::{
        SimpleConnection, SimpleModel, SimpleTableValuedFunction, TableValuedFunction,
        TableValuedFunctionArgument, TableValuedFunctionOutput, TableValuedFunctionResult,
        TableValuedFunctionSignature,
    },
    resolved as r,
    types::{Collation, StructField},
};
use bigquerysql::{analyze, parse};

fn catalog() -> SimpleCatalog {
    let key_value_schema = || {
        vec![
            Column::new("Key", Type::Int64),
            Column::new("Value", Type::String),
        ]
    };
    SimpleCatalog::new()
        .with_table(SimpleTable::new("KeyValue", key_value_schema()))
        .with_table_valued_function(fixed_output(
            "tvf_one_relation_arg_with_fixed_output",
            vec![TableValuedFunctionArgument::any_relation()],
            bool_and_bytes_columns(),
        ))
        .with_table_valued_function(fixed_output(
            "named_relation_arg",
            vec![TableValuedFunctionArgument::any_relation().with_name("table")],
            one_int64_column(),
        ))
        .with_table_valued_function(fixed_output(
            "key_value_shaped",
            vec![TableValuedFunctionArgument::relation_with_schema(
                key_value_schema(),
                false,
            )],
            one_int64_column(),
        ))
        .with_table_valued_function(fixed_output(
            "key_value_shaped_taking_extras",
            vec![TableValuedFunctionArgument::relation_with_schema(
                key_value_schema(),
                true,
            )],
            one_int64_column(),
        ))
        .with_table_valued_function(fixed_output(
            "score_shaped",
            vec![TableValuedFunctionArgument::relation_with_schema(
                vec![Column::new("Score", Type::Float64)],
                false,
            )],
            one_int64_column(),
        ))
        .with_table_valued_function(fixed_output(
            "scalar_only",
            vec![TableValuedFunctionArgument::positional(Type::Int64)],
            one_int64_column(),
        ))
        .with_table_valued_function(fixed_output(
            "tvf_one_descriptor_resolved_names_one_relation_arg",
            vec![
                TableValuedFunctionArgument::descriptor_resolving_names_from(1),
                TableValuedFunctionArgument::relation_with_schema(
                    vec![
                        Column::new("int64a", Type::Int64),
                        Column::new("int64b", Type::Int64),
                    ],
                    false,
                ),
            ],
            bool_and_bytes_columns(),
        ))
        .with_table_valued_function(fixed_output(
            "tvf_one_relation_arg_one_descriptor_resolved_names",
            vec![
                TableValuedFunctionArgument::relation_with_schema(
                    vec![Column::new("int64a", Type::Int64)],
                    false,
                ),
                TableValuedFunctionArgument::descriptor_resolving_names_from(0),
            ],
            bool_and_bytes_columns(),
        ))
        .with_table_valued_function(fixed_output(
            "tvf_one_relation_arg_one_descriptor",
            vec![
                TableValuedFunctionArgument::relation_with_schema(
                    vec![Column::new("int64a", Type::Int64)],
                    false,
                ),
                TableValuedFunctionArgument::any_descriptor(),
            ],
            bool_and_bytes_columns(),
        ))
        .with_model(SimpleModel::new(["nested_catalog", "OneDoubleModel"]))
        .with_connection(SimpleConnection::new([
            "nested_catalog",
            "NestedConnection",
        ]))
        .with_table_valued_function(fixed_output(
            "takes_a_model",
            vec![
                TableValuedFunctionArgument::any_relation().with_name("table_arg"),
                TableValuedFunctionArgument::any_model().with_name("model_arg"),
            ],
            one_int64_column(),
        ))
        .with_table_valued_function(fixed_output(
            "takes_a_connection",
            vec![TableValuedFunctionArgument::any_connection()],
            one_int64_column(),
        ))
        .with_table_valued_function(fixed_output(
            "descriptor_over_a_scalar_slot",
            vec![
                TableValuedFunctionArgument::positional(Type::Int64),
                TableValuedFunctionArgument::descriptor_resolving_names_from(0),
            ],
            one_int64_column(),
        ))
        .with_table_valued_function(fixed_output(
            "ScalarArgWithCollatedOutputCols",
            vec![TableValuedFunctionArgument::scalar("arg0", Type::String)],
            collated_output_schema(),
        ))
        .with_table_valued_function(fixed_output(
            "ScalarArgsOfCollatableTypes",
            vec![
                TableValuedFunctionArgument::scalar("arg0", Type::String),
                TableValuedFunctionArgument::scalar("arg1", string_array()),
                TableValuedFunctionArgument::scalar("arg2", string_int64_struct()),
            ],
            vec![
                Column::new("arg0", Type::String),
                Column::new("arg1", string_array()),
                Column::new("arg2", string_int64_struct()),
            ],
        ))
        .with_table_valued_function(
            SimpleTableValuedFunction::new(
                ["forward_input"],
                vec![TableValuedFunctionSignature {
                    arguments: vec![TableValuedFunctionArgument::any_relation()],
                    result: TableValuedFunctionResult::AnyRelation,
                }],
                TableValuedFunctionOutput::ForwardInput,
            )
            .with_upper_case_sql_name(),
        )
        .with_table_valued_function(AppendsAnOffsetColumn::new())
        .with_table_valued_function(
            SimpleTableValuedFunction::new(
                ["tvf_append_columns"],
                vec![TableValuedFunctionSignature {
                    arguments: vec![TableValuedFunctionArgument::any_relation()],
                    result: TableValuedFunctionResult::AnyRelation,
                }],
                TableValuedFunctionOutput::ForwardInputWithAppendedColumns(vec![
                    Column::new("append_col_int64", Type::Int64),
                    Column::new("append_col_string", Type::String),
                ]),
            )
            .with_upper_case_sql_name(),
        )
        .with_table_valued_function(
            SimpleTableValuedFunction::new(
                ["tvf_append_no_column"],
                vec![TableValuedFunctionSignature {
                    arguments: vec![TableValuedFunctionArgument::any_relation()],
                    result: TableValuedFunctionResult::AnyRelation,
                }],
                TableValuedFunctionOutput::ForwardInputWithAppendedColumns(Vec::new()),
            )
            .with_upper_case_sql_name(),
        )
}

fn fixed_output(
    name: &str,
    arguments: Vec<TableValuedFunctionArgument>,
    output: Vec<Column>,
) -> SimpleTableValuedFunction {
    SimpleTableValuedFunction::new(
        [name],
        vec![TableValuedFunctionSignature {
            arguments,
            result: TableValuedFunctionResult::RelationWithSchema(output.clone()),
        }],
        TableValuedFunctionOutput::Fixed(output),
    )
    .with_upper_case_sql_name()
}

#[derive(Debug)]
struct AppendsAnOffsetColumn {
    name_path: Vec<String>,
    signatures: Vec<TableValuedFunctionSignature>,
}

impl AppendsAnOffsetColumn {
    fn new() -> Self {
        Self {
            name_path: vec!["appends_an_offset".to_owned()],
            signatures: vec![TableValuedFunctionSignature {
                arguments: vec![TableValuedFunctionArgument::any_relation()],
                result: TableValuedFunctionResult::AnyRelation,
            }],
        }
    }
}

impl TableValuedFunction for AppendsAnOffsetColumn {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn name_path(&self) -> &[String] {
        &self.name_path
    }

    fn signatures(&self) -> &[TableValuedFunctionSignature] {
        &self.signatures
    }

    fn uses_upper_case_sql_name(&self) -> bool {
        false
    }

    fn body_instantiation_not_ported(&self) -> Option<String> {
        None
    }

    fn resolve(
        &self,
        _matched_signature: &TableValuedFunctionSignature,
        actual_arguments: &[r::ConcreteTvfArgument],
    ) -> Result<Vec<Column>, String> {
        let r::ConcreteTvfArgument::Relation(columns) = &actual_arguments[0] else {
            panic!("the only signature declares a relation first, so the matcher fills it with one")
        };
        let mut schema = columns.clone();
        schema.push(Column::new("offset", Type::Int64));
        Ok(schema)
    }
}

fn string_array() -> Type {
    Type::Array(std::sync::Arc::new(Type::String))
}

fn string_int64_struct() -> Type {
    Type::Struct(
        vec![
            StructField {
                name: None,
                ty: Type::String,
            },
            StructField {
                name: None,
                ty: Type::Int64,
            },
        ]
        .into(),
    )
}

fn bool_and_bytes_columns() -> Vec<Column> {
    vec![
        Column::new("column_bool", Type::Bool),
        Column::new("column_bytes", Type::Bytes),
    ]
}

fn collated_output_schema() -> Vec<Column> {
    let string_array = Type::Array(std::sync::Arc::new(Type::String));
    vec![
        Column::new("col_ci", Type::String).with_collation(Collation::UndCi),
        Column::new("col_array_ci", string_array.clone())
            .with_collation(Collation::Children(vec![Collation::UndCi].into())),
        Column::new(
            "col_struct_ci",
            Type::Struct(
                vec![
                    StructField {
                        name: None,
                        ty: string_array,
                    },
                    StructField {
                        name: None,
                        ty: Type::Int64,
                    },
                ]
                .into(),
            ),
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

fn analyzed(sql: &str) -> r::Statement {
    analyzed_against(&catalog(), sql)
}

fn rejection(sql: &str) -> String {
    match analyze(sql, &catalog()) {
        Ok(analysis) => panic!(
            "`{sql}` should be rejected, and resolved to:\n{}",
            analysis.into_statement().debug_string()
        ),
        Err(error) => error.upstream_string(),
    }
}

fn concrete_relation(argument: &r::ConcreteTvfArgument) -> &Vec<Column> {
    match argument {
        r::ConcreteTvfArgument::Relation(columns) => columns,
        other => panic!("expected a concrete relation argument, got {other:?}"),
    }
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
fn optional_catalog_arguments_keep_named_slots_and_materialize_defaults() {
    let catalog = catalog().with_table_valued_function(fixed_output(
        "optional_inputs",
        vec![
            TableValuedFunctionArgument::any_scalar().optional(None),
            TableValuedFunctionArgument::any_relation()
                .with_name("input")
                .optional(None),
            TableValuedFunctionArgument::scalar("mode", Type::String)
                .named_only()
                .optional(Some(r::Value::String("default".into()))),
        ],
        one_int64_column(),
    ));
    for (sql, relation_present, mode) in [
        ("SELECT * FROM optional_inputs()", false, "default"),
        (
            "SELECT * FROM optional_inputs(input => (SELECT * FROM KeyValue))",
            true,
            "default",
        ),
        (
            "SELECT * FROM optional_inputs(mode => 'chosen')",
            false,
            "chosen",
        ),
    ] {
        let statement = analyzed_against(&catalog, sql);
        let scan = tvf_scan(&statement);
        assert!(matches!(
            scan.argument_list[0],
            r::TvfArgument::Expr(r::Expr::Literal {
                value: r::Value::Null,
                ty: Type::Int64,
                has_explicit_type: false,
                ..
            })
        ));
        assert_eq!(
            matches!(scan.argument_list[1], r::TvfArgument::Relation(_)),
            relation_present
        );
        assert_eq!(
            matches!(scan.argument_list[1], r::TvfArgument::Omitted),
            !relation_present
        );
        assert!(
            matches!(&scan.argument_list[2], r::TvfArgument::Expr(r::Expr::Literal {
            value: r::Value::String(value), ..
        }) if value == mode)
        );
    }
}

#[test]
fn trailing_optional_catalog_arguments_do_not_add_call_arguments() {
    let catalog = catalog().with_table_valued_function(fixed_output(
        "optional_inputs",
        vec![
            TableValuedFunctionArgument::positional(Type::String).optional(None),
            TableValuedFunctionArgument::any_relation().optional(None),
            TableValuedFunctionArgument::any_model().optional(None),
        ],
        one_int64_column(),
    ));
    for (sql, count) in [
        ("SELECT * FROM optional_inputs()", 0),
        ("SELECT * FROM optional_inputs('value')", 1),
        ("SELECT * FROM optional_inputs('value', TABLE KeyValue)", 2),
    ] {
        let statement = analyzed_against(&catalog, sql);
        let scan = tvf_scan(&statement);
        assert_eq!(scan.argument_list.len(), count);
        assert_eq!(scan.signature.arguments.len(), count);
        assert_eq!(scan.function_call_signature.arguments.len(), 3);
    }
}

#[test]
fn optional_catalog_pipe_calls_keep_uncertain_argument_placement_unsupported() {
    for arguments in [
        vec![
            TableValuedFunctionArgument::any_scalar().optional(None),
            TableValuedFunctionArgument::any_relation().optional(None),
        ],
        vec![
            TableValuedFunctionArgument::any_relation()
                .with_name("input")
                .named_only()
                .optional(None),
        ],
    ] {
        let catalog = catalog().with_table_valued_function(fixed_output(
            "optional_inputs",
            arguments,
            one_int64_column(),
        ));
        assert!(matches!(
            analyze("FROM KeyValue |> CALL optional_inputs()", &catalog),
            Err(Error::Unsupported { .. })
        ));
    }
    let catalog = catalog().with_table_valued_function(fixed_output(
        "optional_inputs",
        vec![
            TableValuedFunctionArgument::any_relation(),
            TableValuedFunctionArgument::positional(Type::Int64).optional(Some(r::Value::Int64(1))),
        ],
        one_int64_column(),
    ));
    let sql = "FROM KeyValue |> CALL optional_inputs()";
    let statement = analyzed_against(&catalog, sql);
    assert!(matches!(
        tvf_scan(&statement).argument_list[0],
        r::TvfArgument::Relation(_)
    ));
}

#[test]
fn catalog_defaults_require_a_matching_concrete_scalar_type() {
    for argument in [
        TableValuedFunctionArgument::any_scalar().optional(Some(r::Value::String("text".into()))),
        TableValuedFunctionArgument::any_scalar().optional(Some(r::Value::Bool(true))),
        TableValuedFunctionArgument::positional(Type::Int64)
            .optional(Some(r::Value::String("text".into()))),
    ] {
        let catalog = catalog().with_table_valued_function(fixed_output(
            "optional_input",
            vec![argument],
            one_int64_column(),
        ));
        assert!(matches!(
            analyze("SELECT * FROM optional_input()", &catalog),
            Err(Error::Unsupported { .. })
        ));
    }
}

#[test]
fn skipped_optional_models_remain_unsupported() {
    let catalog = catalog().with_table_valued_function(fixed_output(
        "optional_inputs",
        vec![
            TableValuedFunctionArgument::any_model().optional(None),
            TableValuedFunctionArgument::scalar("mode", Type::String).optional(None),
        ],
        one_int64_column(),
    ));
    assert!(matches!(
        analyze("SELECT * FROM optional_inputs(mode => 'text')", &catalog),
        Err(Error::Unsupported { .. })
    ));
}

#[test]
fn a_descriptor_cannot_resolve_names_against_an_absent_optional_relation() {
    let catalog = catalog().with_table_valued_function(fixed_output(
        "optional_input",
        vec![
            TableValuedFunctionArgument::descriptor_resolving_names_from(1),
            TableValuedFunctionArgument::any_relation().optional(None),
        ],
        one_int64_column(),
    ));
    let error = analyze("SELECT * FROM optional_input(DESCRIPTOR(Key))", &catalog).unwrap_err();
    assert_eq!(
        error.message(),
        "DESCRIPTOR specifies resolving names from non-table argument 1"
    );
}

#[test]
fn a_non_descriptor_in_a_descriptor_slot_is_a_signature_mismatch() {
    let catalog = catalog().with_table_valued_function(fixed_output(
        "descriptor_then_optional",
        vec![
            TableValuedFunctionArgument::any_relation(),
            TableValuedFunctionArgument::descriptor_resolving_names_from(0),
            TableValuedFunctionArgument::positional(Type::Int64).optional(None),
        ],
        one_int64_column(),
    ));
    for (sql, reason) in [
        (
            "SELECT * FROM descriptor_then_optional((SELECT 1 AS Key), TABLE KeyValue)",
            "Argument 2: expected DESCRIPTOR, found TABLE<Key INT64, Value STRING>",
        ),
        (
            "FROM KeyValue |> CALL descriptor_then_optional(TABLE KeyValue, 1, (SELECT 1), 'x')",
            "Signature accepts at most 3 arguments, found 5 arguments (including pipe input table)",
        ),
    ] {
        let error = analyze(sql, &catalog).unwrap_err();
        assert!(
            error.analysis_kind() == Some(bigquerysql::AnalysisKind::NoMatchingSignature)
                && error.position().is_some()
                && error.message().ends_with(reason),
            "`{sql}` is invalid SQL, so a TABLE argument in the DESCRIPTOR slot is a positioned \
             signature mismatch ending `{reason}` and never Unsupported; got {error:?}"
        );
    }
}

#[test]
fn required_or_defaulted_catalog_slots_cannot_be_removed_from_resolved_calls() {
    for argument in [
        TableValuedFunctionArgument::positional(Type::Int64),
        TableValuedFunctionArgument::positional(Type::Int64).optional(Some(r::Value::Int64(2))),
    ] {
        let catalog = catalog().with_table_valued_function(fixed_output(
            "required_input",
            vec![argument],
            one_int64_column(),
        ));
        let mut statement = analyze("SELECT * FROM required_input(1)", &catalog)
            .unwrap()
            .into_statement();
        statement.for_each_node_mut(|node| {
            if let NodeMut::Scan(r::Scan::Tvf(scan)) = node {
                scan.argument_list.clear();
                scan.signature.arguments.clear();
            }
        });
        assert!(
            r::validate::validate(&statement)
                .iter()
                .any(|violation| violation.kind == r::validate::ViolationKind::LengthMismatch)
        );
    }
}

#[test]
fn a_relation_slot_raises_upstreams_own_sentences_word_for_word() {
    for (sql, reply) in [
        (
            "SELECT * FROM tvf_one_relation_arg_with_fixed_output(KeyValue)",
            "ERROR: Table-valued function TVF_ONE_RELATION_ARG_WITH_FIXED_OUTPUT argument 1 must \
             be a relation (i.e. table subquery); if you meant to refer to table KeyValue then \
             add the TABLE keyword before the table name (i.e. TABLE KeyValue) [at 1:54]",
        ),
        (
            "SELECT * FROM tvf_one_relation_arg_with_fixed_output(1)",
            "ERROR: Table-valued function TVF_ONE_RELATION_ARG_WITH_FIXED_OUTPUT argument 1 must \
             be a relation (i.e. table subquery) [at 1:54]",
        ),
        (
            "SELECT * FROM tvf_one_relation_arg_with_fixed_output(TABLE KeyValue WHERE Key > 1)",
            "ERROR: TABLE clause with WHERE is not supported [at 1:54]",
        ),
        (
            "SELECT * FROM named_relation_arg(KeyValue)",
            "ERROR: Table-valued function NAMED_RELATION_ARG argument 1 ('table') must be a \
             relation (i.e. table subquery); if you meant to refer to table KeyValue then add \
             the TABLE keyword before the table name (i.e. TABLE KeyValue) [at 1:34]",
        ),
    ] {
        assert_eq!(
            rejection(sql),
            reply,
            "`{sql}`: the service raises the same shape: `SELECT * FROM \
             GAP_FILL(sq_scratch.sweep, ts_column => 'c_timestamp', bucket_width => INTERVAL 1 \
             DAY)` dry-runs to `Table-valued function GAP_FILL argument 1 ('table') must be a \
             relation (i.e. table subquery); if you meant to refer to table sq_scratch.sweep \
             then add the TABLE keyword before the table name (i.e. TABLE sq_scratch.sweep) at \
             [1:24]`"
        );
    }
}

#[test]
fn only_a_catalog_that_asks_for_it_upper_cases_the_routine_in_a_signature_message() {
    let signature = || TableValuedFunctionSignature {
        arguments: vec![
            TableValuedFunctionArgument::relation_with_schema(
                vec![Column::new("a", Type::Int64)],
                false,
            )
            .with_name("t"),
        ],
        result: TableValuedFunctionResult::RelationWithSchema(one_int64_column()),
    };
    let catalog = SimpleCatalog::new()
        .with_table_valued_function(SimpleTableValuedFunction::new(
            ["sq_scratch", "AsWritten"],
            vec![signature()],
            TableValuedFunctionOutput::Fixed(one_int64_column()),
        ))
        .with_table_valued_function(
            SimpleTableValuedFunction::new(
                ["sq_scratch", "UpperCased"],
                vec![signature()],
                TableValuedFunctionOutput::Fixed(one_int64_column()),
            )
            .with_upper_case_sql_name(),
        );
    for (sql, reply) in [
        (
            "SELECT out FROM sq_scratch.AsWritten(1)",
            "ERROR: Table-valued function sq_scratch.AsWritten argument 1 ('t') must be a \
             relation (i.e. table subquery) [at 1:38]",
        ),
        (
            "SELECT out FROM sq_scratch.UpperCased(1)",
            "ERROR: Table-valued function SQ_SCRATCH.UPPERCASED argument 1 ('t') must be a \
             relation (i.e. table subquery) [at 1:39]",
        ),
    ] {
        let refused = match analyze(sql, &catalog) {
            Ok(analysis) => panic!(
                "`{sql}` should be rejected, and resolved to:\n{}",
                analysis.into_statement().debug_string()
            ),
            Err(error) => error.upstream_string(),
        };
        assert_eq!(
            refused, reply,
            "the spelling is the catalog's: a `routine_semantics.RelationArgMixedCase(t \
             TABLE<a INT64>)` minted on bigquerytest-503519 on 2026-08-26 answered \
             `Table-valued function routine_semantics.RelationArgMixedCase argument 1 ('t') \
             must be a relation (i.e. table subquery) at [1:54]`, so stored routines leave the \
             upper-casing option off. `{sql}` said: {refused}"
        );
    }
}

#[test]
fn a_graph_argument_is_refused_because_bigquery_has_no_graph_clause() {
    let error = analyze(
        "SELECT * FROM tvf_one_relation_arg_with_fixed_output(GRAPH g)",
        &catalog(),
    )
    .expect_err("a graph TVF argument is refused");
    assert!(
        matches!(error, Error::Unsupported { .. }),
        "BigQuery's fork has no graph_clause in tvf_argument: `SELECT * FROM \
         no_such_tvf_xyz(GRAPH g)` dry-runs to `Syntax error: Expected \")\" but got identifier \
         \"g\" at [1:37]` and `SELECT * FROM APPENDS(TABLE sq_scratch.sweep, GRAPH, NULL)` to \
         `Unrecognized name: GRAPH at [1:47]` (dry runs 2026-07-31), so the resolver refuses \
         the production this port's parser still builds. Got: {error:?}"
    );
}

#[test]
fn a_model_argument_carries_the_catalog_object_the_written_path_named() {
    let statement = analyzed(
        "SELECT out FROM takes_a_model(TABLE KeyValue, MODEL nested_catalog.onedoublemodel)",
    );
    let scan = tvf_scan(&statement);
    let r::TvfArgument::Model(model) = &scan.argument_list[1] else {
        panic!("MODEL <path> is a model argument")
    };
    assert_eq!(
        (model.name(), model.full_name()),
        (
            "OneDoubleModel",
            "nested_catalog.OneDoubleModel".to_string()
        ),
        "the resolved node holds the catalog's own object, so the tree carries the \
         registered spelling rather than the one that was written"
    );
    assert_eq!(
        scan.signature.arguments[1],
        r::ConcreteTvfArgument::Model,
        "a model slot concretizes to nothing but its kind"
    );
}

#[test]
fn a_connection_argument_carries_the_catalog_object_the_written_path_named() {
    let statement =
        analyzed("SELECT out FROM takes_a_connection(CONNECTION nested_catalog.NestedConnection)");
    let scan = tvf_scan(&statement);
    let r::TvfArgument::Connection(connection) = &scan.argument_list[0] else {
        panic!("CONNECTION <path> is a connection argument")
    };
    assert_eq!(
        connection.name(),
        "NestedConnection",
        "a qualified path resolves to the catalog object, whose `Connection::Name()` is \
         the bare name"
    );
    assert_eq!(
        scan.signature.arguments[0],
        r::ConcreteTvfArgument::Connection
    );
}

#[test]
fn a_connection_property_list_is_refused_at_the_connection_clause() {
    for sql in [
        "SELECT * FROM takes_a_connection(CONNECTION (key1=\"connection1\", key2=connection2))",
        "SELECT * FROM takes_a_connection(CONNECTION (key1=\"connection1\", KEY1=connection2))",
        "SELECT * FROM takes_a_connection(CONNECTION (key1=123))",
        "SELECT * FROM takes_a_connection(CONNECTION (key1=connection1))",
    ] {
        let error = analyze(sql, &catalog()).expect_err("BigQuery has no connection lists");
        assert_eq!(
            error.bigquery_string(),
            "Multiple connections in CONNECTION clause is not supported at [1:34]",
            "real_bigquery dry runs 2026-10-14 against bigquerytest-503519 of the same argument \
             to sq_scratch.zz_w2ev_tvf answer this sentence at the CONNECTION keyword, even for \
             one pair; for `{sql}`",
        );
        assert!(!matches!(error, Error::Unsupported { .. }));
    }
}

#[test]
fn a_descriptor_resolves_its_column_names_against_the_sibling_relation_argument() {
    let statement = analyzed(
        "SELECT * FROM tvf_one_descriptor_resolved_names_one_relation_arg(DESCRIPTOR(int64a, \
         int64b), (SELECT Key AS int64a, Key AS int64b FROM KeyValue))",
    );
    let scan = tvf_scan(&statement);
    let descriptor = scan.argument_list[0]
        .as_descriptor()
        .expect("DESCRIPTOR(...) is a descriptor argument");
    let relation = scan.argument_list[1]
        .as_relation()
        .expect("the sibling argument is the relation the names resolve against");
    assert_eq!(descriptor.descriptor_column_name_list, ["int64a", "int64b"]);
    assert_eq!(
        descriptor.descriptor_column_list[0].id, relation.argument_column_list[0].id,
        "the descriptor names a column of the *sibling* argument, at the offset the \
         signature slot gives, so it is the very ResolvedColumn that argument projects"
    );
    assert_eq!(
        descriptor.descriptor_column_list[0].name.as_ref(),
        "Key",
        "the resolved column keeps its own name; only the descriptor's \
         `descriptor_column_name_list` records what was written"
    );

    let unresolved = analyzed(
        "SELECT * FROM tvf_one_relation_arg_one_descriptor((SELECT CAST(42 AS INT64) AS int64a), \
         DESCRIPTOR(anything_at_all))",
    );
    let plain = tvf_scan(&unresolved).argument_list[1]
        .as_descriptor()
        .expect("a descriptor slot with no resolution offset is still a descriptor")
        .clone();
    assert!(
        plain.descriptor_column_list.is_empty()
            && plain.descriptor_column_name_list == ["anything_at_all"],
        "a slot with no resolution offset resolves no names, so an unknown identifier is \
         not an error there: the service raises none for `DESCRIPTOR(unknown_col)` while \
         `DESCRIPTOR(1+1)` is a *syntax* error (dry runs 2026-07-31). Got: {plain:?}"
    );
}

#[test]
fn a_descriptor_slot_needs_a_relation_at_the_offset_its_signature_names() {
    let refused = rejection("SELECT out FROM descriptor_over_a_scalar_slot(1, DESCRIPTOR(x))");
    assert_eq!(
        refused, "ERROR: DESCRIPTOR specifies resolving names from non-table argument 0 [at 1:50]",
        "the rejection is raised at the whole TVF argument when the resolution offset \
         points at a slot that did not resolve to a scan"
    );
}

#[test]
fn a_table_clause_is_not_a_scope_a_descriptor_may_resolve_names_against() {
    let refused = rejection(
        "SELECT * FROM tvf_one_relation_arg_one_descriptor_resolved_names(TABLE KeyValue, \
         DESCRIPTOR(int64a))",
    );
    assert_eq!(
        refused, "ERROR: DESCRIPTOR specifies resolving names from non-table argument 0 [at 1:82]",
        "a `TABLE t` argument is a perfectly good relation for signature matching and for \
         the concrete schema, yet it offers a descriptor no scope at all, so the offset lands \
         on nothing. `googlesql-frontend` under `CATALOG_SAMPLE` answers exactly this sentence"
    );
}

#[test]
fn the_three_new_argument_kinds_raise_upstreams_own_sentences_word_for_word() {
    for (sql, reply) in [
        (
            "SELECT out FROM takes_a_model(TABLE KeyValue, MODEL no_such_model)",
            "ERROR: Model not found: no_such_model [at 1:53]",
        ),
        (
            "SELECT out FROM takes_a_connection(CONNECTION no_such_connection)",
            "ERROR: Connection not found: no_such_connection [at 1:47]",
        ),
        (
            "SELECT out FROM takes_a_connection(CONNECTION DEFAULT)",
            "ERROR: CONNECTION DEFAULT is not supported [at 1:47]",
        ),
        (
            "SELECT out FROM takes_a_connection(1)",
            "ERROR: Table-valued function TAKES_A_CONNECTION argument 1 must be a connection \
             specified with the CONNECTION keyword [at 1:36]",
        ),
        (
            "SELECT * FROM tvf_one_relation_arg_one_descriptor_resolved_names((SELECT CAST(1 AS \
             INT64) AS int64a), DESCRIPTOR(nope))",
            "ERROR: DESCRIPTOR specifies nope, which does not exist in the table passed as \
             argument 1 [at 1:114]",
        ),
        (
            "SELECT * FROM tvf_one_descriptor_resolved_names_one_relation_arg(DESCRIPTOR(int64a), \
             (SELECT CAST(42 AS INT64) AS int64a, CAST(60 AS INT64) AS int64a))",
            "ERROR: DESCRIPTOR specifies int64a, which is ambiguous in the table passed as \
             argument 2 [at 1:77]",
        ),
    ] {
        assert_eq!(
            rejection(sql),
            reply,
            "`{sql}`: every sentence is `googlesql-frontend` under `CATALOG_SAMPLE`'s own \
             reply, recorded 2026-07-31. BigQuery raises the same shapes: \
             `APPENDS(TABLE sq_scratch.sweep, MODEL sq_scratch.m, NULL)` answers \
             `Not found: Model …` and `… CONNECTION sq_scratch.c …` answers \
             `Connection not found: sq_scratch.c at [1:58]` (dry runs 2026-07-31)"
        );
    }

    let named = rejection("SELECT out FROM takes_a_model(TABLE KeyValue, 1)");
    assert_eq!(
        named,
        "ERROR: Table-valued function TAKES_A_MODEL argument 2 ('model_arg') must be a model \
         specified with the MODEL keyword [at 1:47]",
        "the slot's name is appended as `('<name>')` when the signature gives it one, and \
         the service does too — `GAP_FILL(...)` dry-runs to `argument 1 ('table') must be a \
         relation …`"
    );
}

#[test]
fn the_argument_types_listing_spells_a_kind_the_way_upstream_does_there() {
    for (sql, listed) in [
        (
            "SELECT out FROM scalar_only(MODEL nested_catalog.onedoublemodel)",
            "MODEL",
        ),
        (
            "SELECT out FROM scalar_only(CONNECTION nested_catalog.NestedConnection)",
            "CONNECTION",
        ),
        ("SELECT out FROM scalar_only(DESCRIPTOR(x))", "INT64"),
    ] {
        let refused = rejection(sql);
        assert_eq!(
            refused,
            format!(
                "ERROR: No matching signature for scalar_only\n  Argument types: {listed}\n  \
                 Signature: SCALAR_ONLY(INT64)\n    Argument 1: expected INT64, found {listed} \
                 [at 1:17]"
            ),
            "the `Argument types:` listing is a *different* spelling site from `tvf=` and \
             `signature=`, which say `ANY MODEL` / `ANY CONNECTION` / `ANY DESCRIPTOR`: \
             `tvf_one_connection_arg_with_fixed_output(DESCRIPTOR(x))` answers `Argument types: \
             INT64` and `(MODEL OneDoubleModel)` answers `Argument types: MODEL` at \
             `googlesql-frontend` under `CATALOG_SAMPLE` (recorded 2026-07-31). A descriptor \
             degrades to `INT64` on both the slot side and the input side. `{sql}` said: \
             {refused}"
        );
    }
}

#[test]
fn a_missing_table_valued_function_is_never_offered_a_near_name() {
    for (registered, arguments) in [("scalar_only", "1"), ("key_value_shaped", "TABLE KeyValue")] {
        analyzed(&format!("SELECT out FROM {registered}({arguments})"));
        let typo = &registered[..registered.len() - 1];
        let sql = format!("SELECT out FROM {typo}({arguments})");
        assert_eq!(
            rejection(&sql),
            format!("ERROR: Table-valued function not found: {typo} [at 1:17]"),
            "each name written above is one edit from a table-valued function this catalog \
             registers, and the port offers no `Did you mean` clause because the service does \
             not: `APPENDZ`, `GAP_FIL`, `RANGE_SESSIONIZ` and `EXTERNAL_QUER` are each one edit \
             from a builtin BigQuery table-valued function, and all four dry-run to a bare \
             `Table-valued function not found: <name> at [1:15]` (2026-07-31), while \
             `SELECT LCASE('a')` dry-runs to `Function not found: LCASE; Did you mean least?`. \
             `{sql}` said: {}",
            rejection(&sql)
        );
    }
}

#[test]
fn a_relation_column_the_query_never_named_is_listed_as_a_bare_type() {
    for (relation, listed) in [
        ("(SELECT 1)", "TABLE<INT64>"),
        ("(SELECT 1, 2)", "TABLE<INT64, INT64>"),
        ("(SELECT 1 AS a, 2)", "TABLE<a INT64, INT64>"),
        ("(SELECT AS STRUCT 1 AS x)", "TABLE<STRUCT<x INT64>>"),
        ("(SELECT AS VALUE STRUCT(1 AS x))", "TABLE<STRUCT<x INT64>>"),
        ("TABLE KeyValue", "TABLE<Key INT64, Value STRING>"),
        ("(SELECT * FROM UNNEST([1, 2]) AS x)", "TABLE<x INT64>"),
        ("(SELECT x FROM UNNEST([1, 2]) AS x)", "TABLE<x INT64>"),
        ("(SELECT 1 AS `$a`)", "TABLE<INT64>"),
    ] {
        let sql = format!("SELECT * FROM tvf_one_relation_arg_with_fixed_output({relation}, 1)");
        let refused = rejection(&sql);
        assert!(
            refused.contains(&format!("\n  Argument types: {listed}, INT64\n")),
            "a select-list item the query never named is listed as its bare type. **Real \
             BigQuery settles this, not the checkout**: each `{listed}` above is what \
             BigQuery's own `Argument types:` line reads for the same relation, dry-run \
             2026-07-31 as `SELECT * FROM GAP_FILL(<relation>)` (one argument where the \
             signature requires at least three, the shape that reaches the listing). The last \
             row is the sharpest of them — a *written* alias `` `$a` `` also lists bare. \
             `TABLE KeyValue`'s row was asked as `GAP_FILL(TABLE sq_scratch.sweep)`. \
             `googlesql-frontend` under `CATALOG_SAMPLE` agrees on all of them. `{sql}` said: \
             {refused}"
        );
    }
}

#[test]
fn the_concrete_signature_is_built_one_slot_per_argument() {
    let statement = analyzed(
        "SELECT out FROM takes_a_model(TABLE KeyValue, MODEL nested_catalog.onedoublemodel)",
    );
    let scan = tvf_scan(&statement);
    assert_eq!(
        scan.signature.arguments.len(),
        scan.argument_list.len(),
        "the concrete signature is built one slot per argument"
    );
}

#[test]
fn a_relation_argument_carries_its_own_scan_and_column_list() {
    let statement =
        analyzed("SELECT * FROM tvf_one_relation_arg_with_fixed_output(TABLE KeyValue)");
    let scan = tvf_scan(&statement);
    let relation = scan.argument_list[0]
        .as_relation()
        .expect("TABLE KeyValue is a relation argument");
    let r::Scan::Table(table) = &*relation.scan else {
        panic!("TABLE <path> resolves to a TableScan")
    };
    assert_eq!(
        table.node_source,
        Some(r::NodeSource::TableClause),
        "a TABLE clause stamps node_source on whatever scan it resolved to, which upstream \
         prints as node_source=\"table_clause\""
    );
    assert_eq!(
        relation
            .argument_column_list
            .iter()
            .map(|column| column.name.as_ref())
            .collect::<Vec<_>>(),
        ["Key", "Value"]
    );
    assert_eq!(
        scan.signature.arguments,
        [r::ConcreteTvfArgument::Relation(vec![
            Column::new("Key", Type::Int64),
            Column::new("Value", Type::String),
        ])],
        "the concrete signature records the argument's actual schema, where \
         function_call_signature keeps the catalog's ANY TABLE"
    );
}

#[test]
fn the_compact_dump_prints_the_relation_argument_and_then_its_scan() {
    let statement =
        analyzed("SELECT * FROM tvf_one_relation_arg_with_fixed_output(TABLE KeyValue)");
    let dump = statement.debug_string();
    assert!(
        dump.contains("argument: relation [")
            && dump.contains("TableScan(KeyValue")
            && dump.find("argument: relation [") < dump.find("TableScan(KeyValue"),
        "the relation argument's own scan is dumped under it:\n{dump}"
    );
}

#[test]
fn an_argument_of_the_wrong_kind_never_matches_a_signature_slot() {
    for sql in [
        "SELECT out FROM scalar_only(TABLE KeyValue)",
        "SELECT * FROM tvf_one_relation_arg_with_fixed_output(TABLE KeyValue, 1)",
        "SELECT out FROM takes_a_model(MODEL nested_catalog.onedoublemodel, TABLE KeyValue)",
        "SELECT out FROM scalar_only(MODEL nested_catalog.onedoublemodel)",
    ] {
        let refused = rejection(sql);
        assert!(
            refused.contains("No matching signature"),
            "an argument's kind is paired with the slot's kind before anything else, so a \
             relation never fills a scalar slot, nor a model a relation or scalar one. `{sql}` \
             said: {refused}"
        );
    }

    let statement = analyzed("SELECT out FROM scalar_only((SELECT 1))");
    assert!(
        matches!(
            tvf_scan(&statement).argument_list[0]
                .as_expr()
                .expect("a scalar slot takes an expression"),
            r::Expr::SubqueryExpr(_)
        ),
        "a parenthesized single-column query in a *scalar* slot is a scalar subquery, not \
         a relation: `SELECT * FROM tvf_exactly_1_int64_arg((SELECT 1))` resolves at \
         `googlesql-frontend` under `CATALOG_SAMPLE` to a FunctionArgument whose `expr=` is a \
         `SubqueryExpr(type=INT64, subquery_type=SCALAR)` (recorded 2026-07-31)"
    );
}

#[test]
fn a_lone_signature_settles_every_slot_kind_whatever_the_call_s_arity_is() {
    for (sql, reply) in [
        (
            "SELECT * FROM tvf_one_relation_arg_with_fixed_output(1, 2)",
            "ERROR: Table-valued function TVF_ONE_RELATION_ARG_WITH_FIXED_OUTPUT argument 1 must \
             be a relation (i.e. table subquery) [at 1:54]",
        ),
        (
            "SELECT * FROM tvf_one_relation_arg_with_fixed_output(KeyValue, 5)",
            "ERROR: Table-valued function TVF_ONE_RELATION_ARG_WITH_FIXED_OUTPUT argument 1 must \
             be a relation (i.e. table subquery); if you meant to refer to table KeyValue then \
             add the TABLE keyword before the table name (i.e. TABLE KeyValue) [at 1:54]",
        ),
        (
            "SELECT * FROM tvf_one_relation_arg_with_fixed_output(ARRAY(SELECT 1), 3)",
            "ERROR: Table-valued function TVF_ONE_RELATION_ARG_WITH_FIXED_OUTPUT argument 1 must \
             be a relation (i.e. table subquery) [at 1:54]",
        ),
        (
            "SELECT * FROM tvf_one_relation_arg_with_fixed_output(EXISTS(SELECT 1), 3)",
            "ERROR: Table-valued function TVF_ONE_RELATION_ARG_WITH_FIXED_OUTPUT argument 1 must \
             be a relation (i.e. table subquery) [at 1:54]",
        ),
        (
            "SELECT * FROM tvf_one_relation_arg_one_descriptor(TABLE KeyValue, 5, 6)",
            "ERROR: Table-valued function TVF_ONE_RELATION_ARG_ONE_DESCRIPTOR argument 2 must be \
             a DESCRIPTOR [at 1:67]",
        ),
        (
            "SELECT * FROM tvf_one_relation_arg_one_descriptor(1)",
            "ERROR: Table-valued function TVF_ONE_RELATION_ARG_ONE_DESCRIPTOR argument 1 must be \
             a relation (i.e. table subquery) [at 1:51]",
        ),
        (
            "SELECT * FROM tvf_one_descriptor_resolved_names_one_relation_arg(5)",
            "ERROR: Table-valued function TVF_ONE_DESCRIPTOR_RESOLVED_NAMES_ONE_RELATION_ARG \
             argument 1 must be a DESCRIPTOR [at 1:66]",
        ),
        (
            "SELECT * FROM tvf_one_descriptor_resolved_names_one_relation_arg(DESCRIPTOR(int64a))",
            "ERROR: DESCRIPTOR specifies resolving names from non-table argument 1 [at 1:66]",
        ),
        (
            "SELECT * FROM tvf_one_relation_arg_one_descriptor_resolved_names(TABLE KeyValue, \
             DESCRIPTOR(int64a), 7)",
            "ERROR: DESCRIPTOR specifies resolving names from non-table argument 0 [at 1:82]",
        ),
        (
            "SELECT * FROM tvf_one_relation_arg_one_descriptor_resolved_names((SELECT CAST(1 AS \
             INT64) AS int64a), DESCRIPTOR(nope), 7)",
            "ERROR: DESCRIPTOR specifies nope, which does not exist in the table passed as \
             argument 1 [at 1:114]",
        ),
        (
            "SELECT out FROM takes_a_connection(1, 2)",
            "ERROR: Table-valued function TAKES_A_CONNECTION argument 1 must be a connection \
             specified with the CONNECTION keyword [at 1:36]",
        ),
        (
            "SELECT out FROM takes_a_model(TABLE KeyValue, 1, 2)",
            "ERROR: Table-valued function TAKES_A_MODEL argument 2 ('model_arg') must be a model \
             specified with the MODEL keyword [at 1:47]",
        ),
        (
            "SELECT out FROM takes_a_model(1)",
            "ERROR: Table-valued function TAKES_A_MODEL argument 1 ('table_arg') must be a \
             relation (i.e. table subquery) [at 1:31]",
        ),
    ] {
        assert_eq!(
            rejection(sql),
            reply,
            "`{sql}`: every sentence is `googlesql-frontend` under `CATALOG_SAMPLE`'s own \
             reply, recorded 2026-07-31. The call's arity is wrong in all thirteen, and that is \
             the point: a slot's kind is settled by the signature and never by whether the call \
             could match it"
        );
    }
}

#[test]
fn a_wrong_arity_leaves_a_scalar_slot_a_scalar_slot() {
    assert_eq!(
        rejection("SELECT out FROM scalar_only((SELECT 1, 2), 3)"),
        "ERROR: Scalar subquery cannot have more than one column unless using SELECT AS STRUCT \
         to build STRUCT values [at 1:29]",
        "the rejection is exactly as wide as the slots the signature declares: a scalar slot \
         still reads a parenthesized query as a scalar subquery when the call has too many \
         arguments, and `SELECT * FROM tvf_exactly_1_int64_arg((SELECT 1, 2), 3)` answers this \
         same sentence at `googlesql-frontend` under `CATALOG_SAMPLE` (recorded 2026-07-31)"
    );
}

#[test]
fn a_name_no_signature_declares_is_refused_at_the_name_whatever_the_slot_takes() {
    for (sql, reply) in [
        (
            "SELECT * FROM tvf_one_relation_arg_with_fixed_output(x => (SELECT 1))",
            "ERROR: Named argument x not found in signature for call to function \
             TVF_ONE_RELATION_ARG_WITH_FIXED_OUTPUT [at 1:54]",
        ),
        (
            "SELECT out FROM takes_a_connection(x => 1)",
            "ERROR: Named argument x not found in signature for call to function \
             TAKES_A_CONNECTION [at 1:36]",
        ),
        (
            "SELECT out FROM scalar_only(arg => 1)",
            "ERROR: Named argument arg not found in signature for call to function SCALAR_ONLY \
             [at 1:29]",
        ),
        (
            "SELECT * FROM tvf_one_relation_arg_one_descriptor(TABLE KeyValue, d => 1)",
            "ERROR: Named argument d not found in signature for call to function \
             TVF_ONE_RELATION_ARG_ONE_DESCRIPTOR [at 1:67]",
        ),
        (
            "SELECT out FROM ScalarArgsOfCollatableTypes('a', arg9 => ['b'], arg2 => (1, 'c'))",
            "ERROR: Named argument arg9 not found in signature for call to function \
             SCALARARGSOFCOLLATABLETYPES [at 1:50]",
        ),
    ] {
        assert_eq!(
            rejection(sql),
            reply,
            "`{sql}`: the slot the name would have to reach is never consulted, and the sentence \
             lands on the name. `SELECT * FROM GAP_FILL(TABLE sq_scratch.t, bogus => TRUE)` \
             dry-runs to `Named argument bogus not found in signature for call to function \
             GAP_FILL at [1:44]` and `SELECT * FROM VECTOR_SEARCH(TABLE sq_scratch.t, 'x', TABLE \
             sq_scratch.t, bogus => TRUE)` to the same sentence at [1:74] (2026-09-10, \
             bigquerytest-503519)"
        );
    }
}

#[test]
fn a_declared_name_binds_a_scalar_slot_out_of_written_order() {
    let sql = "SELECT arg0 FROM ScalarArgsOfCollatableTypes(arg2 => ('c', 1), arg1 => ['b'], arg0 => 'a')";
    let statement = analyzed(sql);
    let scan = tvf_scan(&statement);
    let written: Vec<String> = scan
        .argument_list
        .iter()
        .map(|argument| {
            argument
                .as_expr()
                .expect("every slot of this signature is a scalar")
                .ty()
                .to_string()
        })
        .collect();
    assert_eq!(
        written,
        vec!["STRING", "ARRAY<STRING>", "STRUCT<STRING, INT64>"],
        "the arguments reach the resolved call in signature-slot order, not written order. \
         `SELECT * FROM sq_scratch.zz_tvfnamed_g(1, c => 'x', b => 2)` dry-runs to `Argument \
         types: INT64, INT64, STRING` -- slot order (2026-09-10, bigquerytest-503519)"
    );
}

#[test]
fn a_named_slot_that_takes_something_other_than_a_scalar_answers_its_own_kind_sentence() {
    for (sql, reply) in [
        (
            "SELECT out FROM takes_a_model(TABLE KeyValue, model_arg => 1)",
            "ERROR: Table-valued function TAKES_A_MODEL argument 2 ('model_arg') must be a model \
             specified with the MODEL keyword [at 1:60]",
        ),
        (
            "SELECT * FROM named_relation_arg(table => 1)",
            "ERROR: Table-valued function NAMED_RELATION_ARG argument 1 ('table') must be a \
             relation (i.e. table subquery) [at 1:43]",
        ),
    ] {
        assert_eq!(
            rejection(sql),
            reply,
            "`{sql}`: the name reaches the slot and the slot's own kind check writes the \
             sentence, positioned at the value rather than at the name. `SELECT * FROM \
             sq_scratch.zz_tvfnamed_rel(t => 42, k => 10)` over a `TABLE FUNCTION \
             zz_tvfnamed_rel(t TABLE<a INT64>, k INT64)` dry-runs to `Table-valued function \
             sq_scratch.zz_tvfnamed_rel argument 1 ('t') must be a relation (i.e. table \
             subquery) at [1:47]`, the column of the `42` (2026-09-10, bigquerytest-503519)"
        );
    }
}

#[test]
fn a_named_relation_slot_takes_the_subquery_form_of_a_relation_argument() {
    let sql = "SELECT out FROM named_relation_arg(table => (SELECT 1 AS x))";
    let statement = analyzed(sql);
    let scan = tvf_scan(&statement);
    assert!(
        scan.argument_list
            .first()
            .is_some_and(|argument| argument.as_relation().is_some()),
        "a name reaching a relation slot still resolves the subquery as a relation. `SELECT * \
         FROM sq_scratch.zz_tvfnamed_rel(t => (SELECT 1 AS a), k => 10)` returns s=11, and \
         `GAP_FILL(table => (SELECT * FROM sq_scratch.t), ts_column => 'i', bucket_width => \
         INTERVAL 1 HOUR)` reaches GAP_FILL's own column check (2026-09-10, bigquerytest-503519) \
         -- only the `TABLE t` spelling is unreachable after a name"
    );
}

#[test]
fn overloads_of_different_arities_each_settle_the_call_that_fits_them() {
    let catalog = SimpleCatalog::new()
        .with_table(SimpleTable::new(
            "KeyValue",
            vec![Column::new("Key", Type::Int64)],
        ))
        .with_table_valued_function(SimpleTableValuedFunction::new(
            ["one_scalar_or_one_relation_and_one_scalar"],
            vec![
                TableValuedFunctionSignature {
                    arguments: vec![TableValuedFunctionArgument::positional(Type::Int64)],
                    result: TableValuedFunctionResult::RelationWithSchema(one_int64_column()),
                },
                TableValuedFunctionSignature {
                    arguments: vec![
                        TableValuedFunctionArgument::any_relation(),
                        TableValuedFunctionArgument::positional(Type::Int64),
                    ],
                    result: TableValuedFunctionResult::RelationWithSchema(one_int64_column()),
                },
            ],
            TableValuedFunctionOutput::Fixed(one_int64_column()),
        ));
    for sql in [
        "SELECT out FROM one_scalar_or_one_relation_and_one_scalar(1)",
        "SELECT out FROM one_scalar_or_one_relation_and_one_scalar(TABLE KeyValue, 1)",
    ] {
        analyze(sql, &catalog).unwrap_or_else(|error| {
            panic!(
                "`{sql}` should resolve: {error}. A signature whose arity cannot match never \
                 decides the outcome of a call another one accepts; restricting the slot-vector \
                 choice to signatures the call could match is a narrowing this port needs and \
                 not upstream's rule"
            )
        });
    }
}

#[test]
fn several_signatures_hide_every_argument_error_upstream_would_have_swallowed() {
    let catalog = SimpleCatalog::new().with_table_valued_function(SimpleTableValuedFunction::new(
        ["one_relation_or_one_relation_and_one_scalar"],
        vec![
            TableValuedFunctionSignature {
                arguments: vec![TableValuedFunctionArgument::any_relation()],
                result: TableValuedFunctionResult::RelationWithSchema(one_int64_column()),
            },
            TableValuedFunctionSignature {
                arguments: vec![
                    TableValuedFunctionArgument::any_relation(),
                    TableValuedFunctionArgument::positional(Type::Int64),
                ],
                result: TableValuedFunctionResult::RelationWithSchema(one_int64_column()),
            },
        ],
        TableValuedFunctionOutput::Fixed(one_int64_column()),
    ));
    for (sql, port_says) in [
        (
            "SELECT out FROM one_relation_or_one_relation_and_one_scalar(1)",
            "ERROR: Table-valued function one_relation_or_one_relation_and_one_scalar argument 1 \
             must be a relation (i.e. table subquery) [at 1:61]",
        ),
        (
            "SELECT out FROM one_relation_or_one_relation_and_one_scalar((SELECT 1, 2), 3, 4)",
            "ERROR: Scalar subquery cannot have more than one column unless using SELECT AS \
             STRUCT to build STRUCT values [at 1:61]",
        ),
    ] {
        let refused = match analyze(sql, &catalog) {
            Ok(analysis) => panic!(
                "`{sql}` should be rejected, and resolved to:\n{}",
                analysis.into_statement().debug_string()
            ),
            Err(error) => error.upstream_string(),
        };
        assert_eq!(
            refused, port_says,
            "this pins the port's answer, which is *not* upstream's, so the residue is visible \
             rather than assumed: with several signatures upstream lets no argument-resolution \
             error reach the user, only `No matching signature for table valued function : \
             <name>. Supported Signatures: …`, so both sentences above are wrong. It cannot be \
             measured — the sample catalog registers no multi-signature TVF. `{sql}` said: \
             {refused}"
        );
    }
}

#[test]
fn overloads_that_disagree_on_a_slot_being_a_relation_are_refused_rather_than_guessed() {
    let catalog = SimpleCatalog::new()
        .with_table(SimpleTable::new(
            "KeyValue",
            vec![Column::new("Key", Type::Int64)],
        ))
        .with_table_valued_function(SimpleTableValuedFunction::new(
            ["tvf_overload_int64_or_relation_arg"],
            vec![
                TableValuedFunctionSignature {
                    arguments: vec![TableValuedFunctionArgument::positional(Type::Int64)],
                    result: TableValuedFunctionResult::RelationWithSchema(one_int64_column()),
                },
                TableValuedFunctionSignature {
                    arguments: vec![TableValuedFunctionArgument::any_relation()],
                    result: TableValuedFunctionResult::RelationWithSchema(one_int64_column()),
                },
            ],
            TableValuedFunctionOutput::Fixed(one_int64_column()),
        ));
    let error = analyze(
        "SELECT out FROM tvf_overload_int64_or_relation_arg(TABLE KeyValue)",
        &catalog,
    )
    .expect_err("overloads disagreeing on a slot's kind are refused");
    let Error::Unsupported { feature } = &error else {
        panic!("the refusal must be Unsupported, not {error:?}");
    };
    assert!(
        feature.contains("overloads disagree"),
        "the slot kind has to be known before the argument is resolved, because a relation \
         slot re-reads `(SELECT …)` as a relation where a scalar slot makes it a scalar \
         subquery; this port resolves the arguments once, so an overload set that disagrees is \
         refused by name rather than guessed. Got: {feature}"
    );
}

#[test]
fn the_compact_dump_tells_a_table_clause_apart_from_a_bare_path() {
    for (sql, table_clauses, stamped) in [
        (
            "SELECT * FROM tvf_one_relation_arg_with_fixed_output(TABLE KeyValue)",
            1,
            "TableScan(KeyValue) [KeyValue.Key#1, KeyValue.Value#2] column_index_list=[0, 1] \
             node_source=table_clause",
        ),
        (
            "WITH q AS (SELECT TRUE AS x) SELECT * FROM \
             tvf_one_relation_arg_with_fixed_output(TABLE q)",
            1,
            "WithRefScan(q) [q.x#2] node_source=table_clause",
        ),
        (
            "SELECT * FROM tvf_one_relation_arg_with_fixed_output(TABLE \
             tvf_one_relation_arg_with_fixed_output(TABLE KeyValue))",
            2,
            "TvfScan(tvf_one_relation_arg_with_fixed_output) \
             [tvf_one_relation_arg_with_fixed_output.column_bool#3, \
             tvf_one_relation_arg_with_fixed_output.column_bytes#4] column_index_list=[0, 1] \
             node_source=table_clause",
        ),
    ] {
        let dump = analyzed(sql).debug_string();
        assert!(
            dump.lines().any(|line| line.trim() == stamped),
            "a field that distinguishes two trees has to reach the compact form: printing \
             node_source for ProjectScan alone let `TABLE KeyValue` and `KeyValue` dump \
             identically while building different trees. Got:\n{dump}"
        );
        assert_eq!(
            dump.matches("node_source=").count(),
            table_clauses,
            "a TABLE clause stamps the one scan it built, so a query carries as many markers \
             as it writes clauses; the third case writes two, and its outer TvfScan — reached \
             through an ordinary FROM — is neither of them. Got:\n{dump}"
        );
    }
    let through_from = analyzed("SELECT * FROM KeyValue").debug_string();
    assert!(
        !through_from.contains("node_source"),
        "an ordinary FROM path stamps nothing, so the marker means what it says. \
         Got:\n{through_from}"
    );
}

#[test]
fn a_relation_of_the_required_shape_matches_and_one_of_another_shape_does_not() {
    let statement = analyzed("SELECT out FROM key_value_shaped(TABLE KeyValue)");
    assert_eq!(tvf_scan(&statement).column_list[0].name.as_ref(), "out");

    let refused = rejection("SELECT out FROM key_value_shaped((SELECT 1 AS Key))");
    assert_eq!(
        refused,
        "ERROR: Required column \"Value\" not found in table passed as argument 1 of \
         KEY_VALUE_SHAPED(TABLE<Key INT64, Value STRING>) [at 1:34]",
        "a required-schema mismatch is the one signature mismatch worded differently from \
         the four-line listing, and positioned at the *argument* rather than at the call"
    );
}

#[test]
fn a_reordered_relation_argument_is_projected_into_the_required_order() {
    let statement = analyzed("SELECT out FROM key_value_shaped((SELECT 'v' AS Value, 1 AS Key))");
    let relation = tvf_scan(&statement).argument_list[0]
        .as_relation()
        .expect("the argument is a relation");
    let r::Scan::Project(project) = &*relation.scan else {
        panic!("a reordering relation argument is wrapped in a ProjectScan")
    };
    assert!(
        project.exprs.is_empty(),
        "a pure rearrangement computes nothing: each provided column is reused and only \
         the order changes. Got: {:?}",
        project.exprs
    );
    assert_eq!(
        project
            .column_list
            .iter()
            .map(|column| column.name.to_string())
            .collect::<Vec<_>>(),
        ["Key", "Value"],
        "the pairing is by name and the projection puts the provided columns in the \
         required schema's order"
    );
    assert_eq!(relation.argument_column_list, project.column_list);
}

#[test]
fn a_coercible_relation_column_is_cast_to_the_required_type() {
    let statement = analyzed("SELECT out FROM score_shaped((SELECT 1 AS Score))");
    let relation = tvf_scan(&statement).argument_list[0]
        .as_relation()
        .expect("the argument is a relation");
    let r::Scan::Project(project) = &*relation.scan else {
        panic!("a coercing relation argument is wrapped in a ProjectScan")
    };
    let [computed] = project.exprs.as_slice() else {
        panic!(
            "only the coerced column is computed, got {:?}",
            project.exprs
        )
    };
    assert_eq!(computed.column.name.as_ref(), "Score");
    assert_eq!(computed.column.ty, Type::Float64);
    assert!(
        matches!(&computed.expr, r::Expr::Cast { ty, .. } if *ty == Type::Float64),
        "a provided column that only coerces to the required type is accepted with a cast; \
         got: {:?}",
        computed.expr
    );
}

#[test]
fn a_relation_column_that_only_coerces_explicitly_is_refused_by_its_type() {
    assert_eq!(
        rejection("SELECT out FROM key_value_shaped((SELECT 1 AS Key, 2 AS Value))"),
        "ERROR: Invalid type INT64 for column \"Value STRING\" of argument 1 of \
         KEY_VALUE_SHAPED(TABLE<Key INT64, Value STRING>) [at 1:34]",
        "INT64 does not implicitly coerce to STRING, and the sentence names the provided type, \
         the required column and its type"
    );
}

#[test]
fn an_extra_relation_column_is_refused_unless_the_signature_takes_extras() {
    assert_eq!(
        rejection("SELECT out FROM key_value_shaped((SELECT 1 AS Key, 'v' AS Value, 2 AS more))"),
        "ERROR: Function does not allow extra input column named \"more\" for argument 1 of \
         KEY_VALUE_SHAPED(TABLE<Key INT64, Value STRING>) [at 1:34]",
        "a signature built without extra_input_columns_allowed refuses a provided column no \
         required column names"
    );
    let statement = analyzed(
        "SELECT out FROM key_value_shaped_taking_extras((SELECT 1 AS Key, 'v' AS Value, \
         2 AS more))",
    );
    let relation = tvf_scan(&statement).argument_list[0]
        .as_relation()
        .expect("the argument is a relation");
    assert_eq!(
        relation
            .argument_column_list
            .iter()
            .map(|column| column.name.to_string())
            .collect::<Vec<_>>(),
        ["Key", "Value"],
        "the same call against a signature that takes extras is accepted, and the extra column \
         is dropped by the projection rather than reaching the function"
    );
}

#[test]
fn two_relation_columns_naming_the_same_required_column_are_refused() {
    assert_eq!(
        rejection(
            "SELECT out FROM key_value_shaped_taking_extras((SELECT 1 AS Key, 'v' AS Value, \
             2 AS key))"
        ),
        "ERROR: Table-valued function does not allow duplicate input columns named \"key\" for \
         argument 1 of KEY_VALUE_SHAPED_TAKING_EXTRAS(TABLE<Key INT64, Value STRING>) [at 1:48]",
        "the duplicate is decided case-insensitively and before the extra-column rule, so \
         allowing extras does not make a second `Key` an extra column"
    );
}

#[test]
fn a_relation_argument_nests_without_bound_and_the_parser_guard_is_what_stops_it() {
    let statement = analyzed(
        "SELECT * FROM tvf_one_relation_arg_with_fixed_output(TABLE \
         tvf_one_relation_arg_with_fixed_output(TABLE KeyValue))",
    );
    let inner = tvf_scan(&statement).argument_list[0]
        .as_relation()
        .expect("the outer argument is a relation");
    let r::Scan::Tvf(inner) = &*inner.scan else {
        panic!("TABLE <tvf call> resolves to a nested TvfScan")
    };
    assert_eq!(
        inner.node_source,
        Some(r::NodeSource::TableClause),
        "the TABLE clause stamps a nested TVF scan too"
    );

    crate::stack_budget::on_the_parser_stack_budget(|| {
        let mut deep = String::from("SELECT * FROM KeyValue");
        for _ in 0..600 {
            deep = format!("tvf_one_relation_arg_with_fixed_output(TABLE {deep})");
        }
        let error = parse(&format!("SELECT * FROM {deep}"))
            .expect_err("the parser's recursion guard bounds the nesting");
        assert!(
            matches!(error, Error::Parse { .. }),
            "a chain of relation arguments is refused by the parser's depth guard rather than \
             by the byte budget under it: an Error::ResourceExhausted here would mean the byte \
             guard answered first, which makes the nesting accepted or refused by build \
             profile. This runs on the parser's stack budget because a bare libtest thread \
             aborts the whole binary here. Got {error:?}"
        );
    });
}

#[test]
fn a_forwarding_tvf_answers_a_different_schema_for_every_relation_it_is_called_with() {
    let answers: Vec<Vec<(String, Type)>> = [
        "SELECT * FROM forward_input(TABLE KeyValue)",
        "SELECT * FROM forward_input((SELECT 1 AS a, 'x' AS b, 2.5 AS c))",
    ]
    .into_iter()
    .map(|sql| {
        let statement = analyzed(sql);
        let scan = tvf_scan(&statement);
        assert_eq!(
            &scan.signature.result_schema,
            concrete_relation(&scan.signature.arguments[0]),
            "the concrete signature's result is the concrete relation argument, byte for byte",
        );
        scan.column_list
            .iter()
            .map(|column| (column.name.to_string(), column.ty.clone()))
            .collect()
    })
    .collect();

    assert_eq!(
        answers[0],
        vec![
            ("Key".to_owned(), Type::Int64),
            ("Value".to_owned(), Type::String),
        ]
    );
    assert_eq!(
        answers[1],
        vec![
            ("a".to_owned(), Type::Int64),
            ("b".to_owned(), Type::String),
            ("c".to_owned(), Type::Float64),
        ]
    );
    assert_ne!(
        answers[0], answers[1],
        "one catalog entry answering two schemas is the whole point of \
         `TableValuedFunction::resolve` being a method rather than a stored `Vec<Column>`",
    );
}

#[test]
fn a_tvf_whose_resolve_transforms_its_input_answers_neither_a_fixed_nor_a_forwarded_schema() {
    let statement = analyzed("SELECT * FROM appends_an_offset(TABLE KeyValue)");
    let scan = tvf_scan(&statement);
    let input = concrete_relation(&scan.signature.arguments[0]);
    assert_eq!(
        scan.signature.result_schema,
        vec![
            Column::new("Key", Type::Int64),
            Column::new("Value", Type::String),
            Column::new("offset", Type::Int64),
        ],
    );
    assert_ne!(
        &scan.signature.result_schema, input,
        "an implementor outside this crate transforms the schema it was called with rather \
         than forwarding it",
    );
    assert_eq!(
        scan.column_list
            .iter()
            .map(|column| column.name.to_string())
            .collect::<Vec<_>>(),
        ["Key", "Value", "offset"],
    );
}

#[test]
fn appended_columns_follow_the_input_schema_and_an_empty_appended_list_forwards_it() {
    let appending = analyzed("SELECT * FROM tvf_append_columns(TABLE KeyValue)");
    assert_eq!(
        tvf_scan(&appending).signature.result_schema,
        vec![
            Column::new("Key", Type::Int64),
            Column::new("Value", Type::String),
            Column::new("append_col_int64", Type::Int64),
            Column::new("append_col_string", Type::String),
        ],
        "the extra columns follow the relation argument's schema, in the order they were \
         registered",
    );

    let forwarding = analyzed("SELECT * FROM tvf_append_no_column(TABLE KeyValue)");
    assert_eq!(
        tvf_scan(&forwarding).signature.result_schema,
        vec![
            Column::new("Key", Type::Int64),
            Column::new("Value", Type::String),
        ],
        "an empty extra-column list appends nothing and degenerates to a plain forward",
    );
}

#[test]
fn an_appended_column_colliding_with_the_input_invalidates_the_call() {
    assert_eq!(
        rejection("SELECT * FROM tvf_append_columns((SELECT 1 AS append_col_int64))"),
        "ERROR: Invalid table-valued function tvf_append_columns [at 1:15]",
        "the catalog's own sentence is wrapped as `Invalid table-valued function <name>` at \
         the TVF node; `Error` has no nested-error chain, so only the wrapper's line — which is \
         what upstream's corpus recording compares — is rendered here",
    );
    assert_eq!(
        rejection(
            "SELECT * FROM KeyValue JOIN tvf_append_columns((SELECT 'x' AS append_col_string))"
        ),
        "ERROR: Invalid table-valued function tvf_append_columns [at 1:29]",
        "the position is the TVF node's rather than the statement's, and the name is \
         spelled as written",
    );
    let no_collision =
        analyzed("SELECT * FROM tvf_append_columns((SELECT 1 AS append_col_int64_but_longer))");
    assert_eq!(
        tvf_scan(&no_collision).signature.result_schema.len(),
        3,
        "the comparison is upstream's exact name match over the input schema, not a prefix one",
    );
}

#[test]
#[should_panic(expected = "appends the name append_col_int64 twice")]
fn an_appended_column_list_repeating_a_name_is_refused_at_construction() {
    SimpleTableValuedFunction::new(
        ["repeats"],
        vec![TableValuedFunctionSignature {
            arguments: vec![TableValuedFunctionArgument::any_relation()],
            result: TableValuedFunctionResult::AnyRelation,
        }],
        TableValuedFunctionOutput::ForwardInputWithAppendedColumns(vec![
            Column::new("append_col_int64", Type::Int64),
            Column::new("append_col_int64", Type::String),
        ]),
    );
}

#[test]
#[should_panic(expected = "must be a *templated* relation")]
fn appending_to_a_relation_whose_schema_the_signature_already_names_is_refused() {
    SimpleTableValuedFunction::new(
        ["fixed_input"],
        vec![TableValuedFunctionSignature {
            arguments: vec![TableValuedFunctionArgument::relation_with_schema(
                one_int64_column(),
                false,
            )],
            result: TableValuedFunctionResult::AnyRelation,
        }],
        TableValuedFunctionOutput::ForwardInputWithAppendedColumns(vec![Column::new(
            "append_col_int64",
            Type::Int64,
        )]),
    );
}

fn one_int64_column() -> Vec<Column> {
    vec![Column::new("out", Type::Int64)]
}

#[test]
fn a_fixed_output_tvf_returns_its_output_schema_and_not_the_relation_its_signature_declares() {
    let two_columns = vec![
        Column::new("column_bool", Type::Bool),
        Column::new("column_bytes", Type::Bytes),
    ];
    let catalog = SimpleCatalog::new().with_table_valued_function(SimpleTableValuedFunction::new(
        ["declares_no_columns_and_returns_two"],
        vec![TableValuedFunctionSignature {
            arguments: Vec::new(),
            result: TableValuedFunctionResult::RelationWithSchema(Vec::new()),
        }],
        TableValuedFunctionOutput::Fixed(two_columns.clone()),
    ));
    let sql = "SELECT * FROM declares_no_columns_and_returns_two()";
    let statement = analyze(sql, &catalog)
        .expect("a signature declaring TABLE<> still matches a call taking no arguments")
        .into_statement();
    let scan = statement
        .descendants()
        .find_map(|node| match node {
            Node::Scan(r::Scan::Tvf(scan)) => Some(scan),
            _ => None,
        })
        .expect("the resolved tree contains the TVF scan");
    assert_eq!(
        scan.signature.result_schema, two_columns,
        "the declared result and the output schema are two members, not one, and \
         collapsing them would make this call expand to zero columns"
    );
    assert_eq!(
        scan.function_call_signature.result,
        TableValuedFunctionResult::RelationWithSchema(Vec::new()),
        "the matched signature keeps the relation it declared, which is what a `+-tvf=` dump \
         line prints; only the output schema comes from the other member"
    );
    assert_eq!(
        scan.column_list
            .iter()
            .map(|column| column.name.as_ref())
            .collect::<Vec<_>>(),
        ["column_bool", "column_bytes"]
    );
    assert_well_formed(sql, &statement);
}

#[test]
#[should_panic(expected = "a TVF name path is never empty")]
fn a_fixed_output_tvf_needs_a_name() {
    SimpleTableValuedFunction::new(
        Vec::<String>::new(),
        vec![TableValuedFunctionSignature {
            arguments: Vec::new(),
            result: TableValuedFunctionResult::RelationWithSchema(one_int64_column()),
        }],
        TableValuedFunctionOutput::Fixed(one_int64_column()),
    );
}

#[test]
#[should_panic(expected = "a TVF has at least one signature")]
fn a_fixed_output_tvf_needs_a_signature() {
    SimpleTableValuedFunction::new(
        ["f"],
        Vec::new(),
        TableValuedFunctionOutput::Fixed(one_int64_column()),
    );
}

#[test]
#[should_panic(expected = "f declares a signature whose result is ANY TABLE")]
fn a_fixed_output_tvf_refuses_a_signature_that_names_no_result() {
    SimpleTableValuedFunction::new(
        ["f"],
        vec![TableValuedFunctionSignature {
            arguments: vec![TableValuedFunctionArgument::any_relation()],
            result: TableValuedFunctionResult::AnyRelation,
        }],
        TableValuedFunctionOutput::Fixed(one_int64_column()),
    );
}

#[test]
#[should_panic(expected = "f forwards its first argument's schema to its output")]
fn a_forwarding_tvf_refuses_a_signature_whose_first_argument_is_not_a_relation() {
    SimpleTableValuedFunction::new(
        ["f"],
        vec![TableValuedFunctionSignature {
            arguments: vec![
                TableValuedFunctionArgument::positional(Type::Int64),
                TableValuedFunctionArgument::any_relation(),
            ],
            result: TableValuedFunctionResult::AnyRelation,
        }],
        TableValuedFunctionOutput::ForwardInput,
    );
}

#[test]
#[should_panic(expected = "f forwards its input schema, so no signature of it knows its result")]
fn a_forwarding_tvf_refuses_a_signature_that_names_a_result() {
    SimpleTableValuedFunction::new(
        ["f"],
        vec![TableValuedFunctionSignature {
            arguments: vec![TableValuedFunctionArgument::any_relation()],
            result: TableValuedFunctionResult::RelationWithSchema(one_int64_column()),
        }],
        TableValuedFunctionOutput::ForwardInput,
    );
}

fn named_overload_catalog(arguments: Vec<Vec<TableValuedFunctionArgument>>) -> SimpleCatalog {
    SimpleCatalog::new().with_table_valued_function(SimpleTableValuedFunction::new(
        ["overloaded"],
        arguments
            .into_iter()
            .map(|arguments| TableValuedFunctionSignature {
                arguments,
                result: TableValuedFunctionResult::RelationWithSchema(one_int64_column()),
            })
            .collect(),
        TableValuedFunctionOutput::Fixed(one_int64_column()),
    ))
}

#[test]
fn named_overloads_bind_against_the_candidate_with_the_matching_arity() {
    let catalog = named_overload_catalog(vec![
        vec![TableValuedFunctionArgument::scalar("lo", Type::Int64)],
        vec![
            TableValuedFunctionArgument::scalar("lo", Type::Int64),
            TableValuedFunctionArgument::scalar("hi", Type::Int64),
        ],
    ]);
    let sql = "SELECT out FROM overloaded(hi => 2, lo => 1)";
    let statement = analyzed_against(&catalog, sql);
    let scan = tvf_scan(&statement);
    assert_eq!(scan.function_call_signature.arguments.len(), 2);
    assert!(matches!(
        &scan.argument_list[0],
        r::TvfArgument::Expr(r::Expr::Literal {
            value: r::Value::Int64(1),
            ..
        })
    ));
    assert!(matches!(
        &scan.argument_list[1],
        r::TvfArgument::Expr(r::Expr::Literal {
            value: r::Value::Int64(2),
            ..
        })
    ));
}

#[test]
fn the_best_named_overload_keeps_its_own_argument_order() {
    let catalog = named_overload_catalog(vec![
        vec![
            TableValuedFunctionArgument::scalar("lo", Type::Float64),
            TableValuedFunctionArgument::scalar("hi", Type::Float64),
        ],
        vec![
            TableValuedFunctionArgument::scalar("hi", Type::Int64),
            TableValuedFunctionArgument::scalar("lo", Type::Int64),
        ],
    ]);
    let sql = "SELECT out FROM overloaded(lo => 1, hi => 2)";
    let statement = analyzed_against(&catalog, sql);
    let scan = tvf_scan(&statement);
    assert_eq!(
        scan.function_call_signature.arguments[0].name.as_deref(),
        Some("hi")
    );
    assert!(matches!(
        &scan.argument_list[0],
        r::TvfArgument::Expr(r::Expr::Literal {
            value: r::Value::Int64(2),
            ..
        })
    ));
    assert!(matches!(
        &scan.argument_list[1],
        r::TvfArgument::Expr(r::Expr::Literal {
            value: r::Value::Int64(1),
            ..
        })
    ));
}

#[test]
fn a_named_only_overload_is_selected_by_its_own_declared_names() {
    let catalog = named_overload_catalog(vec![
        vec![
            TableValuedFunctionArgument::scalar("arg_a", Type::Int64).positional_only(),
            TableValuedFunctionArgument::scalar("arg_b", Type::Int64).positional_only(),
        ],
        vec![
            TableValuedFunctionArgument::scalar("arg_c", Type::Int64).named_only(),
            TableValuedFunctionArgument::scalar("arg_d", Type::Int64).named_only(),
        ],
    ]);
    let sql = "SELECT out FROM overloaded(arg_d => 4, arg_c => 3)";
    let statement = analyzed_against(&catalog, sql);
    let scan = tvf_scan(&statement);
    assert_eq!(
        scan.function_call_signature.arguments[0].name.as_deref(),
        Some("arg_c")
    );
    assert!(matches!(
        &scan.argument_list[0],
        r::TvfArgument::Expr(r::Expr::Literal {
            value: r::Value::Int64(3),
            ..
        })
    ));
    assert!(matches!(
        &scan.argument_list[1],
        r::TvfArgument::Expr(r::Expr::Literal {
            value: r::Value::Int64(4),
            ..
        })
    ));
}

#[test]
fn every_catalog_signature_enforces_its_argument_modes() {
    for (argument, sql) in [
        (
            TableValuedFunctionArgument::scalar("value", Type::Int64).positional_only(),
            "SELECT out FROM overloaded(value => 1)",
        ),
        (
            TableValuedFunctionArgument::scalar("value", Type::Int64).named_only(),
            "SELECT out FROM overloaded(1)",
        ),
    ] {
        let catalog = named_overload_catalog(vec![vec![argument]]);
        let error = analyze(sql, &catalog).unwrap_err();
        assert_eq!(
            error.analysis_kind(),
            Some(bigquerysql::AnalysisKind::NoMatchingSignature)
        );
    }
    let catalog = named_overload_catalog(vec![
        vec![TableValuedFunctionArgument::scalar("named", Type::Int64).named_only()],
        vec![TableValuedFunctionArgument::scalar("positional", Type::Int64).positional_only()],
    ]);
    let sql = "SELECT out FROM overloaded(1)";
    let statement = analyzed_against(&catalog, sql);
    assert!(tvf_scan(&statement).function_call_signature.arguments[0].positional_only);
}

#[test]
fn named_overloads_with_incompatible_argument_kinds_remain_explicitly_unported() {
    let catalog = named_overload_catalog(vec![
        vec![TableValuedFunctionArgument::scalar("input", Type::Int64)],
        vec![TableValuedFunctionArgument::any_relation().with_name("input")],
    ]);
    let error = analyze("SELECT out FROM overloaded(input => (SELECT 1))", &catalog).unwrap_err();
    assert!(matches!(error, Error::Unsupported { feature } if feature.contains("kind")));
}

#[test]
fn named_catalog_arguments_fill_skipped_optional_slots_before_later_arguments() {
    let catalog = named_overload_catalog(vec![vec![
        TableValuedFunctionArgument::scalar("lo", Type::Int64),
        TableValuedFunctionArgument::scalar("hi", Type::Int64).optional(Some(r::Value::Int64(2))),
        TableValuedFunctionArgument::scalar("finish", Type::Int64)
            .optional(Some(r::Value::Int64(3))),
    ]]);
    let sql = "SELECT out FROM overloaded(lo => 1, finish => 4)";
    let statement = analyzed_against(&catalog, sql);
    let values: Vec<_> = tvf_scan(&statement)
        .argument_list
        .iter()
        .map(|argument| {
            let r::TvfArgument::Expr(r::Expr::Literal {
                value: r::Value::Int64(value),
                ..
            }) = argument
            else {
                panic!("the call must bind three integer literals");
            };
            *value
        })
        .collect();
    assert_eq!(values, [1, 2, 4]);
}

#[test]
fn a_pipe_call_is_refused_when_no_signature_carries_a_relation_argument() {
    let catalog = SimpleCatalog::new().with_table_valued_function(SimpleTableValuedFunction::new(
        ["one_scalar_or_two_scalars"],
        vec![
            TableValuedFunctionSignature {
                arguments: vec![TableValuedFunctionArgument::positional(Type::Int64)],
                result: TableValuedFunctionResult::RelationWithSchema(one_int64_column()),
            },
            TableValuedFunctionSignature {
                arguments: vec![
                    TableValuedFunctionArgument::positional(Type::Int64),
                    TableValuedFunctionArgument::positional(Type::Int64),
                ],
                result: TableValuedFunctionResult::RelationWithSchema(one_int64_column()),
            },
        ],
        TableValuedFunctionOutput::Fixed(one_int64_column()),
    ));
    let sql = "SELECT 1 AS x |> CALL one_scalar_or_two_scalars(2)";
    let error = analyze(sql, &catalog).expect_err("no signature here takes the pipe input table");
    assert_eq!(
        error.upstream_string(),
        "ERROR: Table-valued function one_scalar_or_two_scalars does not have a relation \
         argument for the input table [at 1:23]",
        "this pins the port's answer, which is *not* BigQuery's: with one signature to read, \
         `SELECT 1 AS a |> CALL sq_scratch.zz_tvfnamed_f(lo => 1, hi => 2)` dry-runs to \
         `Table-valued function cannot be called with pipe CALL syntax because its signature \
         does not include a table-typed argument; Supported signature: \
         sq_scratch.zz_tvfnamed_f(lo => INT64, hi => INT64) at [1:23]` (2026-09-11, \
         bigquerytest-503519), and this port answers that sentence wherever one signature is \
         readable -- GRAPH_EXPAND included, off the signature its property graph reference \
         resolves to. An overloaded TVF has no single signature to name in the \
         `Supported signature:` line, and no overloaded table-valued function was found among \
         the builtins whose signature line is reachable, so which candidate the service would \
         name there is unmeasured"
    );
}

#[test]
fn a_history_timestamp_subquery_in_an_unmeasured_statement_stays_unported() {
    let refused = analyze(
        "INSERT INTO KeyValue (Key) SELECT Key FROM APPENDS(TABLE KeyValue, \
         (SELECT CURRENT_TIMESTAMP()), NULL)",
        &catalog(),
    )
    .expect_err("an INSERT whose query holds a history timestamp subquery is refused");
    assert!(
        refused.is_unsupported(),
        "only query, CREATE TABLE and CREATE MATERIALIZED VIEW statements were measured to \
         refuse, and CREATE VIEW and CREATE TABLE FUNCTION to accept (dry runs 2026-09-24). \
         Got: {refused:?}"
    );
}

#[derive(Debug)]
struct RefusesWithoutAReason {
    name_path: Vec<String>,
    signatures: Vec<TableValuedFunctionSignature>,
}

impl TableValuedFunction for RefusesWithoutAReason {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn name_path(&self) -> &[String] {
        &self.name_path
    }

    fn signatures(&self) -> &[TableValuedFunctionSignature] {
        &self.signatures
    }

    fn uses_upper_case_sql_name(&self) -> bool {
        false
    }

    fn body_instantiation_not_ported(&self) -> Option<String> {
        None
    }

    fn resolve(
        &self,
        _matched_signature: &TableValuedFunctionSignature,
        _actual_arguments: &[r::ConcreteTvfArgument],
    ) -> Result<Vec<Column>, String> {
        Err(String::new())
    }
}

#[test]
fn a_catalog_tvf_refusing_without_a_reason_is_still_an_invalid_call() {
    let catalog = SimpleCatalog::new().with_table_valued_function(RefusesWithoutAReason {
        name_path: vec!["refuses_without_a_reason".to_owned()],
        signatures: vec![TableValuedFunctionSignature {
            arguments: vec![TableValuedFunctionArgument::positional(Type::Int64)],
            result: TableValuedFunctionResult::AnyRelation,
        }],
    });
    let error = analyze("SELECT * FROM refuses_without_a_reason(1)", &catalog)
        .expect_err("the host catalog refused the call");
    assert_eq!(
        error.upstream_string(),
        "ERROR: Invalid table-valued function refuses_without_a_reason [at 1:15]",
        "the wrapper's line is all that is rendered of a catalog refusal, so an empty reason \
         changes nothing about it"
    );
}

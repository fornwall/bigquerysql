use super::{
    ACCEPTED_OUTRIGHT, analyzed_against, assert_replies_against, assert_well_formed,
    rejected_against,
};

use bigquerysql::resolved::visit::{Node, NodeMut, Visitable, VisitableMut};
use bigquerysql::{
    AnalysisKind, Column, Error, SimpleCatalog, SimpleTable, Type,
    catalog::{
        SimpleConnection, SimpleModel, SimpleTableValuedFunction, TableValuedFunction,
        TableValuedFunctionArgument, TableValuedFunctionOutput, TableValuedFunctionResult,
        TableValuedFunctionSignature,
    },
    resolved as r,
    types::StructField,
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

/// A host TVF whose `resolve` transforms its input schema.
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
        let mut schema = concrete_relation(&actual_arguments[0]).clone();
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

fn one_int64_column() -> Vec<Column> {
    vec![Column::new("out", Type::Int64)]
}

fn analyzed(sql: &str) -> r::Statement {
    analyzed_against(&catalog(), sql)
}

#[track_caller]
fn assert_upstream_replies(cases: &[(&str, &str)]) {
    assert_replies_against(&catalog(), cases, Error::upstream_string);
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
        .expect("a TVF scan")
}

fn column_names(columns: &[r::ResolvedColumn]) -> Vec<&str> {
    columns.iter().map(|column| column.name.as_ref()).collect()
}

fn int64_literal(argument: &r::TvfArgument) -> i64 {
    match argument {
        r::TvfArgument::Expr(r::Expr::Literal {
            value: r::Value::Int64(value),
            ..
        }) => *value,
        other => panic!("expected an INT64 literal, got {other:?}"),
    }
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
        if relation_present {
            assert!(matches!(scan.argument_list[1], r::TvfArgument::Relation(_)));
        } else {
            assert!(matches!(scan.argument_list[1], r::TvfArgument::Omitted));
        }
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
fn a_pipe_call_with_an_uncertain_optional_placement_is_unsupported() {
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
        let error = rejected_against(&catalog, "FROM KeyValue |> CALL optional_inputs()");
        assert!(error.is_unsupported(), "{error:?}");
    }
    let catalog = catalog().with_table_valued_function(fixed_output(
        "optional_inputs",
        vec![
            TableValuedFunctionArgument::any_relation(),
            TableValuedFunctionArgument::positional(Type::Int64).optional(Some(r::Value::Int64(1))),
        ],
        one_int64_column(),
    ));
    let statement = analyzed_against(&catalog, "FROM KeyValue |> CALL optional_inputs()");
    assert!(matches!(
        tvf_scan(&statement).argument_list[0],
        r::TvfArgument::Relation(_)
    ));
}

#[test]
fn a_catalog_default_must_match_a_concrete_scalar_type() {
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
        let error = rejected_against(&catalog, "SELECT * FROM optional_input()");
        assert!(error.is_unsupported(), "{error:?}");
    }
}

#[test]
fn a_skipped_optional_model_is_unsupported() {
    let catalog = catalog().with_table_valued_function(fixed_output(
        "optional_inputs",
        vec![
            TableValuedFunctionArgument::any_model().optional(None),
            TableValuedFunctionArgument::scalar("mode", Type::String).optional(None),
        ],
        one_int64_column(),
    ));
    let error = rejected_against(&catalog, "SELECT * FROM optional_inputs(mode => 'text')");
    assert!(error.is_unsupported(), "{error:?}");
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
    assert_eq!(
        rejected_against(&catalog, "SELECT * FROM optional_input(DESCRIPTOR(Key))").message(),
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
        let error = rejected_against(&catalog, sql);
        assert_eq!(
            error.analysis_kind(),
            Some(AnalysisKind::NoMatchingSignature),
            "for `{sql}`"
        );
        assert!(error.position().is_some(), "for `{sql}`");
        assert!(error.message().ends_with(reason), "for `{sql}`: {error:?}");
    }
}

#[test]
fn removing_a_required_or_defaulted_slot_invalidates_the_tree() {
    for argument in [
        TableValuedFunctionArgument::positional(Type::Int64),
        TableValuedFunctionArgument::positional(Type::Int64).optional(Some(r::Value::Int64(2))),
    ] {
        let catalog = catalog().with_table_valued_function(fixed_output(
            "required_input",
            vec![argument],
            one_int64_column(),
        ));
        let mut statement = analyzed_against(&catalog, "SELECT * FROM required_input(1)");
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

// Upstream's sentences; BigQuery words GAP_FILL's relation slot the same way, `('table')`
// included.
#[test]
fn an_argument_of_the_wrong_kind_answers_the_slots_kind_sentence() {
    assert_upstream_replies(&[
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
        (
            "SELECT out FROM takes_a_model(TABLE KeyValue, MODEL no_such_model)",
            "ERROR: Model not found: no_such_model [at 1:53]",
        ),
        (
            "SELECT out FROM takes_a_model(TABLE KeyValue, 1)",
            "ERROR: Table-valued function TAKES_A_MODEL argument 2 ('model_arg') must be a model \
             specified with the MODEL keyword [at 1:47]",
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
    ]);
}

#[test]
fn a_slots_kind_comes_from_the_signature_whatever_the_calls_arity() {
    assert_upstream_replies(&[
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
        (
            "SELECT out FROM scalar_only((SELECT 1, 2), 3)",
            "ERROR: Scalar subquery cannot have more than one column unless using SELECT AS \
             STRUCT to build STRUCT values [at 1:29]",
        ),
    ]);
}

#[test]
fn only_a_catalog_that_asks_for_it_upper_cases_the_name_in_a_message() {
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
    // BigQuery spells a stored routine as its catalog does, so stored routines leave
    // upper-casing off.
    assert_replies_against(
        &catalog,
        &[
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
        ],
        Error::upstream_string,
    );
}

// BigQuery's grammar has no graph argument to a table-valued function.
#[test]
fn a_graph_argument_is_unsupported() {
    let error = rejected_against(
        &catalog(),
        "SELECT * FROM tvf_one_relation_arg_with_fixed_output(GRAPH g)",
    );
    assert!(error.is_unsupported(), "{error:?}");
}

#[test]
fn a_model_argument_holds_the_catalogs_model() {
    let statement = analyzed(
        "SELECT out FROM takes_a_model(TABLE KeyValue, MODEL nested_catalog.onedoublemodel)",
    );
    let scan = tvf_scan(&statement);
    let r::TvfArgument::Model(model) = &scan.argument_list[1] else {
        panic!("a model argument")
    };
    assert_eq!(
        (model.name(), model.full_name()),
        (
            "OneDoubleModel",
            "nested_catalog.OneDoubleModel".to_string()
        ),
    );
    assert_eq!(scan.signature.arguments[1], r::ConcreteTvfArgument::Model);
}

#[test]
fn a_connection_argument_holds_the_catalogs_connection() {
    let statement =
        analyzed("SELECT out FROM takes_a_connection(CONNECTION nested_catalog.NestedConnection)");
    let scan = tvf_scan(&statement);
    let r::TvfArgument::Connection(connection) = &scan.argument_list[0] else {
        panic!("a connection argument")
    };
    assert_eq!(connection.name(), "NestedConnection");
    assert_eq!(
        scan.signature.arguments[0],
        r::ConcreteTvfArgument::Connection
    );
}

#[test]
fn a_connection_property_list_is_refused_at_the_connection_clause() {
    assert_replies_against(
        &catalog(),
        &[
            (
                "SELECT * FROM takes_a_connection(CONNECTION (key1=\"connection1\", \
                 key2=connection2))",
                "Multiple connections in CONNECTION clause is not supported at [1:34]",
            ),
            (
                "SELECT * FROM takes_a_connection(CONNECTION (key1=\"connection1\", \
                 KEY1=connection2))",
                "Multiple connections in CONNECTION clause is not supported at [1:34]",
            ),
            (
                "SELECT * FROM takes_a_connection(CONNECTION (key1=123))",
                "Multiple connections in CONNECTION clause is not supported at [1:34]",
            ),
            (
                "SELECT * FROM takes_a_connection(CONNECTION (key1=connection1))",
                "Multiple connections in CONNECTION clause is not supported at [1:34]",
            ),
        ],
        Error::bigquery_string,
    );
}

#[test]
fn a_descriptor_resolves_names_against_the_sibling_relation() {
    let statement = analyzed(
        "SELECT * FROM tvf_one_descriptor_resolved_names_one_relation_arg(DESCRIPTOR(int64a, \
         int64b), (SELECT Key AS int64a, Key AS int64b FROM KeyValue))",
    );
    let scan = tvf_scan(&statement);
    let descriptor = scan.argument_list[0].as_descriptor().expect("a descriptor");
    let relation = scan.argument_list[1].as_relation().expect("a relation");
    assert_eq!(descriptor.descriptor_column_name_list, ["int64a", "int64b"]);
    assert_eq!(
        descriptor.descriptor_column_list[0].id,
        relation.argument_column_list[0].id
    );
    // The resolved column keeps its own name; the name list records what was written.
    assert_eq!(descriptor.descriptor_column_list[0].name.as_ref(), "Key");

    // A slot with no resolution offset resolves no names, so any name is accepted.
    let unresolved = analyzed(
        "SELECT * FROM tvf_one_relation_arg_one_descriptor((SELECT CAST(42 AS INT64) AS int64a), \
         DESCRIPTOR(anything_at_all))",
    );
    let plain = tvf_scan(&unresolved).argument_list[1]
        .as_descriptor()
        .expect("a descriptor");
    assert!(plain.descriptor_column_list.is_empty());
    assert_eq!(plain.descriptor_column_name_list, ["anything_at_all"]);
}

#[test]
fn a_descriptor_needs_a_query_relation_at_its_resolution_offset() {
    assert_upstream_replies(&[
        (
            "SELECT out FROM descriptor_over_a_scalar_slot(1, DESCRIPTOR(x))",
            "ERROR: DESCRIPTOR specifies resolving names from non-table argument 0 [at 1:50]",
        ),
        // A TABLE clause matches a relation slot but offers a descriptor no scope.
        (
            "SELECT * FROM tvf_one_relation_arg_one_descriptor_resolved_names(TABLE KeyValue, \
             DESCRIPTOR(int64a))",
            "ERROR: DESCRIPTOR specifies resolving names from non-table argument 0 [at 1:82]",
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
    ]);
}

// The `Argument types:` listing spells a model and a connection by kind and a descriptor as
// INT64, unlike a signature's `ANY MODEL` and `ANY DESCRIPTOR`.
#[test]
fn the_argument_types_listing_spells_each_argument_kind() {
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
        assert_eq!(
            rejected_against(&catalog(), sql).upstream_string(),
            format!(
                "ERROR: No matching signature for scalar_only\n  Argument types: {listed}\n  \
                 Signature: SCALAR_ONLY(INT64)\n    Argument 1: expected INT64, found {listed} \
                 [at 1:17]"
            ),
        );
    }
}

// BigQuery offers no `Did you mean` for a table-valued function, unlike a scalar function.
#[test]
fn a_missing_table_valued_function_is_never_offered_a_near_name() {
    assert_upstream_replies(&[
        ("SELECT out FROM scalar_only(1)", ACCEPTED_OUTRIGHT),
        (
            "SELECT out FROM scalar_onl(1)",
            "ERROR: Table-valued function not found: scalar_onl [at 1:17]",
        ),
        (
            "SELECT out FROM key_value_shaped(TABLE KeyValue)",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT out FROM key_value_shape(TABLE KeyValue)",
            "ERROR: Table-valued function not found: key_value_shape [at 1:17]",
        ),
    ]);
}

// BigQuery lists GAP_FILL's relation the same way, a written `$a` alias included.
#[test]
fn an_unnamed_relation_column_is_listed_as_a_bare_type() {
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
        let refused = rejected_against(&catalog(), &sql).upstream_string();
        assert!(
            refused.contains(&format!("\n  Argument types: {listed}, INT64\n")),
            "for `{sql}`: {refused}"
        );
    }
}

#[test]
fn a_relation_argument_carries_its_own_scan_and_schema() {
    let statement =
        analyzed("SELECT * FROM tvf_one_relation_arg_with_fixed_output(TABLE KeyValue)");
    let scan = tvf_scan(&statement);
    let relation = scan.argument_list[0].as_relation().expect("a relation");
    let r::Scan::Table(table) = &*relation.scan else {
        panic!("a table scan")
    };
    assert_eq!(table.node_source, Some(r::NodeSource::TableClause));
    assert_eq!(
        column_names(&relation.argument_column_list),
        ["Key", "Value"]
    );
    // The concrete signature records the actual schema; the call signature keeps ANY TABLE.
    assert_eq!(
        scan.signature.arguments,
        [r::ConcreteTvfArgument::Relation(vec![
            Column::new("Key", Type::Int64),
            Column::new("Value", Type::String),
        ])],
    );
}

#[test]
fn an_argument_never_fills_a_slot_of_another_kind() {
    for sql in [
        "SELECT out FROM scalar_only(TABLE KeyValue)",
        "SELECT * FROM tvf_one_relation_arg_with_fixed_output(TABLE KeyValue, 1)",
        "SELECT out FROM takes_a_model(MODEL nested_catalog.onedoublemodel, TABLE KeyValue)",
        "SELECT out FROM scalar_only(MODEL nested_catalog.onedoublemodel)",
    ] {
        let refused = rejected_against(&catalog(), sql).upstream_string();
        assert!(
            refused.contains("No matching signature"),
            "for `{sql}`: {refused}"
        );
    }

    // A parenthesized query in a scalar slot is a scalar subquery, not a relation.
    let statement = analyzed("SELECT out FROM scalar_only((SELECT 1))");
    assert!(matches!(
        tvf_scan(&statement).argument_list[0].as_expr(),
        Some(r::Expr::SubqueryExpr(_))
    ));
}

// BigQuery answers GAP_FILL and VECTOR_SEARCH alike: at the name.
#[test]
fn an_undeclared_argument_name_is_refused_at_the_name() {
    assert_upstream_replies(&[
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
    ]);
}

// BigQuery binds named arguments in signature-slot order too.
#[test]
fn named_arguments_bind_in_signature_order() {
    let statement = analyzed(
        "SELECT arg0 FROM ScalarArgsOfCollatableTypes(arg2 => ('c', 1), arg1 => ['b'], \
         arg0 => 'a')",
    );
    let types: Vec<String> = tvf_scan(&statement)
        .argument_list
        .iter()
        .map(|argument| argument.as_expr().expect("a scalar").ty().to_string())
        .collect();
    assert_eq!(types, ["STRING", "ARRAY<STRING>", "STRUCT<STRING, INT64>"]);
}

// BigQuery positions a named slot's kind sentence at the value, as here.
#[test]
fn a_named_non_scalar_slot_answers_its_kind_sentence_at_the_value() {
    assert_upstream_replies(&[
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
    ]);
}

#[test]
fn a_named_relation_slot_takes_a_subquery() {
    let statement = analyzed("SELECT out FROM named_relation_arg(table => (SELECT 1 AS x))");
    assert!(
        tvf_scan(&statement).argument_list[0]
            .as_relation()
            .is_some()
    );
}

#[test]
fn overloads_of_different_arities_each_resolve_the_call_that_fits() {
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
        analyzed_against(&catalog, sql);
    }
}

// With several signatures upstream answers only `No matching signature for table valued
// function`; BigQuery has no overloaded TVF to measure, so these pin this analyzer's answers.
#[test]
fn several_signatures_report_the_argument_error() {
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
    assert_replies_against(
        &catalog,
        &[
            (
                "SELECT out FROM one_relation_or_one_relation_and_one_scalar(1)",
                "ERROR: Table-valued function one_relation_or_one_relation_and_one_scalar \
                 argument 1 must be a relation (i.e. table subquery) [at 1:61]",
            ),
            (
                "SELECT out FROM one_relation_or_one_relation_and_one_scalar((SELECT 1, 2), 3, 4)",
                "ERROR: Scalar subquery cannot have more than one column unless using SELECT AS \
                 STRUCT to build STRUCT values [at 1:61]",
            ),
        ],
        Error::upstream_string,
    );
}

// A relation slot reads `(SELECT ...)` as a relation and a scalar slot as a scalar subquery,
// so the slot kind must be known before the argument resolves.
#[test]
fn overloads_disagreeing_on_a_slots_kind_are_unsupported() {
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
    let error = rejected_against(
        &catalog,
        "SELECT out FROM tvf_overload_int64_or_relation_arg(TABLE KeyValue)",
    );
    assert!(
        matches!(&error, Error::Unsupported { feature } if feature.contains("overloads disagree")),
        "{error:?}"
    );
}

#[test]
fn the_dump_marks_each_scan_a_table_clause_built() {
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
        (
            "SELECT * FROM KeyValue",
            0,
            "TableScan(KeyValue) [KeyValue.Key#1, KeyValue.Value#2] column_index_list=[0, 1]",
        ),
    ] {
        let dump = analyzed(sql).debug_string();
        assert!(
            dump.lines().any(|line| line.trim() == stamped),
            "for `{sql}`:\n{dump}"
        );
        assert_eq!(
            dump.matches("node_source=").count(),
            table_clauses,
            "for `{sql}`:\n{dump}"
        );
    }
}

#[test]
fn a_relation_of_the_required_shape_is_projected_and_cast_into_it() {
    let statement = analyzed("SELECT out FROM key_value_shaped(TABLE KeyValue)");
    assert_eq!(column_names(&tvf_scan(&statement).column_list), ["out"]);

    // A reordering computes nothing: each provided column is reused in the required order.
    let statement = analyzed("SELECT out FROM key_value_shaped((SELECT 'v' AS Value, 1 AS Key))");
    let relation = tvf_scan(&statement).argument_list[0]
        .as_relation()
        .expect("a relation");
    let r::Scan::Project(project) = &*relation.scan else {
        panic!("a project scan")
    };
    assert!(project.exprs.is_empty(), "{:?}", project.exprs);
    assert_eq!(column_names(&project.column_list), ["Key", "Value"]);
    assert_eq!(relation.argument_column_list, project.column_list);

    // A column that coerces implicitly is cast.
    let statement = analyzed("SELECT out FROM score_shaped((SELECT 1 AS Score))");
    let relation = tvf_scan(&statement).argument_list[0]
        .as_relation()
        .expect("a relation");
    let r::Scan::Project(project) = &*relation.scan else {
        panic!("a project scan")
    };
    let [computed] = project.exprs.as_slice() else {
        panic!("one computed column, got {:?}", project.exprs)
    };
    assert_eq!(computed.column.name.as_ref(), "Score");
    assert_eq!(computed.column.ty, Type::Float64);
    assert!(
        matches!(&computed.expr, r::Expr::Cast { ty, .. } if *ty == Type::Float64),
        "{:?}",
        computed.expr
    );

    // A signature taking extras drops the extra column.
    let statement = analyzed(
        "SELECT out FROM key_value_shaped_taking_extras((SELECT 1 AS Key, 'v' AS Value, \
         2 AS more))",
    );
    let relation = tvf_scan(&statement).argument_list[0]
        .as_relation()
        .expect("a relation");
    assert_eq!(
        column_names(&relation.argument_column_list),
        ["Key", "Value"]
    );
}

#[test]
fn a_relation_of_another_shape_is_refused_at_the_argument() {
    assert_upstream_replies(&[
        (
            "SELECT out FROM key_value_shaped((SELECT 1 AS Key))",
            "ERROR: Required column \"Value\" not found in table passed as argument 1 of \
             KEY_VALUE_SHAPED(TABLE<Key INT64, Value STRING>) [at 1:34]",
        ),
        (
            "SELECT out FROM key_value_shaped((SELECT 1 AS Key, 2 AS Value))",
            "ERROR: Invalid type INT64 for column \"Value STRING\" of argument 1 of \
             KEY_VALUE_SHAPED(TABLE<Key INT64, Value STRING>) [at 1:34]",
        ),
        (
            "SELECT out FROM key_value_shaped((SELECT 1 AS Key, 'v' AS Value, 2 AS more))",
            "ERROR: Function does not allow extra input column named \"more\" for argument 1 of \
             KEY_VALUE_SHAPED(TABLE<Key INT64, Value STRING>) [at 1:34]",
        ),
        // A duplicate is decided case-insensitively, ahead of the extra-column rule.
        (
            "SELECT out FROM key_value_shaped_taking_extras((SELECT 1 AS Key, 'v' AS Value, \
             2 AS key))",
            "ERROR: Table-valued function does not allow duplicate input columns named \"key\" \
             for argument 1 of KEY_VALUE_SHAPED_TAKING_EXTRAS(TABLE<Key INT64, Value STRING>) \
             [at 1:48]",
        ),
    ]);
}

#[test]
fn nested_relation_arguments_are_bounded_by_the_parsers_depth_guard() {
    let statement = analyzed(
        "SELECT * FROM tvf_one_relation_arg_with_fixed_output(TABLE \
         tvf_one_relation_arg_with_fixed_output(TABLE KeyValue))",
    );
    let inner = tvf_scan(&statement).argument_list[0]
        .as_relation()
        .expect("a relation");
    let r::Scan::Tvf(inner) = &*inner.scan else {
        panic!("a nested TVF scan")
    };
    assert_eq!(inner.node_source, Some(r::NodeSource::TableClause));

    // The depth guard, not the byte budget, must refuse the chain, or acceptance would
    // depend on the build profile.
    crate::stack_budget::on_the_parser_stack_budget(|| {
        let mut deep = String::from("SELECT * FROM KeyValue");
        for _ in 0..600 {
            deep = format!("tvf_one_relation_arg_with_fixed_output(TABLE {deep})");
        }
        let error = parse(&format!("SELECT * FROM {deep}")).expect_err("too deep");
        assert!(matches!(error, Error::Parse { .. }), "{error:?}");
    });
}

#[test]
fn a_forwarding_tvf_answers_the_schema_of_each_relation_it_is_called_with() {
    for (sql, schema) in [
        (
            "SELECT * FROM forward_input(TABLE KeyValue)",
            vec![
                Column::new("Key", Type::Int64),
                Column::new("Value", Type::String),
            ],
        ),
        (
            "SELECT * FROM forward_input((SELECT 1 AS a, 'x' AS b, 2.5 AS c))",
            vec![
                Column::new("a", Type::Int64),
                Column::new("b", Type::String),
                Column::new("c", Type::Float64),
            ],
        ),
    ] {
        let statement = analyzed(sql);
        let scan = tvf_scan(&statement);
        assert_eq!(concrete_relation(&scan.signature.arguments[0]), &schema);
        assert_eq!(scan.signature.result_schema, schema);
        let columns: Vec<_> = scan
            .column_list
            .iter()
            .map(|column| Column::new(column.name.as_ref(), column.ty.clone()))
            .collect();
        assert_eq!(columns, schema);
    }
}

#[test]
fn a_host_tvf_can_transform_its_input_schema() {
    let statement = analyzed("SELECT * FROM appends_an_offset(TABLE KeyValue)");
    let scan = tvf_scan(&statement);
    assert_eq!(
        scan.signature.result_schema,
        vec![
            Column::new("Key", Type::Int64),
            Column::new("Value", Type::String),
            Column::new("offset", Type::Int64),
        ],
    );
    assert_eq!(column_names(&scan.column_list), ["Key", "Value", "offset"]);
}

#[test]
fn appended_columns_follow_the_input_schema() {
    let appending = analyzed("SELECT * FROM tvf_append_columns(TABLE KeyValue)");
    assert_eq!(
        tvf_scan(&appending).signature.result_schema,
        vec![
            Column::new("Key", Type::Int64),
            Column::new("Value", Type::String),
            Column::new("append_col_int64", Type::Int64),
            Column::new("append_col_string", Type::String),
        ],
    );
    let forwarding = analyzed("SELECT * FROM tvf_append_no_column(TABLE KeyValue)");
    assert_eq!(
        tvf_scan(&forwarding).signature.result_schema,
        vec![
            Column::new("Key", Type::Int64),
            Column::new("Value", Type::String),
        ],
    );
}

#[test]
fn an_appended_column_named_like_an_input_column_invalidates_the_call() {
    assert_upstream_replies(&[
        (
            "SELECT * FROM tvf_append_columns((SELECT 1 AS append_col_int64))",
            "ERROR: Invalid table-valued function tvf_append_columns [at 1:15]",
        ),
        (
            "SELECT * FROM KeyValue JOIN tvf_append_columns((SELECT 'x' AS append_col_string))",
            "ERROR: Invalid table-valued function tvf_append_columns [at 1:29]",
        ),
    ]);
    let no_collision =
        analyzed("SELECT * FROM tvf_append_columns((SELECT 1 AS append_col_int64_but_longer))");
    assert_eq!(tvf_scan(&no_collision).signature.result_schema.len(), 3);
}

#[test]
#[should_panic(expected = "appends the name append_col_int64 twice")]
fn an_appended_column_list_repeating_a_name_panics() {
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
fn appending_to_a_relation_of_a_fixed_schema_panics() {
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

// The declared result and the output schema are separate: the dump's `tvf=` line prints the
// declared one.
#[test]
fn a_fixed_output_tvf_returns_its_output_schema() {
    let two_columns = bool_and_bytes_columns();
    let catalog = SimpleCatalog::new().with_table_valued_function(SimpleTableValuedFunction::new(
        ["declares_no_columns_and_returns_two"],
        vec![TableValuedFunctionSignature {
            arguments: Vec::new(),
            result: TableValuedFunctionResult::RelationWithSchema(Vec::new()),
        }],
        TableValuedFunctionOutput::Fixed(two_columns.clone()),
    ));
    let sql = "SELECT * FROM declares_no_columns_and_returns_two()";
    let statement = analyze(sql, &catalog).unwrap().into_statement();
    assert_well_formed(sql, &statement);
    let scan = tvf_scan(&statement);
    assert_eq!(scan.signature.result_schema, two_columns);
    assert_eq!(
        scan.function_call_signature.result,
        TableValuedFunctionResult::RelationWithSchema(Vec::new()),
    );
    assert_eq!(
        column_names(&scan.column_list),
        ["column_bool", "column_bytes"]
    );
}

#[test]
#[should_panic(expected = "a TVF name path is never empty")]
fn a_tvf_without_a_name_panics() {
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
fn a_tvf_without_a_signature_panics() {
    SimpleTableValuedFunction::new(
        ["f"],
        Vec::new(),
        TableValuedFunctionOutput::Fixed(one_int64_column()),
    );
}

#[test]
#[should_panic(expected = "f declares a signature whose result is ANY TABLE")]
fn a_fixed_output_tvf_with_an_any_table_result_panics() {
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
fn a_forwarding_tvf_whose_first_argument_is_not_a_relation_panics() {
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
fn a_forwarding_tvf_with_a_declared_result_panics() {
    SimpleTableValuedFunction::new(
        ["f"],
        vec![TableValuedFunctionSignature {
            arguments: vec![TableValuedFunctionArgument::any_relation()],
            result: TableValuedFunctionResult::RelationWithSchema(one_int64_column()),
        }],
        TableValuedFunctionOutput::ForwardInput,
    );
}

fn overloaded_catalog(arguments: Vec<Vec<TableValuedFunctionArgument>>) -> SimpleCatalog {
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
fn named_arguments_select_the_overload_they_fit() {
    for (signatures, sql, first_slot, values) in [
        (
            vec![
                vec![TableValuedFunctionArgument::scalar("lo", Type::Int64)],
                vec![
                    TableValuedFunctionArgument::scalar("lo", Type::Int64),
                    TableValuedFunctionArgument::scalar("hi", Type::Int64),
                ],
            ],
            "SELECT out FROM overloaded(hi => 2, lo => 1)",
            "lo",
            [1, 2],
        ),
        (
            vec![
                vec![
                    TableValuedFunctionArgument::scalar("lo", Type::Float64),
                    TableValuedFunctionArgument::scalar("hi", Type::Float64),
                ],
                vec![
                    TableValuedFunctionArgument::scalar("hi", Type::Int64),
                    TableValuedFunctionArgument::scalar("lo", Type::Int64),
                ],
            ],
            "SELECT out FROM overloaded(lo => 1, hi => 2)",
            "hi",
            [2, 1],
        ),
        (
            vec![
                vec![
                    TableValuedFunctionArgument::scalar("arg_a", Type::Int64).positional_only(),
                    TableValuedFunctionArgument::scalar("arg_b", Type::Int64).positional_only(),
                ],
                vec![
                    TableValuedFunctionArgument::scalar("arg_c", Type::Int64).named_only(),
                    TableValuedFunctionArgument::scalar("arg_d", Type::Int64).named_only(),
                ],
            ],
            "SELECT out FROM overloaded(arg_d => 4, arg_c => 3)",
            "arg_c",
            [3, 4],
        ),
    ] {
        let statement = analyzed_against(&overloaded_catalog(signatures), sql);
        let scan = tvf_scan(&statement);
        assert_eq!(
            scan.function_call_signature.arguments[0].name.as_deref(),
            Some(first_slot),
            "for `{sql}`"
        );
        let bound: Vec<i64> = scan.argument_list.iter().map(int64_literal).collect();
        assert_eq!(bound, values, "for `{sql}`");
    }
}

#[test]
fn a_signature_enforces_its_argument_modes() {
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
        let error = rejected_against(&overloaded_catalog(vec![vec![argument]]), sql);
        assert_eq!(
            error.analysis_kind(),
            Some(AnalysisKind::NoMatchingSignature),
            "for `{sql}`"
        );
    }
    let catalog = overloaded_catalog(vec![
        vec![TableValuedFunctionArgument::scalar("named", Type::Int64).named_only()],
        vec![TableValuedFunctionArgument::scalar("positional", Type::Int64).positional_only()],
    ]);
    let statement = analyzed_against(&catalog, "SELECT out FROM overloaded(1)");
    assert!(tvf_scan(&statement).function_call_signature.arguments[0].positional_only);
}

#[test]
fn named_overloads_of_different_argument_kinds_are_unsupported() {
    let catalog = overloaded_catalog(vec![
        vec![TableValuedFunctionArgument::scalar("input", Type::Int64)],
        vec![TableValuedFunctionArgument::any_relation().with_name("input")],
    ]);
    let error = rejected_against(&catalog, "SELECT out FROM overloaded(input => (SELECT 1))");
    assert!(
        matches!(&error, Error::Unsupported { feature } if feature.contains("kind")),
        "{error:?}"
    );
}

#[test]
fn a_named_argument_skips_optional_slots_that_take_their_defaults() {
    let catalog = overloaded_catalog(vec![vec![
        TableValuedFunctionArgument::scalar("lo", Type::Int64),
        TableValuedFunctionArgument::scalar("hi", Type::Int64).optional(Some(r::Value::Int64(2))),
        TableValuedFunctionArgument::scalar("finish", Type::Int64)
            .optional(Some(r::Value::Int64(3))),
    ]]);
    let statement = analyzed_against(&catalog, "SELECT out FROM overloaded(lo => 1, finish => 4)");
    let bound: Vec<i64> = tvf_scan(&statement)
        .argument_list
        .iter()
        .map(int64_literal)
        .collect();
    assert_eq!(bound, [1, 2, 4]);
}

// BigQuery answers a single-signature TVF with `Table-valued function cannot be called with
// pipe CALL syntax because its signature does not include a table-typed argument; Supported
// signature: ...`; which signature it would name for overloads is unmeasured.
#[test]
fn a_pipe_call_needs_a_signature_with_a_relation_argument() {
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
    assert_replies_against(
        &catalog,
        &[(
            "SELECT 1 AS x |> CALL one_scalar_or_two_scalars(2)",
            "ERROR: Table-valued function one_scalar_or_two_scalars does not have a relation \
             argument for the input table [at 1:23]",
        )],
        Error::upstream_string,
    );
}

// BigQuery refuses a history timestamp subquery in a query, CREATE TABLE and CREATE
// MATERIALIZED VIEW, and accepts one in CREATE VIEW and CREATE TABLE FUNCTION; other statements
// are unmeasured.
#[test]
fn a_history_timestamp_subquery_in_an_insert_is_unsupported() {
    let error = rejected_against(
        &catalog(),
        "INSERT INTO KeyValue (Key) SELECT Key FROM APPENDS(TABLE KeyValue, \
         (SELECT CURRENT_TIMESTAMP()), NULL)",
    );
    assert!(error.is_unsupported(), "{error:?}");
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
fn a_host_tvf_refusing_without_a_reason_invalidates_the_call() {
    let catalog = SimpleCatalog::new().with_table_valued_function(RefusesWithoutAReason {
        name_path: vec!["refuses_without_a_reason".to_owned()],
        signatures: vec![TableValuedFunctionSignature {
            arguments: vec![TableValuedFunctionArgument::positional(Type::Int64)],
            result: TableValuedFunctionResult::AnyRelation,
        }],
    });
    assert_replies_against(
        &catalog,
        &[(
            "SELECT * FROM refuses_without_a_reason(1)",
            "ERROR: Invalid table-valued function refuses_without_a_reason [at 1:15]",
        )],
        Error::upstream_string,
    );
}

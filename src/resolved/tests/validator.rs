use super::deep_chains::{DEEP, deep_chain};
use super::*;

#[test]
fn a_deep_join_spine_validates_without_recursing() {
    let stmt = Statement::Query(QueryStmt {
        hint_list: Vec::new(),
        is_value_table: false,
        output_columns: Vec::new(),
        query: Scan::Project(ProjectScan {
            hint_list: Vec::new(),
            is_ordered: false,
            input: ScanSpine::new(deep_chain(DEEP)),
            exprs: Vec::new(),
            column_list: Vec::new(),
            node_source: None,
        }),
    });
    assert_eq!(validate::validate(&stmt), Vec::new());
}

#[test]
fn system_call_identity_cannot_disagree_with_its_resolved_signature() {
    let procedure = SystemProcedure::AbortSession;
    let call = CallStmt {
        hint_list: Vec::new(),
        system_procedure: Some(procedure),
        procedure_name_path: procedure
            .name_path()
            .iter()
            .map(|part| (*part).to_owned())
            .collect(),
        signature: procedure.signature(0),
        argument_list: Vec::new(),
    };
    assert!(validate::validate(&Statement::Call(call.clone())).is_empty());
    let mut mismatched_name = call.clone();
    mismatched_name.procedure_name_path = vec!["user_procedure".to_owned()];
    assert!(!validate::validate(&Statement::Call(mismatched_name)).is_empty());
    let mut mismatched_arity = call;
    mismatched_arity.signature = procedure.signature(1);
    assert!(!validate::validate(&Statement::Call(mismatched_arity)).is_empty());
}

#[test]
fn graph_query_composition_is_walked_dumped_and_validated() {
    let stmt = graph_query_fixture();
    assert!(
        validate::validate(&stmt).is_empty(),
        "{:#?}",
        validate::validate(&stmt)
    );

    let kinds: Vec<_> = stmt.descendants().map(Node::kind).collect();
    assert_eq!(
        kinds,
        [
            "Statement",
            "QueryStmt",
            "OutputColumn",
            "Scan",
            "Scan",
            "Scan",
            "Scan",
            "ComputedColumn",
            "Expr",
            "Scan",
            "Scan",
            "ComputedColumn",
            "Expr",
            "ComputedColumn",
            "Expr",
        ]
    );

    assert_eq!(
        stmt.debug_string(),
        "\
QueryStmt
  output_columns:
    c := $graph.c#3 [INT64]
  GraphTableScan(catalog.graph) [$graph.a#1, $graph.c#3]
    shape: c#3 := ColumnRef($graph.b#2) [INT64]
    GraphLinearScan [$graph.a#1, $graph.b#2]
      ProjectScan [$graph.a#1]
        a#1 := Literal(Int64(1)) [INT64]
        SingleRowScan
      ProjectScan [$graph.a#1, $graph.b#2]
        b#2 := Literal(Int64(2)) [INT64]
        GraphRefScan [$graph.a#1]
"
    );
}

#[test]
fn nested_graph_operators_inherit_then_shadow_the_outer_predecessor() {
    let mut stmt = graph_query_fixture();
    let Statement::Query(QueryStmt {
        query: Scan::GraphTable(table),
        ..
    }) = &mut stmt
    else {
        unreachable!("fixture shape")
    };
    let Scan::GraphLinear(linear) = &mut *table.input_scan else {
        unreachable!("fixture shape")
    };
    let inherited = Scan::GraphRef(GraphRefScan {
        column_list: linear.scan_list[0].column_list().to_vec(),
    });
    let second = std::mem::replace(&mut linear.scan_list[1], Scan::SingleRow);
    let columns = second.column_list().to_vec();
    let following = Scan::GraphRef(GraphRefScan {
        column_list: columns.clone(),
    });
    linear.scan_list[1] = Scan::GraphLinear(GraphLinearScan {
        scan_list: vec![inherited, second, following.clone()],
        column_list: columns,
    });
    linear.scan_list.push(following);

    assert_eq!(validate::validate(&stmt), Vec::new());
}

#[test]
fn graph_reference_must_name_the_preceding_linear_operator() {
    let mut stmt = graph_query_fixture();
    let Statement::Query(QueryStmt {
        query: Scan::GraphTable(table),
        ..
    }) = &mut stmt
    else {
        unreachable!("fixture shape")
    };
    let Scan::GraphLinear(linear) = &mut *table.input_scan else {
        unreachable!("fixture shape")
    };
    let Scan::Project(second) = &mut linear.scan_list[1] else {
        unreachable!("fixture shape")
    };
    let Scan::GraphRef(reference) = &mut *second.input else {
        unreachable!("fixture shape")
    };
    reference.column_list[0] = ResolvedColumn::new(99, "$graph", "missing", Type::Int64);

    assert!(validate::validate(&stmt).contains(&validate::Violation {
        kind: validate::ViolationKind::BadGraphReference,
        node: "GraphRefScan",
        detail: "column #99 ($graph.missing) is not produced by the preceding operator".to_string(),
    }));
}

fn tvf_query_fixture() -> Statement {
    let stmt = tvf_query_fixture_carrying(Type::Int64, Value::Int64(1));
    assert_eq!(
        validate::validate(&stmt),
        Vec::new(),
        "the fixture is the tree a resolved `emit(1)` has, so every perturbation below starts \
         from green; a violation here is the fixture's bug and not the validator's"
    );
    stmt
}

fn tvf_query_fixture_carrying(argument_type: Type, argument_value: Value) -> Statement {
    let value = ResolvedColumn::new(1, "emit", "value", Type::Int64);
    let signature = TableValuedFunctionSignature {
        arguments: vec![TableValuedFunctionArgument::scalar(
            "n",
            argument_type.clone(),
        )],
        result: TableValuedFunctionResult::RelationWithSchema(vec![Column::new(
            "value",
            Type::Int64,
        )]),
    };
    Statement::Query(QueryStmt {
        hint_list: Vec::new(),
        output_columns: vec![OutputColumn {
            name: "value".into(),
            column: value.clone(),
        }],
        is_value_table: false,
        query: Scan::Tvf(Box::new(TvfScan {
            hint_list: Vec::new(),
            tvf: TableValuedFunctionIdentity::Catalog(Arc::new(SimpleTableValuedFunction::new(
                ["emit"],
                vec![signature.clone()],
                TableValuedFunctionOutput::Fixed(vec![Column::new("value", Type::Int64)]),
            ))),
            signature: ConcreteTvfSignature {
                arguments: vec![ConcreteTvfArgument::Scalar {
                    ty: argument_type.clone(),
                    literal_value: Some(argument_value.clone()),
                }],
                result_schema: vec![Column::new("value", Type::Int64)],
            },
            function_call_signature: signature,
            argument_list: vec![TvfArgument::Expr(Expr::Literal {
                value: argument_value,
                ty: argument_type,
                has_explicit_type: false,
                float_literal_id: crate::resolved::FloatLiteralId::default(),
            })],
            column_index_list: vec![0],
            alias: None,
            node_source: None,
            history_bounds: None,
            column_list: vec![value],
        })),
    })
}

fn perturbed_tvf_scan(stmt: &mut Statement) -> &mut TvfScan {
    let Statement::Query(query) = stmt else {
        unreachable!("fixture shape")
    };
    let Scan::Tvf(tvf) = &mut query.query else {
        unreachable!("fixture shape")
    };
    tvf
}

#[test]
fn omitted_tvf_arguments_require_optional_signature_slots() {
    let mut stmt = tvf_query_fixture();
    let tvf = perturbed_tvf_scan(&mut stmt);
    tvf.argument_list[0] = TvfArgument::Omitted;
    tvf.signature.arguments[0] = ConcreteTvfArgument::Omitted;
    tvf.function_call_signature.arguments[0].optional = true;
    assert!(validate::validate(&stmt).is_empty());

    perturbed_tvf_scan(&mut stmt)
        .function_call_signature
        .arguments[0]
        .optional = false;
    let violations = validate::validate(&stmt);
    assert!(violations.iter().any(|violation| {
        violation.kind == validate::ViolationKind::TypeMismatch
            && violation.detail == "required argument 1 is omitted"
    }));
}

#[test]
fn validator_checks_a_tvf_argument_type_against_the_concrete_signature() {
    let mut stmt = tvf_query_fixture();
    perturbed_tvf_scan(&mut stmt).signature.arguments[0] = ConcreteTvfArgument::Scalar {
        ty: Type::String,
        literal_value: Some(Value::Int64(1)),
    };

    let violations = validate::validate(&stmt);
    assert!(
        violations.iter().any(|violation| {
            violation.kind == validate::ViolationKind::TypeMismatch
                && violation.node == "TvfScan"
                && violation
                    .detail
                    .contains("signature argument has type STRING")
        }),
        "a scalar slot's type is the type its argument expression resolved to, so a slot that \
         disagrees is a tree the dumper spells wrong. Got: {violations:?}"
    );
}

#[test]
fn validator_checks_a_tvf_scalar_slot_carries_its_arguments_literal() {
    let mut stmt = tvf_query_fixture();
    perturbed_tvf_scan(&mut stmt).signature.arguments[0] = ConcreteTvfArgument::Scalar {
        ty: Type::Int64,
        literal_value: None,
    };

    let violations = validate::validate(&stmt);
    assert!(
        violations
            .iter()
            .any(|violation| violation.kind == validate::ViolationKind::LiteralValueMismatch),
        "a scalar slot must carry exactly the literal its argument expression holds — upstream's \
         `TVFInputArgumentType` keeps the value for a `ResolvedLiteral` and nothing otherwise, so \
         a slot that has forgotten one is a tree the dumper spells wrong. Got: {violations:?}"
    );
}

#[test]
fn validator_reads_two_nans_in_a_tvf_slot_as_the_same_value() {
    let stmt = tvf_query_fixture_carrying(Type::Float64, Value::Float64(f64::NAN));
    assert_eq!(
        validate::validate(&stmt),
        Vec::new(),
        "the slot's value and the argument's are clones of one expression, so this check must \
         never fire on a tree the analyzer built. `Value` derives `PartialEq`, under which \
         `Float64(NaN) != Float64(NaN)` — it therefore compares through `Value::equals`, which \
         mirrors upstream's `Value::Equals` in reading two NaNs as the same value"
    );
}

#[test]
fn validator_checks_a_tvf_output_name_against_the_concrete_signature() {
    let mut stmt = tvf_query_fixture();
    perturbed_tvf_scan(&mut stmt).column_list[0].name = Arc::from("wrong_name");

    let violations = validate::validate(&stmt);
    assert!(
        violations.iter().any(|violation| {
            violation.kind == validate::ViolationKind::TableIndexMismatch
                && violation.node == "TvfScan"
                && violation
                    .detail
                    .contains("signature column 0 is named value")
        }),
        "`column_index_list` points each produced column at its slot in the result schema, so a \
         name that disagrees with the slot it indexes is a tree the dumper spells wrong. Got: \
         {violations:?}"
    );
}

fn create_procedure_fixture() -> Statement {
    one_of_every_ddl_node()
        .into_iter()
        .find(|stmt| matches!(stmt, Statement::CreateProcedure(_)))
        .expect("one_of_every_ddl_node carries one CreateProcedureStmt")
}

fn perturbed_procedure(stmt: &mut Statement) -> &mut CreateProcedureStmt {
    let Statement::CreateProcedure(procedure) = stmt else {
        unreachable!("fixture shape")
    };
    procedure
}

fn procedure_violation(stmt: &Statement, kind: validate::ViolationKind, detail: &str) -> bool {
    validate::validate(stmt).iter().any(|violation| {
        violation.kind == kind
            && violation.node == "CreateProcedureStmt"
            && violation.detail.contains(detail)
    })
}

#[test]
fn validator_checks_a_procedures_argument_names_against_its_signature() {
    let mut stmt = create_procedure_fixture();
    assert_eq!(
        validate::validate(&stmt),
        Vec::new(),
        "the fixture is the tree a resolved CREATE PROCEDURE has, so every perturbation below starts from green"
    );

    perturbed_procedure(&mut stmt).argument_name_list.pop();
    assert!(
        procedure_violation(
            &stmt,
            validate::ViolationKind::LengthMismatch,
            "argument_name_list has 1 entries and signature arguments has 2",
        ),
        "the name list and the signature are one declaration read twice"
    );

    let mut stmt = create_procedure_fixture();
    perturbed_procedure(&mut stmt).argument_name_list[0] = "b".to_string();
    assert!(
        procedure_violation(
            &stmt,
            validate::ViolationKind::UnrecordedWrittenSql,
            "argument_name_list names \"b\" where the signature names \"a\"",
        ),
        "a name list that disagrees with the signature spells the declaration wrong"
    );
}

#[test]
fn validator_checks_a_procedures_table_argument_carries_no_out_mode() {
    let mut stmt = create_procedure_fixture();
    perturbed_procedure(&mut stmt).signature.arguments[1].mode = ProcedureArgumentMode::InOut;
    assert!(
        procedure_violation(
            &stmt,
            validate::ViolationKind::ContradictoryStatementModifiers,
            "table argument \"t\" carries mode",
        ),
        "the resolver refuses `Table parameters cannot have OUT or INOUT mode`, so no such tree reaches the validator"
    );
}

#[test]
fn validator_checks_a_procedure_is_written_as_a_body_or_as_a_language_never_both() {
    let mut stmt = create_procedure_fixture();
    perturbed_procedure(&mut stmt).language = "python".to_string();
    assert!(
        procedure_violation(
            &stmt,
            validate::ViolationKind::ContradictoryStatementModifiers,
            "procedure_body is present and language is present",
        ),
        "the grammar makes BEGIN...END and LANGUAGE exclusive"
    );

    let mut stmt = create_procedure_fixture();
    perturbed_procedure(&mut stmt).procedure_body = String::new();
    assert!(
        procedure_violation(
            &stmt,
            validate::ViolationKind::ContradictoryStatementModifiers,
            "procedure_body is absent and language is absent",
        ),
        "the grammar admits no procedure written as neither"
    );

    let mut stmt = create_procedure_fixture();
    perturbed_procedure(&mut stmt).code = "print(1)".to_string();
    assert!(
        procedure_violation(
            &stmt,
            validate::ViolationKind::ContradictoryStatementModifiers,
            "code is present where language is absent",
        ),
        "only a LANGUAGE declaration admits an AS <code> body"
    );
}

#[test]
fn validator_checks_external_security_never_lands_on_a_procedure_with_a_body() {
    let mut stmt = create_procedure_fixture();
    perturbed_procedure(&mut stmt).external_security = SqlSecurity::Definer;
    assert!(
        procedure_violation(
            &stmt,
            validate::ViolationKind::ContradictoryStatementModifiers,
            "external_security is set on a procedure with a BEGIN...END body",
        ),
        "the resolver refuses `EXTERNAL SECURITY clause cannot be used with BEGIN END statement`"
    );
}

#[test]
fn validator_checks_a_cast_formats_expressions_are_strings() {
    assert_eq!(
        validate::validate(&cast_with_a_format(
            string_literal("hex"),
            Some(string_literal("UTC"))
        )),
        Vec::new(),
    );

    for (stmt, clause) in [
        (cast_with_a_format(int64(1), None), "FORMAT"),
        (
            cast_with_a_format(string_literal("hex"), Some(int64(1))),
            "AT TIME ZONE",
        ),
    ] {
        let violations = validate::validate(&stmt);
        assert!(
            violations.iter().any(|violation| {
                violation.kind == validate::ViolationKind::TypeMismatch
                    && violation.node == "Cast"
                    && violation.detail == format!("{clause} has type INT64, not STRING")
            }),
            "{violations:?}"
        );
    }
}

#[test]
fn a_property_reference_names_its_declaration_in_any_case() {
    let renamed = |name: &str| {
        let mut stmt = create_property_graph_fixture();
        let Statement::CreatePropertyGraph(graph) = &mut stmt else {
            unreachable!("fixture shape")
        };
        graph.node_table_list[0].property_definition_list[0].property_declaration_name =
            name.to_string();
        graph.label_list[0].property_declaration_name_list[0] = name.to_string();
        validate::validate(&stmt)
    };
    assert_eq!(renamed("ID"), Vec::new());
    assert_eq!(
        renamed("idx")
            .iter()
            .map(|violation| (violation.kind, violation.node))
            .collect::<Vec<_>>(),
        [
            (
                validate::ViolationKind::BadGraphReference,
                "GraphPropertyDefinition"
            ),
            (
                validate::ViolationKind::BadGraphReference,
                "GraphElementLabel"
            ),
        ],
    );
}

#[test]
fn an_element_table_names_its_label_in_any_case() {
    let renamed = |name: &str| {
        let mut stmt = create_property_graph_fixture();
        let Statement::CreatePropertyGraph(graph) = &mut stmt else {
            unreachable!("fixture shape")
        };
        graph.node_table_list[0].label_name_list[0] = name.to_string();
        validate::validate(&stmt)
    };
    assert_eq!(renamed("PERSON"), Vec::new());
    assert_eq!(
        renamed("Persons")
            .iter()
            .map(|violation| (violation.kind, violation.node))
            .collect::<Vec<_>>(),
        [(
            validate::ViolationKind::BadGraphReference,
            "GraphElementTable"
        )],
    );
}

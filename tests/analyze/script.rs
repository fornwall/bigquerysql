use super::{analyzed, assert_cases, assert_well_formed, catalog};
use bigquerysql::resolved as r;
use bigquerysql::service::script::{
    declared_variable, reject_repeated_assignment_targets, statement_kind_rejected_by_dynamic_sql,
    validate, validate_session,
};
use bigquerysql::types::type_is_assignable;
use bigquerysql::{AnalyzeOptions, Type, analyze_type, ast, parse_script, parse_type};

#[test]
fn a_session_name_can_be_replaced_only_by_a_new_top_level_declaration() {
    assert_cases(
        |sql| {
            validate_session(&parse_script(sql)?, sql, &["v"])?;
            Ok(String::new())
        },
        "
        DECLARE v INT64 DEFAULT v+1; SELECT v;
        BEGIN DECLARE v INT64; END;
          Variable 'v' redeclaration at [1:15]
        DECLARE v INT64; DECLARE v INT64;
          Variable 'v' redeclaration at [1:26]
        FOR v IN (SELECT 1 AS n) DO SELECT v; END FOR;
          Variable 'v' redeclaration at [1:5]
        BEGIN DECLARE other INT64; END; BEGIN DECLARE other INT64; END;
        ",
    );
}

#[test]
fn an_undeclared_variable_is_positioned_on_the_name_as_written() {
    for (sql, reply) in [
        (
            "DECLARE x INT64; SET nosuchvar = 1",
            "Undeclared variable: nosuchvar at [1:22]",
        ),
        (
            "SET nosuchvar = 1",
            "Undeclared variable: nosuchvar at [1:5]",
        ),
    ] {
        let script = parse_script(sql).expect("parses as a script");
        let target = script
            .statements
            .iter()
            .find_map(|statement| match &statement.kind {
                ast::StatementKind::SingleAssignment(a) => Some(&a.variable),
                _ => None,
            })
            .expect("a SET statement");
        let refusal = declared_variable(target, sql, None::<()>).unwrap_err();
        assert_eq!(refusal.to_string(), reply, "for `{sql}`");
    }
}

#[test]
fn a_variable_assigned_twice_by_one_set_is_positioned_on_the_second_name() {
    for (sql, reply) in [
        (
            "DECLARE x INT64; DECLARE y INT64; SET (x, x) = (1, 2)",
            "Assigning multiple values to variable: x at [1:43]",
        ),
        (
            "DECLARE x INT64; SET (nosuchvar, nosuchvar) = (1, 2)",
            "Assigning multiple values to variable: nosuchvar at [1:34]",
        ),
    ] {
        let script = parse_script(sql).expect("parses as a script");
        let targets = script
            .statements
            .iter()
            .find_map(|statement| match &statement.kind {
                ast::StatementKind::AssignmentFromStruct(a) => Some(&a.variables.names[..]),
                _ => None,
            })
            .expect("a multi-target SET statement");
        let refusal = reject_repeated_assignment_targets(targets, sql).unwrap_err();
        assert_eq!(refusal.to_string(), reply, "for `{sql}`");
    }
}

/// The type a `SET` statement's value takes when assigned to a variable of `written_type`, or
/// the BigQuery-style rendering of its refusal.
fn assigned_to(sql: &str, written_type: &str) -> String {
    let catalog = catalog();
    let parsed_type = parse_type(written_type).expect("parses as a type");
    let target = analyze_type(&parsed_type, written_type, &catalog).expect("resolves as a type");
    let script = parse_script(sql).expect("parses as a script");
    let value = script
        .statements
        .iter()
        .find_map(|statement| match &statement.kind {
            ast::StatementKind::SingleAssignment(a) => Some(&a.value),
            ast::StatementKind::AssignmentFromStruct(a) => Some(&a.value),
            _ => None,
        })
        .expect("a SET statement");
    match bigquerysql::service::script::analyze_expression(
        value,
        sql,
        &catalog,
        &AnalyzeOptions::default(),
        Some(&target.ty),
        |_| false,
    ) {
        Ok(analysis) => {
            let statement = analysis.into_query().into_statement();
            assert_well_formed(sql, &statement);
            let r::Statement::Query(query) = statement else {
                panic!("the SELECT wrapper resolves to a query statement")
            };
            query.output_columns[0].column.ty.to_string()
        }
        Err(e) => e.to_string(),
    }
}

#[test]
fn an_assignment_coerces_through_the_analyzers_own_assignability() {
    for (written_type, sql, reply) in [
        ("FLOAT64", "DECLARE x FLOAT64; SET x = 1", "FLOAT64"),
        (
            "FLOAT64",
            "DECLARE x FLOAT64; SET x = CAST(1 AS INT64)",
            "FLOAT64",
        ),
        ("NUMERIC", "DECLARE x NUMERIC; SET x = 1.5", "NUMERIC"),
        ("DATE", "DECLARE x DATE; SET x = '2020-01-01'", "DATE"),
        ("INT64", "DECLARE x INT64; SET x = NULL", "INT64"),
        (
            "ARRAY<INT64>",
            "DECLARE x ARRAY<INT64>; SET x = [1]",
            "ARRAY<INT64>",
        ),
        (
            "INT64",
            "DECLARE x INT64; SET x = 1.0",
            "Cannot coerce expression 1.0 to type INT64 at [1:26]",
        ),
        (
            "INT64",
            "DECLARE x INT64; SET x = 'a'",
            "Cannot coerce expression 'a' to type INT64 at [1:26]",
        ),
        (
            "BOOL",
            "DECLARE x BOOL; SET x = 1",
            "Cannot coerce expression 1 to type BOOL at [1:25]",
        ),
        (
            "STRING",
            "DECLARE x STRING; SET x = b'a'",
            "Cannot coerce expression b'a' to type STRING at [1:27]",
        ),
        (
            "ARRAY<FLOAT64>",
            "DECLARE x ARRAY<FLOAT64>; SET x = [1]",
            "Cannot coerce expression [1] to type ARRAY<FLOAT64> at [1:35]",
        ),
        (
            "STRUCT<a FLOAT64>",
            "DECLARE x STRUCT<a FLOAT64>; SET x = STRUCT(1)",
            "STRUCT<a FLOAT64>",
        ),
        (
            "STRUCT<INT64, STRING>",
            "DECLARE x INT64; DECLARE y STRING; SET (x, y) = (1, 2)",
            "Cannot coerce expression (1, 2) to type STRUCT<INT64, STRING> at [1:49]",
        ),
    ] {
        assert_eq!(assigned_to(sql, written_type), reply, "for `{sql}`");
    }
}

#[test]
fn a_value_is_assignable_to_a_type_it_widens_to_and_not_to_one_it_narrows_to() {
    for (from, to, assignable) in [
        (Type::Int64, Type::Int64, true),
        (Type::Int64, Type::Float64, true),
        (Type::Int64, Type::Numeric, true),
        (Type::Float64, Type::Int64, false),
        (Type::Int64, Type::String, false),
        (Type::String, Type::Int64, false),
    ] {
        assert_eq!(
            type_is_assignable(&from, &to),
            assignable,
            "{from:?} to {to:?}"
        );
    }
}

#[test]
fn dynamic_sql_refuses_every_statement_the_script_executor_owns() {
    // A refused kind is named by upstream's parse-node name, so a LOOP is a WhileStatement.
    for (sql, node) in [
        ("BEGIN SELECT 1; END", Some("BeginEndBlock")),
        ("IF TRUE THEN SELECT 1; END IF", Some("IfStatement")),
        (
            "CASE WHEN TRUE THEN SELECT 1; END CASE",
            Some("CaseStatement"),
        ),
        ("WHILE TRUE DO SELECT 1; END WHILE", Some("WhileStatement")),
        ("LOOP SELECT 1; END LOOP", Some("WhileStatement")),
        (
            "REPEAT SELECT 1; UNTIL TRUE END REPEAT",
            Some("RepeatStatement"),
        ),
        (
            "FOR r IN (SELECT 1) DO SELECT r; END FOR",
            Some("ForInStatement"),
        ),
        ("DECLARE x INT64", Some("VariableDeclaration")),
        ("SET x = 1", Some("SingleAssignment")),
        ("SET (x, y) = (1, 2)", Some("AssignmentFromStruct")),
        ("CALL sq_scratch.nosuch()", Some("CallStatement")),
        (
            "EXECUTE IMMEDIATE 'SELECT 1'",
            Some("ExecuteImmediateStatement"),
        ),
        ("RAISE USING MESSAGE = 'boom'", Some("RaiseStatement")),
        ("RETURN", Some("ReturnStatement")),
        ("SELECT 1", None),
        ("SET @@dataset_id = 'd'", None),
        ("CREATE TEMP FUNCTION f() AS (1)", None),
        ("ASSERT TRUE", None),
        ("CREATE TABLE sq_scratch.t (a INT64)", None),
    ] {
        let script = parse_script(sql).expect("parses as a script");
        let [statement] = script.statements.statements.as_slice() else {
            panic!("`{sql}` is one statement");
        };
        assert_eq!(
            statement_kind_rejected_by_dynamic_sql(&statement.kind),
            node,
            "for `{sql}`"
        );
    }
}

#[test]
fn the_message_is_the_displayed_error_without_its_position() {
    for (sql, sentence, positioned) in [
        (
            "SELCT 1",
            "Syntax error: Unexpected identifier \"SELCT\"",
            "Syntax error: Unexpected identifier \"SELCT\" at [1:1]",
        ),
        (
            "BREAK",
            "BREAK without label is only allowed inside of a loop body",
            "BREAK without label is only allowed inside of a loop body at [1:1]",
        ),
    ] {
        let refusal = match parse_script(sql) {
            Err(e) => e,
            Ok(script) => validate(&script, sql).expect_err("refused"),
        };
        assert_eq!(refusal.message(), sentence, "for `{sql}`");
        assert_eq!(refusal.to_string(), positioned, "for `{sql}`");
    }
}

#[test]
fn a_transaction_boundary_resolves_to_its_own_statement() {
    for sql in ["BEGIN", "START TRANSACTION"] {
        assert!(matches!(analyzed(sql), r::Statement::Begin(_)), "{sql}");
    }
    assert!(matches!(analyzed("COMMIT"), r::Statement::Commit(_)));
    for sql in ["ROLLBACK", "Rollback Transaction"] {
        assert!(matches!(analyzed(sql), r::Statement::Rollback(_)), "{sql}");
    }
}

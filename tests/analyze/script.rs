use super::{
    ACCEPTED_OUTRIGHT, analyzed, assert_product_restrictions, assert_service_replies,
    assert_well_formed, catalog, r,
};
use bigquerysql::service::script::{
    declared_variable, refuse_repeated_assignment_targets, statement_kind_refused_by_dynamic_sql,
    validate, validate_session,
};
use bigquerysql::types::type_is_assignable;
use bigquerysql::{
    AnalyzeOptions, ParsedIn, Type, analyze_expression, analyze_type, ast, parse_script, parse_type,
};

/// Pins `validate`'s reply to each script: `ACCEPTED_OUTRIGHT`, or the BigQuery-style
/// rendering of its refusal.
#[track_caller]
fn assert_script_replies<S: AsRef<str>>(cases: &[(S, &str)]) {
    for (sql, reply) in cases {
        let sql = sql.as_ref();
        let script = parse_script(sql).expect("parses as a script");
        let got = match validate(ParsedIn::new(&script, sql)) {
            Ok(()) => ACCEPTED_OUTRIGHT.to_owned(),
            Err(error) => error.bigquery_string(),
        };
        assert_eq!(got, *reply, "for `{sql}`");
    }
}

const MISPLACED_DECLARATION: &str =
    "Variable declarations are allowed only at the start of a block or script";
const TOO_DEEP: &str = "Script statement nesting level exceeds maximum supported limit of 50";

fn nested(open: &str, close: &str, levels: usize, inner: &str) -> String {
    format!(
        "{} {inner} {}",
        [open].repeat(levels).join(" "),
        [close].repeat(levels).join(" ")
    )
}

#[test]
fn a_session_name_can_be_replaced_only_by_a_new_top_level_declaration() {
    for (sql, expected) in [
        ("DECLARE v INT64 DEFAULT v+1; SELECT v;", ACCEPTED_OUTRIGHT),
        (
            "BEGIN DECLARE v INT64; END;",
            "Variable 'v' redeclaration at [1:15]",
        ),
        (
            "DECLARE v INT64; DECLARE v INT64;",
            "Variable 'v' redeclaration at [1:26]",
        ),
        (
            "FOR v IN (SELECT 1 AS n) DO SELECT v; END FOR;",
            "Variable 'v' redeclaration at [1:5]",
        ),
        (
            "BEGIN DECLARE other INT64; END; BEGIN DECLARE other INT64; END;",
            ACCEPTED_OUTRIGHT,
        ),
    ] {
        let script = parse_script(sql).expect("parses");
        let actual = validate_session(ParsedIn::new(&script, sql), &["v"]).map_or_else(
            |error| error.bigquery_string(),
            |()| ACCEPTED_OUTRIGHT.to_owned(),
        );
        assert_eq!(actual, expected, "for `{sql}`");
    }
}

#[test]
fn a_declaration_is_allowed_only_at_the_start_of_a_block_or_script() {
    assert_script_replies(&[
        ("DECLARE x INT64; SELECT 1", ACCEPTED_OUTRIGHT),
        ("BEGIN DECLARE x INT64; SELECT 1; END", ACCEPTED_OUTRIGHT),
        (
            "SELECT 1; DECLARE x INT64",
            &format!("{MISPLACED_DECLARATION} at [1:11]"),
        ),
        (
            "DECLARE x INT64; SELECT 1; DECLARE y INT64",
            &format!("{MISPLACED_DECLARATION} at [1:28]"),
        ),
        (
            "BEGIN SELECT 1; DECLARE x INT64; END",
            &format!("{MISPLACED_DECLARATION} at [1:17]"),
        ),
        (
            "IF true THEN DECLARE x INT64; SELECT 1; END IF",
            &format!("{MISPLACED_DECLARATION} at [1:14]"),
        ),
        (
            "BEGIN SELECT 1; EXCEPTION WHEN ERROR THEN DECLARE x INT64; END",
            &format!("{MISPLACED_DECLARATION} at [1:43]"),
        ),
        (
            "IF false THEN SELECT 1; ELSEIF true THEN SELECT 2; DECLARE x INT64; END IF",
            &format!("{MISPLACED_DECLARATION} at [1:52]"),
        ),
        (
            "IF false THEN SELECT 1; ELSE SELECT 2; DECLARE x INT64; END IF",
            &format!("{MISPLACED_DECLARATION} at [1:40]"),
        ),
        (
            "CASE WHEN false THEN SELECT 1; ELSE SELECT 2; DECLARE x INT64; END CASE",
            &format!("{MISPLACED_DECLARATION} at [1:47]"),
        ),
        (
            "SET @@query_label = 'a'; DECLARE x INT64; SELECT 1",
            &format!("{MISPLACED_DECLARATION} at [1:26]"),
        ),
        (
            "SET @@dataset_id = 'sq_scratch'; DECLARE x INT64; SELECT 1",
            &format!("{MISPLACED_DECLARATION} at [1:34]"),
        ),
        (
            "DECLARE x INT64; SET @@query_label = 'a'; SELECT 1",
            ACCEPTED_OUTRIGHT,
        ),
    ]);
}

#[test]
fn a_declaration_shadowing_one_still_in_scope_is_a_redeclaration() {
    assert_script_replies(&[
        (
            "DECLARE x INT64; DECLARE x INT64; SELECT 1",
            "Variable 'x' redeclaration at [1:26]",
        ),
        (
            "DECLARE x INT64; DECLARE x STRING; SELECT 1",
            "Variable 'x' redeclaration at [1:26]",
        ),
        (
            "DECLARE x INT64; BEGIN DECLARE x INT64; SELECT 1; END",
            "Variable 'x' redeclaration at [1:32]",
        ),
        (
            "DECLARE x INT64; BEGIN DECLARE y INT64; SELECT 1; END",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "BEGIN DECLARE y INT64; SELECT 1; END; BEGIN DECLARE y INT64; SELECT 1; END",
            ACCEPTED_OUTRIGHT,
        ),
    ]);
}

#[test]
fn a_procedure_body_declares_into_its_own_scope() {
    assert_script_replies(&[
        (
            "DECLARE x INT64; CREATE PROCEDURE sq_scratch.zz_proc_probe() \
             BEGIN DECLARE x INT64; SELECT 1; END",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "DECLARE x INT64; CREATE PROCEDURE sq_scratch.zz_proc_probe() \
             BEGIN SELECT 1; DECLARE y INT64; END",
            "Variable declarations are allowed only at the start of a block or script at [1:78]",
        ),
        (
            "LOOP CREATE PROCEDURE sq_scratch.zz_nope(x INT64) BEGIN DECLARE x INT64; END; \
             END LOOP",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "DECLARE x INT64; CREATE PROCEDURE sq_scratch.zz_proc_probe(x INT64) \
             BEGIN SELECT 1; END",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "DECLARE x INT64; CREATE PROCEDURE sq_scratch.zz_proc_probe(y INT64) \
             BEGIN END; SET x = 1;",
            ACCEPTED_OUTRIGHT,
        ),
    ]);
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
        let refusal = declared_variable(ParsedIn::new(target, sql), None::<()>).unwrap_err();
        assert_eq!(refusal.bigquery_string(), reply, "for `{sql}`");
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
        let refusal = refuse_repeated_assignment_targets(targets, sql).unwrap_err();
        assert_eq!(refusal.bigquery_string(), reply, "for `{sql}`");
    }
}

/// The type a `SET` statement's value takes when assigned to a variable of `written_type`, or
/// the BigQuery-style rendering of its refusal.
fn assigned_to(sql: &str, written_type: &str) -> String {
    let catalog = catalog();
    let parsed_type = parse_type(written_type).expect("parses as a type");
    let target = analyze_type(ParsedIn::new(&parsed_type, written_type), &catalog)
        .expect("resolves as a type");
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
    match analyze_expression(
        ParsedIn::new(value, sql),
        &catalog,
        &AnalyzeOptions::default(),
        bigquerysql::ExpressionContext::Script,
        Some(&target.ty),
    ) {
        Ok(analysis) => {
            let statement = analysis.into_query().into_statement();
            assert_well_formed(sql, &statement);
            let r::Statement::Query(query) = statement else {
                panic!("the SELECT wrapper resolves to a query statement")
            };
            query.output_columns[0].column.ty.to_string()
        }
        Err(e) => e.bigquery_string(),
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
fn a_statement_kind_the_analyzer_lacks_is_refused_by_the_script_pass() {
    assert_script_replies(&[
        (
            "SET @p = 1",
            "Statement not supported: ParameterAssignment at [1:1]",
        ),
        (
            "DECLARE x INT64; SET @p = 1",
            "Statement not supported: ParameterAssignment at [1:18]",
        ),
        (
            "SELECT nosuchfunc(1); SET @p = 1",
            "Statement not supported: ParameterAssignment at [1:23]",
        ),
        (
            "DECLARE x nosuchtype; SET @p = 1",
            "Statement not supported: ParameterAssignment at [1:23]",
        ),
        (
            "SET @p = 1; ALTER DATABASE nosuchdb SET OPTIONS()",
            "Statement not supported: ParameterAssignment at [1:1]",
        ),
        (
            "SELECT nosuchfunc(1); ALTER DATABASE nosuchdb SET OPTIONS()",
            "Statement not supported: AlterDatabaseStatement at [1:23]",
        ),
        (
            "BEGIN SET @p = 1; END",
            "Statement not supported: ParameterAssignment at [1:7]",
        ),
        (
            "DECLARE x INT64; BEGIN BEGIN SET @p = 1; END; END",
            "Statement not supported: ParameterAssignment at [1:30]",
        ),
        (
            "DECLARE x INT64; IF TRUE THEN SET @p = 1; END IF",
            "Statement not supported: ParameterAssignment at [1:31]",
        ),
        (
            "DECLARE x INT64; WHILE TRUE DO SET @p = 1; END WHILE",
            "Statement not supported: ParameterAssignment at [1:32]",
        ),
        (
            "DECLARE x INT64; FOR r IN (SELECT 1 AS a) DO SET @p = 1; END FOR",
            "Statement not supported: ParameterAssignment at [1:46]",
        ),
        ("SET @@dataset_id = 'sq_scratch'", ACCEPTED_OUTRIGHT),
        ("DECLARE x INT64; SET x = 1", ACCEPTED_OUTRIGHT),
        (
            "SELECT 1; SHOW TABLES;",
            "Statement not supported: ShowStatement at [1:11]",
        ),
        (
            "SELECT 1; DESCRIBE foo;",
            "Statement not supported: DescribeStatement at [1:11]",
        ),
        (
            "BEGIN SHOW TABLES; END",
            "Statement not supported: ShowStatement at [1:7]",
        ),
        (
            "BEGIN SELECT 1; EXPLAIN SELECT 1; END",
            "Statement not supported: ExplainStatement at [1:17]",
        ),
        (
            "IF TRUE THEN DESCRIBE foo; END IF",
            "Statement not supported: DescribeStatement at [1:14]",
        ),
        // The script pass leaves a procedure body to the statement's own analysis.
        (
            "CREATE PROCEDURE sq_scratch.p_setp() BEGIN SET @p = 1; END",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE PROCEDURE sq_scratch.new_p() BEGIN SHOW TABLES; END",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE PROCEDURE sq_scratch.new_p() BEGIN CREATE CONSTANT c = 1; END",
            ACCEPTED_OUTRIGHT,
        ),
    ]);
    assert_service_replies(&[(
        "CREATE PROCEDURE sq_scratch.p_setp() BEGIN SET @p = 1; END",
        "Query parameter is not allowed in the body of procedure 'sq_scratch.p_setp': @p at \
         [1:48]",
    )]);
}

#[test]
fn a_jump_without_a_label_needs_an_enclosing_loop() {
    #[rustfmt::skip]
    assert_script_replies(&[
        ("LOOP BREAK; END LOOP", ACCEPTED_OUTRIGHT),
        ("LOOP CASE WHEN TRUE THEN BREAK; END CASE; END LOOP", ACCEPTED_OUTRIGHT),
        ("LOOP IF TRUE THEN BREAK; END IF; END LOOP", ACCEPTED_OUTRIGHT),
        ("FOR r IN (SELECT 1 AS a) DO BREAK; END FOR", ACCEPTED_OUTRIGHT),
        ("WHILE FALSE DO CONTINUE; END WHILE", ACCEPTED_OUTRIGHT),
        ("REPEAT BREAK; UNTIL TRUE END REPEAT", ACCEPTED_OUTRIGHT),
        ("BREAK", "BREAK without label is only allowed inside of a loop body at [1:1]"),
        ("LEAVE", "LEAVE without label is only allowed inside of a loop body at [1:1]"),
        ("CONTINUE", "CONTINUE is only allowed inside of a loop body at [1:1]"),
        ("ITERATE", "ITERATE is only allowed inside of a loop body at [1:1]"),
        (
            "SELECT 1; BREAK",
            "BREAK without label is only allowed inside of a loop body at [1:11]",
        ),
        (
            "IF TRUE THEN CONTINUE; END IF",
            "CONTINUE is only allowed inside of a loop body at [1:14]",
        ),
        (
            "CASE WHEN TRUE THEN BREAK; END CASE",
            "BREAK without label is only allowed inside of a loop body at [1:21]",
        ),
        (
            "lbl: BEGIN BREAK; END",
            "BREAK without label is only allowed inside of a loop body at [1:12]",
        ),
    ]);
}

#[test]
fn a_labelled_jump_names_a_construct_that_encloses_it() {
    #[rustfmt::skip]
    assert_script_replies(&[
        ("lbl: LOOP BREAK lbl; END LOOP", ACCEPTED_OUTRIGHT),
        ("lbl: LOOP CONTINUE lbl; END LOOP", ACCEPTED_OUTRIGHT),
        ("lbl: LOOP BREAK LBL; END LOOP", ACCEPTED_OUTRIGHT),
        ("lbl: BEGIN BREAK lbl; END", ACCEPTED_OUTRIGHT),
        ("lbl: BEGIN LEAVE lbl; END", ACCEPTED_OUTRIGHT),
        ("lbl: LOOP BEGIN CONTINUE lbl; END; END LOOP", ACCEPTED_OUTRIGHT),
        ("lbl: BEGIN BEGIN BREAK lbl; END; END", ACCEPTED_OUTRIGHT),
        ("lbl: BEGIN CONTINUE lbl; END", "CONTINUE with label must refer to a loop at [1:12]"),
        ("lbl: BEGIN ITERATE lbl; END", "ITERATE with label must refer to a loop at [1:12]"),
        ("LOOP BREAK lbl; END LOOP", "Label lbl does not exist or is out of scope at [1:6]"),
        (
            "lbl: BEGIN BREAK nosuch; END",
            "Label nosuch does not exist or is out of scope at [1:12]",
        ),
        ("LEAVE nosuch", "Label nosuch does not exist or is out of scope at [1:1]"),
        ("ITERATE nosuch", "Label nosuch does not exist or is out of scope at [1:1]"),
    ]);
}

#[test]
fn a_label_may_not_repeat_one_that_encloses_it() {
    assert_script_replies(&[
        ("a: LOOP END LOOP; a: LOOP END LOOP", ACCEPTED_OUTRIGHT),
        ("a: BEGIN END; a: BEGIN END", ACCEPTED_OUTRIGHT),
        (
            "a: BEGIN a: BEGIN END; END",
            "Label a already exists at [1:10]",
        ),
        (
            "lbl: LOOP lbl: LOOP BREAK; END LOOP; END LOOP",
            "Label lbl already exists at [1:11]",
        ),
        (
            "lbl: LOOP BEGIN lbl: LOOP BREAK; END LOOP; END; END LOOP",
            "Label lbl already exists at [1:17]",
        ),
    ]);
}

#[test]
fn the_fifty_first_nested_scripting_statement_is_refused() {
    for (open, close, at) in [
        ("BEGIN", "END;", 301),
        ("IF TRUE THEN", "END IF;", 651),
        ("WHILE FALSE DO", "END WHILE;", 751),
        ("LOOP", "END LOOP;", 251),
        ("CASE WHEN TRUE THEN", "END CASE;", 1001),
        ("REPEAT", "UNTIL TRUE END REPEAT;", 351),
    ] {
        assert_script_replies(&[
            (nested(open, close, 50, "SELECT 1;"), ACCEPTED_OUTRIGHT),
            (
                nested(open, close, 51, "SELECT 1;"),
                &format!("{TOO_DEEP} at [1:{at}]"),
            ),
        ]);
    }
}

#[test]
fn only_a_scripting_statement_counts_towards_the_nesting_limit() {
    for (statement, reply) in [
        ("SELECT 1;", ACCEPTED_OUTRIGHT),
        ("ASSERT TRUE;", ACCEPTED_OUTRIGHT),
        ("CREATE TEMP FUNCTION f() AS (1);", ACCEPTED_OUTRIGHT),
        ("EXECUTE IMMEDIATE 'SELECT 1';", ACCEPTED_OUTRIGHT),
        ("SET @@time_zone = 'UTC';", ACCEPTED_OUTRIGHT),
        ("SET x = 1;", &format!("{TOO_DEEP} at [1:318]")),
        ("DECLARE y INT64;", &format!("{TOO_DEEP} at [1:318]")),
        ("RETURN;", &format!("{TOO_DEEP} at [1:318]")),
        (
            "RAISE USING MESSAGE = 'x';",
            &format!("{TOO_DEEP} at [1:318]"),
        ),
        ("BEGIN SELECT 1; END;", &format!("{TOO_DEEP} at [1:318]")),
        (
            "IF TRUE THEN SELECT 1; END IF;",
            &format!("{TOO_DEEP} at [1:318]"),
        ),
        (
            "SET @p = 1;",
            "Statement not supported: ParameterAssignment at [1:318]",
        ),
    ] {
        assert_script_replies(&[(
            format!(
                "DECLARE x INT64; {}",
                nested("BEGIN", "END;", 50, statement)
            ),
            reply,
        )]);
    }
}

#[test]
fn a_jump_counts_towards_the_nesting_limit() {
    assert_script_replies(&[
        (
            format!(
                "lbl: LOOP {} END LOOP;",
                nested("BEGIN", "END;", 48, "BREAK lbl;")
            ),
            ACCEPTED_OUTRIGHT,
        ),
        (
            format!(
                "lbl: LOOP {} END LOOP;",
                nested("BEGIN", "END;", 49, "BREAK lbl;")
            ),
            &format!("{TOO_DEEP} at [1:305]"),
        ),
        (
            nested("LOOP", "END LOOP;", 50, "SELECT 1; BREAK;"),
            &format!("{TOO_DEEP} at [1:261]"),
        ),
    ]);
}

#[test]
fn the_nesting_limit_is_reached_before_a_declaration_is_checked() {
    // Nested FOR loops reuse their loop variable.
    assert_script_replies(&[
        (
            nested("FOR r IN (SELECT 1 AS a) DO", "END FOR;", 50, "SELECT 1;"),
            "Variable 'r' redeclaration at [1:33]",
        ),
        (
            nested("FOR r IN (SELECT 1 AS a) DO", "END FOR;", 51, "SELECT 1;"),
            &format!("{TOO_DEEP} at [1:1401]"),
        ),
    ]);
}

#[test]
fn a_procedure_body_block_is_not_a_nesting_level_of_its_own() {
    for (blocks, body, reply) in [
        (48, "BEGIN SELECT 1; END;", ACCEPTED_OUTRIGHT),
        (49, "SET x = 1;", &format!("{TOO_DEEP} at [1:356]")),
        (50, "SELECT 1;", &format!("{TOO_DEEP} at [1:356]")),
    ] {
        let procedure = format!("CREATE PROCEDURE sq_scratch.zz_nope() BEGIN {body} END;");
        assert_script_replies(&[(
            format!(
                "DECLARE x INT64; {}",
                nested("BEGIN", "END;", blocks, &procedure)
            ),
            reply,
        )]);
    }
}

#[test]
fn a_request_may_not_mix_named_and_positional_parameters() {
    #[rustfmt::skip]
    assert_script_replies(&[
        ("SELECT 1 AS a; SELECT @b", ACCEPTED_OUTRIGHT),
        ("SELECT 1 AS a; SELECT ?", ACCEPTED_OUTRIGHT),
        ("SELECT ?, @b", "Cannot mix named and positional parameters in scripts at [1:1]"),
        (
            "SELECT 1 AS a; SELECT ?, @b",
            "Cannot mix named and positional parameters in scripts at [1:1]",
        ),
        (
            "IF ? THEN SELECT @b; END IF",
            "Cannot mix named and positional parameters in scripts at [1:1]",
        ),
    ]);
}

#[test]
fn script_rules_answer_declarations_then_re_raises_then_parameters_then_jumps() {
    let re_raise = "Cannot re-raise an existing exception outside of an exception handler";
    assert_script_replies(&[
        (
            "SET @p = 1; DECLARE x INT64",
            &format!("{MISPLACED_DECLARATION} at [1:13]"),
        ),
        (
            "DECLARE x INT64; DECLARE x INT64; SET @p = 1",
            "Variable 'x' redeclaration at [1:26]",
        ),
        (
            "DECLARE x INT64; DECLARE x INT64; SELECT ?, @b",
            "Variable 'x' redeclaration at [1:26]",
        ),
        (
            "SELECT ?, @b; DECLARE x INT64",
            &format!("{MISPLACED_DECLARATION} at [1:15]"),
        ),
        (
            "BREAK; SELECT ?, @b",
            "Cannot mix named and positional parameters in scripts at [1:1]",
        ),
        (
            "DECLARE x INT64; DECLARE x INT64; BREAK",
            "Variable 'x' redeclaration at [1:26]",
        ),
        (
            "BREAK; SELECT 1; DECLARE x INT64",
            &format!("{MISPLACED_DECLARATION} at [1:18]"),
        ),
        ("BREAK; RAISE", &format!("{re_raise} at [1:8]")),
        ("RAISE; BREAK", &format!("{re_raise} at [1:1]")),
        ("RAISE; SELECT @a, ?", &format!("{re_raise} at [1:1]")),
        (
            "RAISE; BEGIN DECLARE x INT64; DECLARE x INT64; END",
            "Variable 'x' redeclaration at [1:39]",
        ),
        (
            "DECLARE x INT64; RAISE; BREAK; DECLARE y INT64",
            &format!("{MISPLACED_DECLARATION} at [1:32]"),
        ),
    ]);
}

#[test]
fn a_procedure_body_leaves_its_jumps_and_re_raises_to_the_statement() {
    assert_script_replies(&[
        (
            "LOOP CREATE PROCEDURE sq_scratch.zz_nope() BEGIN BREAK; END; END LOOP",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "lbl: LOOP CREATE PROCEDURE sq_scratch.zz_nope() BEGIN CONTINUE lbl; END; END LOOP",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "lbl: LOOP CREATE PROCEDURE sq_scratch.zz_nope() BEGIN BREAK nosuch; END; END LOOP",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "LOOP CREATE PROCEDURE sq_scratch.zz_nope() BEGIN RAISE; END; END LOOP",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "BEGIN SELECT 1; EXCEPTION WHEN ERROR THEN \
             CREATE PROCEDURE sq_scratch.zz_nope() BEGIN BREAK; END; END",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "a: LOOP CREATE PROCEDURE sq_scratch.zz_nope() BEGIN SELECT 1; END; \
             a: LOOP END LOOP; END LOOP",
            "Label a already exists at [1:68]",
        ),
        (
            "LOOP CREATE PROCEDURE sq_scratch.zz_nope() BEGIN DECLARE x INT64; \
             DECLARE x INT64; END; END LOOP",
            "Variable 'x' redeclaration at [1:75]",
        ),
    ]);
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
            statement_kind_refused_by_dynamic_sql(&statement.kind),
            node,
            "for `{sql}`"
        );
    }
}

#[test]
fn a_sentence_is_the_bigquery_string_without_its_position() {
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
            Ok(script) => validate(ParsedIn::new(&script, sql)).expect_err("refused"),
        };
        assert_eq!(refusal.sentence(), sentence, "for `{sql}`");
        assert_eq!(refusal.bigquery_string(), positioned, "for `{sql}`");
    }
}

#[test]
fn an_assert_expression_must_be_bool() {
    // `(SELECT NULL)` is INT64: the subquery resolves before ASSERT asks for a BOOL.
    assert_service_replies(&[
        (
            "ASSERT 5",
            "ASSERT expression should return type BOOL, but returns INT64 at [1:8]",
        ),
        (
            "ASSERT (SELECT NULL)",
            "ASSERT expression should return type BOOL, but returns INT64 at [1:8]",
        ),
        (
            "ASSERT CAST(NULL AS INT64)",
            "ASSERT expression should return type BOOL, but returns INT64 at [1:8]",
        ),
        (
            "ASSERT (WITH q AS (SELECT 1 AS n) SELECT COUNT(*) FROM q) = 1",
            ACCEPTED_OUTRIGHT,
        ),
    ]);
}

#[test]
fn a_with_recursive_inside_an_assert_is_a_product_restriction() {
    assert_product_restrictions(&[(
        "ASSERT (WITH RECURSIVE q AS (SELECT 1 AS n UNION ALL SELECT n + 1 FROM q WHERE n < 3) \
         SELECT COUNT(*) FROM q) = 3",
        "WITH RECURSIVE is only allowed at the top level of the SELECT, CREATE TABLE AS SELECT, \
         CREATE VIEW, INSERT, EXPORT DATA statements.",
    )]);
}

#[test]
fn a_transaction_boundary_resolves_to_its_own_statement() {
    for sql in ["BEGIN", "BEGIN TRANSACTION", "START TRANSACTION"] {
        assert!(matches!(analyzed(sql), r::Statement::Begin(_)), "{sql}");
    }
    for sql in ["COMMIT", "COMMIT TRANSACTION"] {
        assert!(matches!(analyzed(sql), r::Statement::Commit(_)), "{sql}");
    }
    for sql in ["ROLLBACK", "Rollback Transaction"] {
        assert!(matches!(analyzed(sql), r::Statement::Rollback(_)), "{sql}");
    }
}

#[test]
fn begin_carries_its_read_write_mode_and_isolation_level_list() {
    let begin = |sql: &str| match analyzed(sql) {
        r::Statement::Begin(begin) => begin,
        other => panic!("`{sql}` resolved to {other:?}"),
    };
    assert_eq!(
        begin("START TRANSACTION READ ONLY").read_write_mode,
        r::TransactionReadWriteMode::ModeReadOnly
    );
    assert_eq!(
        begin("BEGIN ISOLATION LEVEL Read Repeatable").isolation_level_list,
        ["Read", "Repeatable"]
    );
}

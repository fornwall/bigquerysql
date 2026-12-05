use super::{assert_well_formed, catalog};
use bigquerysql::{AnalyzeOptions, ParsedIn, Position, ast};
use bigquerysql::{
    analyze_expression, analyze_type, parse_script, parse_type,
    service::script::{
        declared_variable, refuse_repeated_assignment_targets,
        statement_kind_refused_by_dynamic_sql, validate,
    },
};

fn structure_of(sql: &str) -> String {
    let script = parse_script(sql).expect("parses as a script");
    match validate(ParsedIn::new(&script, sql)) {
        Ok(()) => "accepted".to_owned(),
        Err(e) => e.bigquery_string(),
    }
}

#[test]
fn session_names_can_be_replaced_only_by_new_top_level_declarations() {
    for (sql, expected) in [
        ("DECLARE v INT64 DEFAULT v+1; SELECT v;", "accepted"),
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
            "accepted",
        ),
    ] {
        let script = parse_script(sql).expect("parses");
        let actual =
            bigquerysql::service::script::validate_session(ParsedIn::new(&script, sql), &["v"])
                .map_or_else(|error| error.bigquery_string(), |()| "accepted".to_owned());
        assert_eq!(
            actual, expected,
            "BigQuery session measured 2026-10-14: {sql}"
        );
    }
}

#[track_caller]
fn assert_structures<S: AsRef<str>>(measured: &str, cases: &[(&str, S)]) {
    for (sql, service) in cases {
        assert_eq!(
            structure_of(sql),
            service.as_ref(),
            "the dry run of `{sql}` against bigquerytest-503519 {measured}",
        );
    }
}

#[test]
fn a_declaration_is_allowed_only_at_the_start_of_a_block_or_script() {
    let refused = "Variable declarations are allowed only at the start of a block or script";
    assert_structures(
        "on 2026-08-07 answered this",
        &[
            ("DECLARE x INT64; SELECT 1", "accepted".to_owned()),
            ("SELECT 1; DECLARE x INT64", format!("{refused} at [1:11]")),
            (
                "DECLARE x INT64; SELECT 1; DECLARE y INT64",
                format!("{refused} at [1:28]"),
            ),
            (
                "BEGIN DECLARE x INT64; SELECT 1; END",
                "accepted".to_owned(),
            ),
            (
                "BEGIN SELECT 1; DECLARE x INT64; END",
                format!("{refused} at [1:17]"),
            ),
            (
                "IF true THEN DECLARE x INT64; SELECT 1; END IF",
                format!("{refused} at [1:14]"),
            ),
            (
                "BEGIN SELECT 1; EXCEPTION WHEN ERROR THEN DECLARE x INT64; END",
                format!("{refused} at [1:43]"),
            ),
        ],
    );
}

#[test]
fn every_later_branch_of_an_if_or_a_case_is_a_statement_list_of_its_own() {
    let refused = "Variable declarations are allowed only at the start of a block or script";
    assert_structures(
        "on 2026-09-28 answered this",
        &[
            (
                "IF false THEN SELECT 1; ELSEIF true THEN SELECT 2; DECLARE x INT64; END IF",
                format!("{refused} at [1:52]"),
            ),
            (
                "IF false THEN SELECT 1; ELSE SELECT 2; DECLARE x INT64; END IF",
                format!("{refused} at [1:40]"),
            ),
            (
                "CASE WHEN false THEN SELECT 1; ELSE SELECT 2; DECLARE x INT64; END CASE",
                format!("{refused} at [1:47]"),
            ),
        ],
    );
}

#[test]
fn a_declaration_shadowing_one_still_in_scope_is_a_redeclaration() {
    assert_structures(
        "on 2026-08-07 answered this",
        &[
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
                "accepted",
            ),
            (
                "BEGIN DECLARE y INT64; SELECT 1; END; BEGIN DECLARE y INT64; SELECT 1; END",
                "accepted",
            ),
        ],
    );
}

#[test]
fn a_create_procedure_body_declares_into_its_own_scope() {
    assert_structures(
        "on 2026-08-07 answered this",
        &[
            (
                "DECLARE x INT64; CREATE PROCEDURE sq_scratch.zz_proc_probe() \
                 BEGIN DECLARE x INT64; SELECT 1; END",
                "accepted",
            ),
            (
                "DECLARE x INT64; CREATE PROCEDURE sq_scratch.zz_proc_probe() \
                 BEGIN SELECT 1; DECLARE y INT64; END",
                "Variable declarations are allowed only at the start of a block or script at [1:78]",
            ),
        ],
    );
}

#[test]
fn a_create_procedure_body_leaves_its_arguments_to_the_statement() {
    assert_structures(
        "on 2026-09-27 answered this",
        &[(
            "LOOP CREATE PROCEDURE sq_scratch.zz_nope(x INT64) BEGIN DECLARE x INT64; END; \
             END LOOP",
            "accepted",
        )],
    );
    assert_structures(
        "on 2026-08-24 answered this",
        &[
            (
                "DECLARE x INT64; CREATE PROCEDURE sq_scratch.zz_proc_probe(x INT64) \
                 BEGIN SELECT 1; END",
                "accepted",
            ),
            (
                "DECLARE x INT64; CREATE PROCEDURE sq_scratch.zz_proc_probe(y INT64) \
                 BEGIN END; SET x = 1;",
                "accepted",
            ),
        ],
    );
}

#[test]
fn a_system_variable_assignment_ends_the_declaration_prefix() {
    assert_structures(
        "on 2026-08-07 answered this",
        &[
            (
                "SET @@query_label = 'a'; DECLARE x INT64; SELECT 1",
                "Variable declarations are allowed only at the start of a block or script at [1:26]",
            ),
            (
                "SET @@dataset_id = 'sq_scratch'; DECLARE x INT64; SELECT 1",
                "Variable declarations are allowed only at the start of a block or script at [1:34]",
            ),
            (
                "DECLARE x INT64; SET @@query_label = 'a'; SELECT 1",
                "accepted",
            ),
        ],
    );
}

#[test]
fn an_undeclared_variable_is_positioned_on_the_name_as_written() {
    for (sql, service) in [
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
        let target = assignment_target(&script);
        let refusal = declared_variable(ParsedIn::new(target, sql), None::<()>)
            .expect_err("an undeclared variable is refused");
        assert_eq!(
            refusal.bigquery_string(),
            service,
            "the dry run of `{sql}` against bigquerytest-503519 on 2026-08-07 answered this",
        );
    }
}

#[test]
fn a_variable_assigned_twice_by_one_multi_target_set_is_positioned_on_the_second_name() {
    for (sql, nth, service) in [
        (
            "DECLARE x INT64; DECLARE y INT64; SET (x, x) = (1, 2)",
            1,
            "Assigning multiple values to variable: x at [1:43]",
        ),
        (
            "DECLARE x INT64; SET (nosuchvar, nosuchvar) = (1, 2)",
            1,
            "Assigning multiple values to variable: nosuchvar at [1:34]",
        ),
    ] {
        let script = parse_script(sql).expect("parses as a script");
        let targets = multi_assignment_targets(&script);
        let refusal = refuse_repeated_assignment_targets(targets, sql)
            .expect_err("a repeated assignment target is refused");
        assert_eq!(
            refusal.position(),
            Some(Position::in_source(sql, targets[nth].span.start)),
            "the refusal is positioned on the repeated name, not on its first occurrence",
        );
        assert_eq!(
            refusal.bigquery_string(),
            service,
            "the dry run of `{sql}` against bigquerytest-503519 on 2026-08-07 answered this",
        );
    }
}

fn multi_assignment_targets(script: &ast::Script) -> &[ast::Identifier] {
    script
        .statements
        .iter()
        .find_map(|statement| match &statement.kind {
            ast::StatementKind::AssignmentFromStruct(a) => Some(&a.variables.names[..]),
            _ => None,
        })
        .expect("a multi-target SET statement")
}

fn assignment_target(script: &ast::Script) -> &ast::Identifier {
    script
        .statements
        .iter()
        .find_map(|statement| match &statement.kind {
            ast::StatementKind::SingleAssignment(a) => Some(&a.variable),
            _ => None,
        })
        .expect("a SET statement")
}

fn assigned_to(sql: &str, written_type: &str) -> String {
    let catalog = catalog();
    let parsed_type = parse_type(written_type).expect("parses as a type");
    let target = analyze_type(ParsedIn::new(&parsed_type, written_type), &catalog)
        .expect("resolves as a type");
    let script = parse_script(sql).expect("parses as a script");
    let expr = assignment_value(&script);
    match analyze_expression(
        ParsedIn::new(expr, sql),
        &catalog,
        &AnalyzeOptions::default(),
        bigquerysql::ExpressionContext::Script,
        Some(&target.ty),
    ) {
        Ok(analysis) => {
            let statement = analysis.into_query().into_statement();
            assert_well_formed(sql, &statement);
            format!("{}", output_type(&statement))
        }
        Err(e) => e.bigquery_string(),
    }
}

fn assignment_value(script: &ast::Script) -> &ast::Expr {
    script
        .statements
        .iter()
        .find_map(|statement| match &statement.kind {
            ast::StatementKind::SingleAssignment(a) => Some(&a.value),
            ast::StatementKind::AssignmentFromStruct(a) => Some(&a.value),
            _ => None,
        })
        .expect("a SET statement")
}

fn output_type(statement: &bigquerysql::resolved::Statement) -> &bigquerysql::Type {
    let bigquerysql::resolved::Statement::Query(query) = statement else {
        panic!("the SELECT wrapper resolves to a query statement")
    };
    &query.output_columns[0].column.ty
}

#[test]
fn an_assignment_coerces_through_the_analyzers_own_assignability() {
    for (written_type, sql, service) in [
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
    ] {
        assert_eq!(
            assigned_to(sql, written_type),
            service,
            "the dry run of `{sql}` against bigquerytest-503519 on 2026-08-07 accepted or \
             refused it this way; the decision is `types::implicitly_coerces_to`, never a table \
             of pairs, which is why the ARRAY row is refused while FLOAT64 takes the same \
             literal",
        );
    }
}

#[test]
fn a_struct_assignment_coerces_each_field() {
    assert_eq!(
        assigned_to(
            "DECLARE x STRUCT<a FLOAT64>; SET x = STRUCT(1)",
            "STRUCT<a FLOAT64>",
        ),
        "STRUCT<a FLOAT64>",
        "real BigQuery accepts this assignment by coercing the INT64 literal field to FLOAT64 \
         (dry run against bigquerytest-503519 on 2026-08-07)",
    );
    assert_eq!(
        assigned_to(
            "DECLARE x INT64; DECLARE y STRING; SET (x, y) = (1, 2)",
            "STRUCT<INT64, STRING>",
        ),
        "Cannot coerce expression (1, 2) to type STRUCT<INT64, STRING> at [1:49]",
        "real BigQuery refuses the whole assignment when one field cannot coerce (dry run \
         against bigquerytest-503519 on 2026-08-07)",
    );
}

#[test]
fn a_statement_kind_the_analyzer_lacks_is_refused_by_the_script_pass() {
    assert_structures(
        "on 2026-08-10 answered this",
        &[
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
            ("SET @@dataset_id = 'sq_scratch'", "accepted"),
            ("DECLARE x INT64; SET x = 1", "accepted"),
        ],
    );
    assert_structures(
        "on 2026-11-07 answered this",
        &[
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
            (
                "CREATE PROCEDURE sq_scratch.new_p() BEGIN SHOW TABLES; END",
                "accepted",
            ),
            (
                "CREATE PROCEDURE sq_scratch.new_p() BEGIN CREATE CONSTANT c = 1; END",
                "accepted",
            ),
        ],
    );
}

#[test]
fn the_declaration_checks_outrank_the_statement_kind_scan() {
    assert_structures(
        "on 2026-08-10 answered this: a \
     misplaced or redeclared variable is reported even though the refused statement kind \
     comes first in the script, which is what fixes the order of the two passes",
        &[
            (
                "SET @p = 1; DECLARE x INT64",
                "Variable declarations are allowed only at the start of a block or script at [1:13]",
            ),
            (
                "DECLARE x INT64; DECLARE x INT64; SET @p = 1",
                "Variable 'x' redeclaration at [1:26]",
            ),
        ],
    );
}

#[test]
fn a_procedure_body_is_not_scanned_for_statement_kinds() {
    assert_eq!(
        structure_of("CREATE PROCEDURE sq_scratch.p_setp() BEGIN SET @p = 1; END"),
        "accepted",
        "the service answers `Query parameter is not allowed in the body of procedure \
         'sq_scratch.p_setp': @p at [1:48]` for this (dry run against bigquerytest-503519 on \
         2026-08-10) — a different sentence from a different pass, so the whole-script scan \
         stops at a procedure body",
    );
}

#[test]
fn a_jump_without_a_label_needs_an_enclosing_loop() {
    #[rustfmt::skip]
    assert_structures(
        "on 2026-08-24 answered this",
        &[
            ("LOOP BREAK; END LOOP", "accepted"),
            ("LOOP CASE WHEN TRUE THEN BREAK; END CASE; END LOOP", "accepted"),
            ("LOOP IF TRUE THEN BREAK; END IF; END LOOP", "accepted"),
            ("FOR r IN (SELECT 1 AS a) DO BREAK; END FOR", "accepted"),
            ("WHILE FALSE DO CONTINUE; END WHILE", "accepted"),
            ("REPEAT BREAK; UNTIL TRUE END REPEAT", "accepted"),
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
        ],
    );
}

#[test]
fn a_labelled_jump_names_a_construct_that_encloses_it() {
    #[rustfmt::skip]
    assert_structures(
        "on 2026-08-24 answered this",
        &[
            ("lbl: LOOP BREAK lbl; END LOOP", "accepted"),
            ("lbl: LOOP CONTINUE lbl; END LOOP", "accepted"),
            ("lbl: LOOP BREAK LBL; END LOOP", "accepted"),
            ("lbl: BEGIN BREAK lbl; END", "accepted"),
            ("lbl: BEGIN LEAVE lbl; END", "accepted"),
            ("lbl: LOOP BEGIN CONTINUE lbl; END; END LOOP", "accepted"),
            ("lbl: BEGIN BEGIN BREAK lbl; END; END", "accepted"),
            ("lbl: BEGIN CONTINUE lbl; END", "CONTINUE with label must refer to a loop at [1:12]"),
            ("lbl: BEGIN ITERATE lbl; END", "ITERATE with label must refer to a loop at [1:12]"),
            ("LOOP BREAK lbl; END LOOP", "Label lbl does not exist or is out of scope at [1:6]"),
            (
                "lbl: BEGIN BREAK nosuch; END",
                "Label nosuch does not exist or is out of scope at [1:12]",
            ),
            ("LEAVE nosuch", "Label nosuch does not exist or is out of scope at [1:1]"),
            ("ITERATE nosuch", "Label nosuch does not exist or is out of scope at [1:1]"),
        ],
    );
}

#[test]
fn a_label_may_not_repeat_one_that_encloses_it() {
    assert_structures(
        "on 2026-08-24 answered this",
        &[
            ("a: LOOP END LOOP; a: LOOP END LOOP", "accepted"),
            ("a: BEGIN END; a: BEGIN END", "accepted"),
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
        ],
    );
}

#[test]
fn only_a_scripting_statement_counts_towards_the_nesting_limit() {
    fn nested(open: &str, close: &str, levels: usize, inner: &str) -> String {
        format!(
            "{} {inner} {}",
            [open].repeat(levels).join(" "),
            [close].repeat(levels).join(" ")
        )
    }
    let refused = "Script statement nesting level exceeds maximum supported limit of 50";
    for (open, close, at) in [
        ("BEGIN", "END;", 301),
        ("IF TRUE THEN", "END IF;", 651),
        ("WHILE FALSE DO", "END WHILE;", 751),
        ("LOOP", "END LOOP;", 251),
        ("CASE WHEN TRUE THEN", "END CASE;", 1001),
        ("REPEAT", "UNTIL TRUE END REPEAT;", 351),
    ] {
        assert_eq!(
            structure_of(&nested(open, close, 50, "SELECT 1;")),
            "accepted",
            "50 levels of `{open}` are legal, and the plain SELECT below them is not a \
             scripting statement at all (bigquerytest-503519, 2026-08-24)",
        );
        assert_eq!(
            structure_of(&nested(open, close, 51, "SELECT 1;")),
            format!("{refused} at [1:{at}]"),
            "the 51st `{open}` is itself the statement that nests too deep, and the service \
             positions the refusal on it (bigquerytest-503519, 2026-08-24)",
        );
    }
}

#[test]
fn a_plain_sql_statement_may_stand_below_fifty_scripting_ones() {
    let deep = ["BEGIN"].repeat(50).join(" ");
    let close = ["END;"].repeat(50).join(" ");
    let refused = "Script statement nesting level exceeds maximum supported limit of 50";
    for (statement, service) in [
        ("SELECT 1;", "accepted".to_owned()),
        ("ASSERT TRUE;", "accepted".to_owned()),
        ("CREATE TEMP FUNCTION f() AS (1);", "accepted".to_owned()),
        ("EXECUTE IMMEDIATE 'SELECT 1';", "accepted".to_owned()),
        ("SET x = 1;", format!("{refused} at [1:318]")),
        ("DECLARE y INT64;", format!("{refused} at [1:318]")),
        ("RETURN;", format!("{refused} at [1:318]")),
        (
            "RAISE USING MESSAGE = 'x';",
            format!("{refused} at [1:318]"),
        ),
        ("BEGIN SELECT 1; END;", format!("{refused} at [1:318]")),
        (
            "IF TRUE THEN SELECT 1; END IF;",
            format!("{refused} at [1:318]"),
        ),
    ] {
        assert_eq!(
            structure_of(&format!("DECLARE x INT64; {deep} {statement} {close}")),
            service,
            "at level 51, `{statement}` answered this on bigquerytest-503519 on 2026-08-24; \
             the limit counts only the statements the script executor owns",
        );
    }
}

#[test]
fn a_break_counts_towards_the_nesting_limit_where_the_query_beside_it_does_not() {
    let refused = "Script statement nesting level exceeds maximum supported limit of 50";
    for (blocks, service) in [
        (48, "accepted".to_owned()),
        (49, format!("{refused} at [1:305]")),
    ] {
        assert_eq!(
            structure_of(&format!(
                "lbl: LOOP {} BREAK lbl; {} END LOOP;",
                ["BEGIN"].repeat(blocks).join(" "),
                ["END;"].repeat(blocks).join(" ")
            )),
            service,
            "one loop and {blocks} blocks put the BREAK at level {}, measured on \
             bigquerytest-503519 on 2026-08-24",
            blocks + 2,
        );
    }
    assert_eq!(
        structure_of(&format!(
            "{} SELECT 1; BREAK; {}",
            ["LOOP"].repeat(50).join(" "),
            ["END LOOP;"].repeat(50).join(" ")
        )),
        format!("{refused} at [1:261]"),
        "below 50 loops the SELECT at column 251 passes and the BREAK at column 261 does not, \
         which is the whole rule in one statement list (bigquerytest-503519, 2026-08-24)",
    );
}

#[test]
fn the_nesting_limit_is_reached_before_a_declaration_is_checked() {
    let refused = "Script statement nesting level exceeds maximum supported limit of 50";
    for (loops, service) in [
        (50, "Variable 'r' redeclaration at [1:33]".to_owned()),
        (51, format!("{refused} at [1:1401]")),
    ] {
        assert_eq!(
            structure_of(&format!(
                "{} SELECT 1; {}",
                ["FOR r IN (SELECT 1 AS a) DO"].repeat(loops).join(" "),
                ["END FOR;"].repeat(loops).join(" ")
            )),
            service,
            "nested FOR loops reuse the loop variable, so 50 of them answer the declaration \
             walk and 51 answer the nesting pass instead (bigquerytest-503519, 2026-08-24)",
        );
    }
}

#[test]
fn a_request_may_not_mix_named_and_positional_parameters() {
    #[rustfmt::skip]
    assert_structures(
        "on 2026-08-25 answered this: the \
     rule is the whole request's rather than one statement's, it stands at the request's \
     first character however far into it the second kind is written, and a request \
     carrying one kind is left to the analyzer — which is what still answers `Query \
     error: Positional parameters are not supported` for the `?` alone",
        &[
            ("SELECT 1 AS a; SELECT @b", "accepted"),
            ("SELECT 1 AS a; SELECT ?", "accepted"),
            ("SELECT ?, @b", "Cannot mix named and positional parameters in scripts at [1:1]"),
            (
                "SELECT 1 AS a; SELECT ?, @b",
                "Cannot mix named and positional parameters in scripts at [1:1]",
            ),
            (
                "IF ? THEN SELECT @b; END IF",
                "Cannot mix named and positional parameters in scripts at [1:1]",
            ),
        ],
    );
}

#[test]
fn a_declaration_is_checked_before_a_mixed_parameter_list_and_that_before_a_jump() {
    assert_structures(
        "on 2026-08-25 answered this: \
     the declaration walk outranks the mixed parameter list and that outranks the label \
     checks",
        &[
            (
                "DECLARE x INT64; DECLARE x INT64; SELECT ?, @b",
                "Variable 'x' redeclaration at [1:26]",
            ),
            (
                "SELECT ?, @b; DECLARE x INT64",
                "Variable declarations are allowed only at the start of a block or script at [1:15]",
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
                "Variable declarations are allowed only at the start of a block or script at [1:18]",
            ),
        ],
    );
}

#[test]
fn a_bare_raise_is_checked_after_the_declarations_and_before_the_parameters_and_jumps() {
    let re_raise = "Cannot re-raise an existing exception outside of an exception handler";
    assert_structures(
        "on 2026-09-27 answered this",
        &[
            ("BREAK; RAISE", format!("{re_raise} at [1:8]")),
            ("RAISE; BREAK", format!("{re_raise} at [1:1]")),
            ("RAISE; SELECT @a, ?", format!("{re_raise} at [1:1]")),
            (
                "RAISE; BEGIN DECLARE x INT64; DECLARE x INT64; END",
                "Variable 'x' redeclaration at [1:39]".to_owned(),
            ),
            (
                "DECLARE x INT64; RAISE; BREAK; DECLARE y INT64",
                "Variable declarations are allowed only at the start of a block or script at [1:32]"
                    .to_owned(),
            ),
        ],
    );
}

#[test]
fn a_procedure_body_leaves_its_jumps_and_re_raises_to_the_statement() {
    assert_structures(
        "on 2026-09-27 answered this; run, the handler's CREATE PROCEDURE statement then \
         answers `Cannot re-raise an existing exception outside of an exception handler` at \
         its RAISE",
        &[
            (
                "LOOP CREATE PROCEDURE sq_scratch.zz_nope() BEGIN BREAK; END; END LOOP",
                "accepted",
            ),
            (
                "lbl: LOOP CREATE PROCEDURE sq_scratch.zz_nope() BEGIN CONTINUE lbl; END; END LOOP",
                "accepted",
            ),
            (
                "lbl: LOOP CREATE PROCEDURE sq_scratch.zz_nope() BEGIN BREAK nosuch; END; END LOOP",
                "accepted",
            ),
            (
                "LOOP CREATE PROCEDURE sq_scratch.zz_nope() BEGIN RAISE; END; END LOOP",
                "accepted",
            ),
            (
                "BEGIN SELECT 1; EXCEPTION WHEN ERROR THEN \
                 CREATE PROCEDURE sq_scratch.zz_nope() BEGIN BREAK; END; END",
                "accepted",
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
        ],
    );
}

#[test]
fn an_assignment_to_a_system_variable_or_parameter_is_not_a_nested_scripting_statement() {
    let deep = ["BEGIN"].repeat(50).join(" ");
    let close = ["END;"].repeat(50).join(" ");
    for (statement, service) in [
        ("SET @@time_zone = 'UTC';", "accepted"),
        (
            "SET @p = 1;",
            "Statement not supported: ParameterAssignment at [1:318]",
        ),
    ] {
        assert_eq!(
            structure_of(&format!("DECLARE x INT64; {deep} {statement} {close}")),
            service,
            "at level 51, `{statement}` answered this on bigquerytest-503519 on 2026-09-27",
        );
    }
}

#[test]
fn a_procedure_body_block_is_not_a_nesting_level_of_its_own() {
    let refused = "Script statement nesting level exceeds maximum supported limit of 50";
    for (blocks, body, service) in [
        (48, "BEGIN SELECT 1; END;", "accepted".to_owned()),
        (49, "SET x = 1;", format!("{refused} at [1:356]")),
        (50, "SELECT 1;", format!("{refused} at [1:356]")),
    ] {
        assert_eq!(
            structure_of(&format!(
                "DECLARE x INT64; {} CREATE PROCEDURE sq_scratch.zz_nope() BEGIN {body} END; {}",
                ["BEGIN"].repeat(blocks).join(" "),
                ["END;"].repeat(blocks).join(" ")
            )),
            service,
            "a CREATE PROCEDURE under {blocks} blocks answered this on bigquerytest-503519 on \
             2026-09-27: its body's statements stand one level below it, its BEGIN at its own",
        );
    }
}

#[test]
fn dynamic_sql_refuses_every_statement_the_script_executor_owns() {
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
            "`EXECUTE IMMEDIATE '{sql}'` against bigquerytest-503519 on 2026-08-25 answered \
             accordingly — a refused kind is named by upstream's parse-node name rather than by \
             the keyword the request writes, which is why a LOOP is refused as WhileStatement",
        );
    }
}

#[test]
fn a_sentence_is_the_bigquery_string_without_the_position_it_would_append() {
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
        assert_eq!(
            (
                refusal.sentence().as_str(),
                refusal.bigquery_string().as_str()
            ),
            (sentence, positioned),
            "`EXECUTE IMMEDIATE '{sql}'` against bigquerytest-503519 on 2026-08-25 quoted \
             the sentence and dropped the position",
        );
    }
}

#[test]
fn a_value_is_assignable_to_a_variable_it_widens_to_and_not_to_one_it_narrows_to() {
    use bigquerysql::{Type, types::type_is_assignable};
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
            "`DECLARE x {to:?}; EXECUTE IMMEDIATE 'SELECT <{from:?}>' INTO x` against \
             bigquerytest-503519 on 2026-08-25 either filled the variable or answered `Value \
             returned by Dynamic SQL has type ... which is not assignable to variable x of type \
             ...`, so an INTO assignment is the analyzer's own assignment coercion rather than \
             a CAST",
        );
    }
}

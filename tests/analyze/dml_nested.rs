use super::assert_outcomes_against;
use bigquerysql::ErrorKind;
use bigquerysql::{
    AnalysisKind, Column, SimpleCatalog, SimpleTable, Type, analyze, types::StructField,
};
use std::sync::Arc;

fn array(element: Type) -> Type {
    Type::Array(Arc::new(element))
}

fn catalog() -> SimpleCatalog {
    SimpleCatalog::new()
        .with_table(SimpleTable::new(
            "codex_nested_dml_20260915",
            vec![
                Column::new("id", Type::Int64),
                Column::new("arr", array(Type::Int64)),
                Column::new(
                    "items",
                    array(Type::Struct(
                        vec![
                            StructField::named("x", Type::Int64),
                            StructField::named("ys", array(Type::Int64)),
                        ]
                        .into(),
                    )),
                ),
            ],
        ))
        .with_table(SimpleTable::new(
            "codex_nested_json_20260915",
            vec![
                Column::new("arr", array(Type::Json)),
                Column::new(
                    "nested",
                    array(Type::Struct(
                        vec![StructField::named("j", Type::Json)].into(),
                    )),
                ),
            ],
        ))
        .with_table(SimpleTable::new(
            "codex_nested_audit_20260915",
            vec![Column::new("arr", array(Type::Int64))],
        ))
}

#[track_caller]
fn assert_outcomes(cases: &[(&str, &str)]) {
    assert_outcomes_against(&catalog(), cases);
}

#[test]
fn a_nested_statement_resolves_before_the_bigquery_refusal() {
    assert_outcomes(&[
        (
            "UPDATE sq_scratch.codex_nested_dml_20260915 SET (DELETE arr WHERE true) WHERE true",
            "Nested UPDATE not yet supported.",
        ),
        (
            "UPDATE sq_scratch.codex_nested_dml_20260915 SET (UPDATE arr a SET a = 1 WHERE true) WHERE true",
            "Nested UPDATE not yet supported.",
        ),
        (
            "UPDATE sq_scratch.codex_nested_dml_20260915 SET (INSERT arr VALUES (1)) WHERE true",
            "Nested UPDATE not yet supported.",
        ),
        (
            "UPDATE sq_scratch.codex_nested_dml_20260915 SET (DELETE items WHERE x = 1) WHERE true",
            "Nested UPDATE not yet supported.",
        ),
        (
            "UPDATE sq_scratch.codex_nested_dml_20260915 SET (UPDATE items SET x = 2 WHERE true) WHERE true",
            "Nested UPDATE not yet supported.",
        ),
        (
            "UPDATE sq_scratch.codex_nested_dml_20260915 SET (UPDATE items SET items = STRUCT(1 AS x, [2] AS ys) WHERE true) WHERE true",
            "Nested UPDATE not yet supported.",
        ),
        (
            "UPDATE sq_scratch.codex_nested_dml_20260915 SET (INSERT arr SELECT 1) WHERE true",
            "Nested UPDATE not yet supported.",
        ),
        (
            "UPDATE sq_scratch.codex_nested_dml_20260915 SET (INSERT arr VALUES (DEFAULT)) WHERE true",
            "Nested UPDATE not yet supported.",
        ),
        (
            "UPDATE sq_scratch.codex_nested_dml_20260915 SET (UPDATE items SET (DELETE ys WHERE true) WHERE true) WHERE true",
            "Nested UPDATE not yet supported.",
        ),
        (
            "UPDATE sq_scratch.codex_nested_dml_20260915 SET (INSERT arr (x,y) VALUES (1)) WHERE true",
            "Nested UPDATE not yet supported.",
        ),
        (
            "UPDATE sq_scratch.codex_nested_dml_20260915 SET (UPDATE arr SET arr = 1 FROM nonexistent WHERE true) WHERE true",
            "Nested UPDATE not yet supported.",
        ),
        (
            "UPDATE sq_scratch.codex_nested_dml_20260915 SET (DELETE arr WHERE true ASSERT_ROWS_MODIFIED 1) WHERE true",
            "Nested UPDATE not yet supported.",
        ),
        (
            "UPDATE sq_scratch.codex_nested_dml_20260915 SET (INSERT arr VALUES (1) ASSERT_ROWS_MODIFIED 1) WHERE true",
            "Nested UPDATE not yet supported.",
        ),
        (
            "UPDATE sq_scratch.codex_nested_dml_20260915 SET (UPDATE items SET x = DEFAULT WHERE true) WHERE true",
            "Nested UPDATE not yet supported.",
        ),
        (
            "UPDATE sq_scratch.codex_nested_audit_20260915 SET (UPDATE arr SET arr = 1 WHERE true ASSERT_ROWS_MODIFIED 1) WHERE true",
            "Nested UPDATE not yet supported.",
        ),
        (
            "UPDATE sq_scratch.codex_nested_dml_20260915 SET (DELETE arr WHERE true), id = missing WHERE true",
            "Unrecognized name: missing at [1:79]",
        ),
        (
            "UPDATE sq_scratch.codex_nested_dml_20260915 SET (DELETE arr WHERE true), id = DEFAULT WHERE true ASSERT_ROWS_MODIFIED 1",
            "Unsupported UPDATE statement.",
        ),
    ]);
    let error = analyze(
        "UPDATE sq_scratch.codex_nested_dml_20260915 SET (DELETE arr WHERE true) WHERE true",
        &catalog(),
    )
    .unwrap_err();
    assert_eq!(
        error.kind(),
        ErrorKind::Analysis(AnalysisKind::ProductRestriction)
    );
}

#[test]
fn a_nested_scope_exposes_only_the_array_element() {
    assert_outcomes(&[
        (
            "UPDATE sq_scratch.codex_nested_dml_20260915 SET (DELETE arr WHERE missing = 1) WHERE true",
            "Unrecognized name: missing at [1:67]",
        ),
        (
            "UPDATE sq_scratch.codex_nested_dml_20260915 SET (DELETE arr WHERE id = 1) WHERE true",
            "Unrecognized name: id at [1:67]",
        ),
        (
            "UPDATE sq_scratch.codex_nested_dml_20260915 SET (UPDATE arr a SET a = id WHERE true) WHERE true",
            "Unrecognized name: id at [1:71]",
        ),
        (
            "UPDATE sq_scratch.codex_nested_dml_20260915 SET (INSERT arr VALUES (id)) WHERE true",
            "Unrecognized name: id at [1:69]",
        ),
        (
            "UPDATE sq_scratch.codex_nested_dml_20260915 SET (INSERT arr SELECT missing) WHERE true",
            "Unrecognized name: missing at [1:68]",
        ),
        (
            "UPDATE sq_scratch.codex_nested_dml_20260915 SET (UPDATE items SET x = missing WHERE true) WHERE true",
            "Unrecognized name: missing at [1:71]",
        ),
        (
            "UPDATE sq_scratch.codex_nested_dml_20260915 SET (UPDATE arr SET arr = x FROM UNNEST([1]) x WHERE true) WHERE true",
            "Unrecognized name: x at [1:71]",
        ),
    ]);
}

#[test]
fn a_nested_target_must_be_an_array_and_not_an_element() {
    assert_outcomes(&[
        (
            "UPDATE sq_scratch.codex_nested_dml_20260915 SET (DELETE id WHERE true) WHERE true",
            "Update target id for nested DELETE must be of type ARRAY, but was INT64 at [1:57]",
        ),
        (
            "UPDATE sq_scratch.codex_nested_dml_20260915 SET (INSERT id VALUES (1)) WHERE true",
            "Update target id for nested INSERT must be of type ARRAY, but was INT64 at [1:57]",
        ),
        (
            "UPDATE sq_scratch.codex_nested_dml_20260915 SET (UPDATE id SET id = 1 WHERE true) WHERE true",
            "Update target id for nested UPDATE must be of type ARRAY, but was INT64 at [1:57]",
        ),
        (
            "UPDATE sq_scratch.codex_nested_dml_20260915 SET (DELETE arr[0] WHERE true) WHERE true",
            "The target of a nested DML statement cannot reference an array element at [1:61]",
        ),
        (
            "UPDATE sq_scratch.codex_nested_dml_20260915 SET (UPDATE items[0].ys SET ys = 2 WHERE true) WHERE true",
            "The target of a nested DML statement cannot reference an array element at [1:63]",
        ),
        (
            "UPDATE sq_scratch.codex_nested_dml_20260915 SET (DELETE missing[0] WHERE true) WHERE true",
            "The target of a nested DML statement cannot reference an array element at [1:65]",
        ),
    ]);
}

#[test]
fn a_nested_statement_body_error_precedes_the_bigquery_refusal() {
    assert_outcomes(&[
        (
            "UPDATE sq_scratch.codex_nested_dml_20260915 SET (DELETE arr WITH OFFSET off WHERE true) WHERE true",
            "DELETE does not support WITH OFFSET at [1:61]",
        ),
        (
            "UPDATE sq_scratch.codex_nested_dml_20260915 SET (UPDATE arr WITH OFFSET off SET arr = 1 WHERE true) WHERE true",
            "UPDATE ... SET does not support WITH OFFSET at [1:61]",
        ),
        (
            "UPDATE sq_scratch.codex_nested_dml_20260915 SET (DELETE arr) WHERE true",
            "DELETE must have a WHERE clause at [1:50]",
        ),
        (
            "UPDATE sq_scratch.codex_nested_dml_20260915 SET (UPDATE arr SET arr = 1) WHERE true",
            "UPDATE must have a WHERE clause at [1:50]",
        ),
        (
            "UPDATE sq_scratch.codex_nested_dml_20260915 SET (DELETE arr WHERE 1) WHERE true",
            "WHERE clause should return type BOOL, but returns INT64 at [1:67]",
        ),
        (
            "UPDATE sq_scratch.codex_nested_dml_20260915 SET (INSERT OR IGNORE arr VALUES (1)) WHERE true",
            "Nested INSERTs cannot have insert mode IGNORE at [1:50]",
        ),
        (
            "UPDATE sq_scratch.codex_nested_dml_20260915 SET (INSERT arr VALUES (1, 2)) WHERE true",
            "Inserted row has wrong column count; Has 2, expected 1 at [1:68]",
        ),
        (
            "UPDATE sq_scratch.codex_nested_dml_20260915 SET (INSERT arr VALUES ('s')) WHERE true",
            "Value has type STRING which cannot be inserted into column arr, which has type INT64 at [1:69]",
        ),
        (
            "UPDATE sq_scratch.codex_nested_audit_20260915 SET (INSERT arr (x,y) VALUES (1,2)) WHERE true",
            "Inserted row has wrong column count; Has 2, expected 1 at [1:76]",
        ),
        (
            "UPDATE sq_scratch.codex_nested_audit_20260915 SET (INSERT arr (x,x) VALUES (1)) WHERE true",
            "Nested UPDATE not yet supported.",
        ),
    ]);
}

#[test]
fn nested_hints_and_returning_precede_body_resolution_errors() {
    assert_outcomes(&[
        (
            "UPDATE sq_scratch.codex_nested_audit_20260915 SET (DELETE arr @{foo=missing} WHERE missing) WHERE true",
            "Nested DELETE statement does not support hints at [1:63]",
        ),
        (
            "UPDATE sq_scratch.codex_nested_audit_20260915 SET (UPDATE arr @{foo=missing} SET arr = missing WHERE true) WHERE true",
            "Nested UPDATE statement does not support hints at [1:63]",
        ),
        (
            "UPDATE sq_scratch.codex_nested_audit_20260915 SET (INSERT OR IGNORE arr @{foo=missing} VALUES (missing)) WHERE true",
            "Nested INSERT statement does not support hints at [1:73]",
        ),
        (
            "UPDATE sq_scratch.codex_nested_audit_20260915 SET (DELETE arr WHERE true THEN RETURN missing) WHERE true",
            "THEN RETURN is not supported at [1:74]",
        ),
        (
            "UPDATE sq_scratch.codex_nested_audit_20260915 SET (UPDATE arr SET arr = missing WHERE true THEN RETURN missing) WHERE true",
            "THEN RETURN is not supported at [1:92]",
        ),
        (
            "UPDATE sq_scratch.codex_nested_audit_20260915 SET (INSERT arr VALUES (1) THEN RETURN missing) WHERE true",
            "THEN RETURN is not supported at [1:74]",
        ),
        (
            "UPDATE sq_scratch.codex_nested_audit_20260915 SET (INSERT arr VALUES (1) ON CONFLICT DO NOTHING) WHERE true",
            "ON CONFLICT is not supported at [1:74]",
        ),
    ]);
}

#[test]
fn nested_updates_retain_target_conflicts_and_statement_ordering() {
    assert_outcomes(&[
        (
            "UPDATE sq_scratch.codex_nested_dml_20260915 SET (DELETE arr WHERE true), arr = [2] WHERE true",
            "Update item arr cannot be assigned and also updated with a nested statement at [1:74]",
        ),
        (
            "UPDATE sq_scratch.codex_nested_dml_20260915 SET arr = [2], (DELETE arr WHERE true) WHERE true",
            "Update item arr cannot be updated with a nested DELETE and also assigned a value at [1:68]",
        ),
        (
            "UPDATE sq_scratch.codex_nested_dml_20260915 SET (INSERT arr VALUES (1)), (DELETE arr WHERE true) WHERE true",
            "DELETE occurs after INSERT for arr; nested statements referencing the same field must be written in the order DELETE, UPDATE, INSERT at [1:74]",
        ),
        (
            "UPDATE sq_scratch.codex_nested_dml_20260915 SET (UPDATE arr SET arr = 1 WHERE true), (DELETE arr WHERE true) WHERE true",
            "DELETE occurs after UPDATE for arr; nested statements referencing the same field must be written in the order DELETE, UPDATE, INSERT at [1:86]",
        ),
        (
            "UPDATE sq_scratch.codex_nested_dml_20260915 SET (DELETE arr WHERE true), (INSERT arr VALUES (1)), (UPDATE arr SET arr = 1 WHERE true) WHERE true",
            "UPDATE occurs after INSERT for arr; nested statements referencing the same field must be written in the order DELETE, UPDATE, INSERT at [1:99]",
        ),
    ]);
}

#[test]
fn an_inner_update_skips_column_writability_but_keeps_json_assignment_types() {
    assert_outcomes(&[
        (
            "UPDATE sq_scratch.codex_nested_json_20260915 SET (UPDATE arr AS a SET a.x = JSON '1' WHERE true) WHERE true",
            "Nested UPDATE not yet supported.",
        ),
        (
            "UPDATE sq_scratch.codex_nested_json_20260915 SET (UPDATE nested AS n SET n.j.x = JSON '1' WHERE true) WHERE true",
            "Nested UPDATE not yet supported.",
        ),
        (
            "UPDATE sq_scratch.codex_nested_json_20260915 SET (UPDATE arr AS a SET a = JSON '1' WHERE true) WHERE true",
            "Nested UPDATE not yet supported.",
        ),
        (
            "UPDATE sq_scratch.codex_nested_json_20260915 SET (UPDATE arr AS a SET a.x = 1 WHERE true) WHERE true",
            "Value of type INT64 cannot be assigned to a.x, which has type JSON at [1:77]",
        ),
        (
            "UPDATE sq_scratch.codex_nested_json_20260915 SET (UPDATE arr AS a SET a['x'] = JSON '1' WHERE true) WHERE true",
            "UPDATE ... SET does not support value modification with [] for type JSON at [1:73]",
        ),
    ]);
}

#[test]
fn recursive_nested_update_analysis_stays_within_the_required_stack_budget() {
    super::stack_budget::on_the_parser_stack_budget(|| {
        for depth in [1, 20, 120, 200] {
            let mut ty = array(Type::Int64);
            let mut item = "(DELETE children WHERE true)".to_string();
            for _ in 0..depth {
                ty = array(Type::Struct(
                    vec![StructField::named("children", ty)].into(),
                ));
                item = format!("(UPDATE children AS elem SET {item} WHERE true)");
            }
            let table = SimpleCatalog::new().with_table(SimpleTable::new(
                "recursive_dml",
                vec![Column::new("children", ty)],
            ));
            let sql = format!("UPDATE recursive_dml SET {item} WHERE true");
            let error = analyze(&sql, &table).unwrap_err();
            if depth < 200 {
                assert_eq!(error.message(), "Nested UPDATE not yet supported.");
            } else {
                assert!(matches!(
                    error.kind(),
                    ErrorKind::Parse | ErrorKind::Analysis(_)
                ));
                assert!(error.message().contains("nest"), "{error:?}");
            }
        }
    });
}

use bigquerysql::{
    AnalysisKind, Column, Error, SimpleCatalog, SimpleTable, Type, analyze, types::StructField,
};
use std::sync::Arc;

const TABLE: &str = "sq_scratch.codex_nested_dml_20260915";
const EVIDENCE: &str = "BigQuery smallquery-billing, 2026-09-15: positioned rejections measured with dry runs; nested DELETE, UPDATE, INSERT and recursive UPDATE product refusals also measured by execution";

fn array(element: Type) -> Type {
    Type::Array(Arc::new(element))
}

fn catalog() -> SimpleCatalog {
    SimpleCatalog::new().with_table(SimpleTable::new(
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
}

fn error(items_and_where: &str) -> Error {
    let sql = format!("UPDATE {TABLE} SET {items_and_where}");
    analyze(&sql, &catalog()).expect_err(EVIDENCE)
}

fn assert_replies(cases: &[(&str, &str)]) {
    for (sql, expected) in cases {
        let actual = error(sql);
        assert_eq!(actual.bigquery_string(), *expected, "{EVIDENCE}: {sql}");
        assert!(
            matches!(actual, Error::Analysis { .. }),
            "{sql}: {actual:?}"
        );
    }
}

#[test]
fn nested_statements_resolve_before_the_deferred_product_refusal() {
    for tail in [
        "(DELETE arr WHERE true) WHERE true",
        "(UPDATE arr a SET a = 1 WHERE true) WHERE true",
        "(INSERT arr VALUES (1)) WHERE true",
        "(DELETE items WHERE x = 1) WHERE true",
        "(UPDATE items SET x = 2 WHERE true) WHERE true",
        "(UPDATE items SET items = STRUCT(1 AS x, [2] AS ys) WHERE true) WHERE true",
        "(INSERT arr SELECT 1) WHERE true",
        "(INSERT arr VALUES (DEFAULT)) WHERE true",
        "(UPDATE items SET (DELETE ys WHERE true) WHERE true) WHERE true",
        "(INSERT arr (x,y) VALUES (1)) WHERE true",
        "(UPDATE arr SET arr = 1 FROM nonexistent WHERE true) WHERE true",
        "(DELETE arr WHERE true ASSERT_ROWS_MODIFIED 1) WHERE true",
        "(INSERT arr VALUES (1) ASSERT_ROWS_MODIFIED 1) WHERE true",
        "(UPDATE items SET x = DEFAULT WHERE true) WHERE true",
    ] {
        let actual = error(tail);
        assert_eq!(
            actual.message(),
            "Nested UPDATE not yet supported.",
            "{tail}: {EVIDENCE}"
        );
        assert_eq!(actual.span(), None);
        assert_eq!(
            actual.analysis_kind(),
            Some(AnalysisKind::ProductRestriction)
        );
    }
    assert_replies(&[
        (
            "(DELETE arr WHERE true), id = missing WHERE true",
            "Unrecognized name: missing at [1:79]",
        ),
        (
            "(DELETE arr WHERE true), id = DEFAULT WHERE true ASSERT_ROWS_MODIFIED 1",
            "Unsupported UPDATE statement.",
        ),
    ]);
}

#[test]
fn nested_scopes_expose_only_the_array_element_for_delete_and_update() {
    assert_replies(&[
        (
            "(DELETE arr WHERE missing = 1) WHERE true",
            "Unrecognized name: missing at [1:67]",
        ),
        (
            "(DELETE arr WHERE id = 1) WHERE true",
            "Unrecognized name: id at [1:67]",
        ),
        (
            "(UPDATE arr a SET a = id WHERE true) WHERE true",
            "Unrecognized name: id at [1:71]",
        ),
        (
            "(INSERT arr VALUES (id)) WHERE true",
            "Unrecognized name: id at [1:69]",
        ),
        (
            "(INSERT arr SELECT missing) WHERE true",
            "Unrecognized name: missing at [1:68]",
        ),
        (
            "(UPDATE items SET x = missing WHERE true) WHERE true",
            "Unrecognized name: missing at [1:71]",
        ),
        (
            "(UPDATE arr SET arr = x FROM UNNEST([1]) x WHERE true) WHERE true",
            "Unrecognized name: x at [1:71]",
        ),
    ]);
}

#[test]
fn nested_targets_require_arrays_and_refuse_subscripts_before_resolving_their_base() {
    assert_replies(&[
        (
            "(DELETE id WHERE true) WHERE true",
            "Update target id for nested DELETE must be of type ARRAY, but was INT64 at [1:57]",
        ),
        (
            "(INSERT id VALUES (1)) WHERE true",
            "Update target id for nested INSERT must be of type ARRAY, but was INT64 at [1:57]",
        ),
        (
            "(UPDATE id SET id = 1 WHERE true) WHERE true",
            "Update target id for nested UPDATE must be of type ARRAY, but was INT64 at [1:57]",
        ),
        (
            "(DELETE arr[0] WHERE true) WHERE true",
            "The target of a nested DML statement cannot reference an array element at [1:61]",
        ),
        (
            "(UPDATE items[0].ys SET ys = 2 WHERE true) WHERE true",
            "The target of a nested DML statement cannot reference an array element at [1:63]",
        ),
        (
            "(DELETE missing[0] WHERE true) WHERE true",
            "The target of a nested DML statement cannot reference an array element at [1:65]",
        ),
    ]);
}

#[test]
fn nested_statement_body_errors_precede_the_product_refusal() {
    assert_replies(&[
        (
            "(DELETE arr WITH OFFSET off WHERE true) WHERE true",
            "DELETE does not support WITH OFFSET at [1:61]",
        ),
        (
            "(UPDATE arr WITH OFFSET off SET arr = 1 WHERE true) WHERE true",
            "UPDATE ... SET does not support WITH OFFSET at [1:61]",
        ),
        (
            "(DELETE arr) WHERE true",
            "DELETE must have a WHERE clause at [1:50]",
        ),
        (
            "(UPDATE arr SET arr = 1) WHERE true",
            "UPDATE must have a WHERE clause at [1:50]",
        ),
        (
            "(DELETE arr WHERE 1) WHERE true",
            "WHERE clause should return type BOOL, but returns INT64 at [1:67]",
        ),
        (
            "(INSERT OR IGNORE arr VALUES (1)) WHERE true",
            "Nested INSERTs cannot have insert mode IGNORE at [1:50]",
        ),
        (
            "(INSERT arr VALUES (1, 2)) WHERE true",
            "Inserted row has wrong column count; Has 2, expected 1 at [1:68]",
        ),
        (
            "(INSERT arr VALUES ('s')) WHERE true",
            "Value has type STRING which cannot be inserted into column arr, which has type INT64 at [1:69]",
        ),
    ]);
}

#[test]
fn nested_updates_retain_target_conflicts_and_statement_ordering() {
    assert_replies(&[
        (
            "(DELETE arr WHERE true), arr = [2] WHERE true",
            "Update item arr cannot be assigned and also updated with a nested statement at [1:74]",
        ),
        (
            "arr = [2], (DELETE arr WHERE true) WHERE true",
            "Update item arr cannot be updated with a nested DELETE and also assigned a value at [1:68]",
        ),
        (
            "(INSERT arr VALUES (1)), (DELETE arr WHERE true) WHERE true",
            "DELETE occurs after INSERT for arr; nested statements referencing the same field must be written in the order DELETE, UPDATE, INSERT at [1:74]",
        ),
        (
            "(UPDATE arr SET arr = 1 WHERE true), (DELETE arr WHERE true) WHERE true",
            "DELETE occurs after UPDATE for arr; nested statements referencing the same field must be written in the order DELETE, UPDATE, INSERT at [1:86]",
        ),
        (
            "(DELETE arr WHERE true), (INSERT arr VALUES (1)), (UPDATE arr SET arr = 1 WHERE true) WHERE true",
            "UPDATE occurs after INSERT for arr; nested statements referencing the same field must be written in the order DELETE, UPDATE, INSERT at [1:99]",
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
                    error,
                    Error::Parse { .. } | Error::Analysis { .. }
                ));
                assert!(error.message().contains("nest"), "{error:?}");
            }
        }
    });
}

#[test]
fn inner_update_elements_skip_table_column_writability_but_preserve_json_assignment_types() {
    let table = SimpleCatalog::new().with_table(SimpleTable::new(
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
    ));
    for (item, expected) in [
        (
            "(UPDATE arr AS a SET a.x = JSON '1' WHERE true)",
            "Nested UPDATE not yet supported.",
        ),
        (
            "(UPDATE nested AS n SET n.j.x = JSON '1' WHERE true)",
            "Nested UPDATE not yet supported.",
        ),
        (
            "(UPDATE arr AS a SET a = JSON '1' WHERE true)",
            "Nested UPDATE not yet supported.",
        ),
        (
            "(UPDATE arr AS a SET a.x = 1 WHERE true)",
            "Value of type INT64 cannot be assigned to a.x, which has type JSON at [1:77]",
        ),
        (
            "(UPDATE arr AS a SET a['x'] = JSON '1' WHERE true)",
            "UPDATE ... SET does not support value modification with [] for type JSON at [1:73]",
        ),
    ] {
        let sql = format!("UPDATE sq_scratch.codex_nested_json_20260915 SET {item} WHERE true");
        let actual = analyze(&sql, &table).expect_err(EVIDENCE);
        assert_eq!(actual.bigquery_string(), expected, "{EVIDENCE}: {sql}");
    }
}

fn assert_audit_replies(cases: &[(&str, &str)]) {
    let table = SimpleCatalog::new().with_table(SimpleTable::new(
        "codex_nested_audit_20260915",
        vec![Column::new("arr", array(Type::Int64))],
    ));
    for (item, expected) in cases {
        let sql = format!("UPDATE sq_scratch.codex_nested_audit_20260915 SET {item} WHERE true");
        let actual = analyze(&sql, &table).expect_err(EVIDENCE);
        assert_eq!(actual.bigquery_string(), *expected, "{EVIDENCE}: {sql}");
    }
}

#[test]
fn nested_insert_column_lists_do_not_change_the_single_element_target() {
    assert_audit_replies(&[
        (
            "(INSERT arr (x,y) VALUES (1,2))",
            "Inserted row has wrong column count; Has 2, expected 1 at [1:76]",
        ),
        (
            "(INSERT arr (x,x) VALUES (1))",
            "Nested UPDATE not yet supported.",
        ),
    ]);
}

#[test]
fn nested_hints_and_returning_precede_body_resolution_errors() {
    assert_audit_replies(&[
        (
            "(DELETE arr @{foo=missing} WHERE missing)",
            "Nested DELETE statement does not support hints at [1:63]",
        ),
        (
            "(UPDATE arr @{foo=missing} SET arr = missing WHERE true)",
            "Nested UPDATE statement does not support hints at [1:63]",
        ),
        (
            "(INSERT OR IGNORE arr @{foo=missing} VALUES (missing))",
            "Nested INSERT statement does not support hints at [1:73]",
        ),
        (
            "(DELETE arr WHERE true THEN RETURN missing)",
            "THEN RETURN is not supported at [1:74]",
        ),
        (
            "(UPDATE arr SET arr = missing WHERE true THEN RETURN missing)",
            "THEN RETURN is not supported at [1:92]",
        ),
        (
            "(INSERT arr VALUES (1) THEN RETURN missing)",
            "THEN RETURN is not supported at [1:74]",
        ),
        (
            "(INSERT arr VALUES (1) ON CONFLICT DO NOTHING)",
            "ON CONFLICT is not supported at [1:74]",
        ),
    ]);
}

#[test]
fn an_inner_update_assertion_reaches_the_nested_product_rejection() {
    assert_audit_replies(&[(
        "(UPDATE arr SET arr = 1 WHERE true ASSERT_ROWS_MODIFIED 1)",
        "Nested UPDATE not yet supported.",
    )]);
}

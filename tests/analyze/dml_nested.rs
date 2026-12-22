use bigquerysql::ErrorKind;
use bigquerysql::{
    AnalysisKind, Column, SimpleCatalog, SimpleTable, Type, analyze, types::StructField,
};
use std::sync::Arc;

fn array(element: Type) -> Type {
    Type::Array(Arc::new(element))
}

pub(crate) fn catalog() -> SimpleCatalog {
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

#[test]
fn a_nested_statement_resolves_before_the_bigquery_refusal() {
    let error = analyze(
        "UPDATE sq_scratch.codex_nested_dml_20260915 SET (DELETE arr WHERE true) WHERE true",
        &catalog(),
    )
    .unwrap_err();
    assert_eq!(
        error.kind(),
        ErrorKind::Analysis(AnalysisKind::BigQueryRestriction)
    );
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

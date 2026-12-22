use super::data_movement::Evaluates;
use super::{resolved, tree};
use crate::schema::columns;
use bigquerysql::catalog::{
    ConstantEvaluation, SimpleTableValuedFunction, TableValuedFunctionArgument,
    TableValuedFunctionArgumentKind, TableValuedFunctionResult, TableValuedFunctionSignature,
};
use bigquerysql::resolved as r;
use bigquerysql::{ErrorKind, SimpleCatalog};

#[test]
fn a_computed_key_argument_is_checked_once_the_catalog_evaluates_it() {
    let sql = "SELECT KEYS.REWRAP_KEYSET('x', FORMAT('%d', 1), b'x')";
    let answer = |evaluation| tree(&Evaluates(evaluation), sql).unwrap_err();
    let failed = ConstantEvaluation::EvaluationError("division by zero: 1 / 0".into());
    let null = ConstantEvaluation::Evaluated(r::Value::Null);
    let name = ConstantEvaluation::Evaluated(r::Value::String("1".into()));
    let required = "keys.rewrap_keyset requires argument at index 1 to be";
    assert_eq!(answer(failed).message(), format!("{required} a constant"));
    assert_eq!(answer(null).message(), format!("{required} non null"));
    assert!(answer(name).message().ends_with("\nProvided: 1"));
    let error = answer(ConstantEvaluation::NotEvaluated);
    assert_eq!(error.kind(), ErrorKind::Unsupported);
}

pub(crate) fn catalog() -> SimpleCatalog {
    super::catalog().with_table_valued_function(SimpleTableValuedFunction::new(
        ["ML", "PREDICT"],
        TableValuedFunctionSignature {
            arguments: vec![TableValuedFunctionArgument::new(
                TableValuedFunctionArgumentKind::AnyRelation,
            )],
            result: TableValuedFunctionResult::RelationWithSchema(columns("predicted FLOAT64")),
        },
    ))
}

#[test]
fn a_chained_call_resolves_to_the_tree_of_its_ordinary_spelling() {
    for (chained, ordinary) in [
        ("SELECT (1-5).abs()", "SELECT abs(1-5)"),
        (
            "SELECT \"abc\".concat(\"def\").substr(2,2)",
            "SELECT substr(concat(\"abc\", \"def\"), 2, 2)",
        ),
        (
            "SELECT \"2023-01-01\".date_add(interval 1 year)",
            "SELECT date_add(\"2023-01-01\", interval 1 year)",
        ),
        ("SELECT true.if(1,4)", "SELECT if(true,1,4)"),
        (
            "SELECT (Key).sum() FROM KeyValue",
            "SELECT sum(Key) FROM KeyValue",
        ),
        (
            "SELECT (Value).count(distinct) FROM KeyValue",
            "SELECT count(distinct Value) FROM KeyValue",
        ),
        (
            "SELECT (Key).sum() OVER () FROM KeyValue",
            "SELECT sum(Key) OVER () FROM KeyValue",
        ),
    ] {
        assert_eq!(resolved(chained), resolved(ordinary), "for `{chained}`");
    }
}

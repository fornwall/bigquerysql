use super::{assert_outcomes_against, resolved};
use bigquerysql::catalog::{
    SimpleTableValuedFunction, TableValuedFunctionArgument, TableValuedFunctionOutput,
    TableValuedFunctionResult, TableValuedFunctionSignature,
};
use bigquerysql::{Column, SimpleCatalog, SimpleTable, Type};

#[test]
fn a_catalog_tvf_in_scalar_call_position_is_not_expected_there() {
    let catalog = SimpleCatalog::new().with_table_valued_function(SimpleTableValuedFunction::new(
        ["ML", "PREDICT"],
        vec![TableValuedFunctionSignature {
            arguments: vec![TableValuedFunctionArgument::any_relation()],
            result: TableValuedFunctionResult::RelationWithSchema(vec![Column::new(
                "predicted",
                Type::Float64,
            )]),
        }],
        TableValuedFunctionOutput::Fixed(vec![Column::new("predicted", Type::Float64)]),
    ));
    // When the scalar lookup misses, the table-valued lookup keeps the SAFE prefix in its path.
    assert_outcomes_against(
        &catalog,
        &[
            (
                "SELECT ML.PREDICT(MODEL sq_scratch.m)",
                "Table-valued function is not expected here: ML.PREDICT at [1:8]",
            ),
            (
                "SELECT ML.PREDICT(1)",
                "Table-valued function is not expected here: ML.PREDICT at [1:8]",
            ),
            (
                "SELECT SAFE.ML.PREDICT(1)",
                "Function not found: ML.PREDICT at [1:8]",
            ),
        ],
    );
}

#[test]
fn in_subquery_casts_only_between_unequal_equivalent_types() {
    let equal = resolved("SELECT STRUCT(1 AS a) IN (SELECT STRUCT(1 AS a))");
    assert!(!equal.contains("in_subquery_cast"), "{equal}");
}

#[test]
fn an_array_position_coerces_to_int64() {
    let narrow = SimpleCatalog::new().with_table(SimpleTable::new(
        "narrow",
        vec![
            Column::new("i32", Type::Int32),
            Column::new("u32", Type::Uint32),
            Column::new("s", Type::String),
        ],
    ));
    for column in ["i32", "u32"] {
        let sql = format!("SELECT [1,2][OFFSET({column})] FROM narrow");
        let tree = super::analyzed_against(&narrow, &sql).debug_string();
        assert!(tree.contains("$array_at_offset("), "for `{sql}`:\n{tree}");
        assert!(
            tree.contains("Cast(ColumnRef(narrow."),
            "for `{sql}`:\n{tree}"
        );
    }
    assert_outcomes_against(
        &narrow,
        &[(
            "SELECT [1,2][OFFSET(s)] FROM narrow",
            "Array position in [] must be coercible to INT64 type, but has type STRING at [1:21]",
        )],
    );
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

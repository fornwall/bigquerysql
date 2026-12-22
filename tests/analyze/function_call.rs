use super::resolved;
use crate::schema::columns;
use bigquerysql::catalog::{
    SimpleTableValuedFunction, TableValuedFunctionArgument, TableValuedFunctionOutput,
    TableValuedFunctionResult, TableValuedFunctionSignature,
};
use bigquerysql::{Column, SimpleCatalog, SimpleTable, Type};

pub(crate) fn catalog() -> SimpleCatalog {
    let predicted = || columns("predicted FLOAT64");
    super::catalog()
        .with_table(SimpleTable::new(
            "narrow",
            vec![
                Column::new("i32", Type::Int32),
                Column::new("u32", Type::Uint32),
            ],
        ))
        .with_table_valued_function(SimpleTableValuedFunction::new(
            ["ML", "PREDICT"],
            TableValuedFunctionSignature {
                arguments: vec![TableValuedFunctionArgument::any_relation()],
                result: TableValuedFunctionResult::RelationWithSchema(predicted()),
            },
            TableValuedFunctionOutput::Fixed(predicted()),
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

use super::resolved;
use crate::schema::columns;
use bigquerysql::SimpleCatalog;
use bigquerysql::catalog::{
    SimpleTableValuedFunction, TableValuedFunctionArgument, TableValuedFunctionArgumentKind,
    TableValuedFunctionResult, TableValuedFunctionSignature,
};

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

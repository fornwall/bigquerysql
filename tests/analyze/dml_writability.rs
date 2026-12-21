use super::{ACCEPTED, analyzed_against, assert_outcomes_against};
use bigquerysql::ErrorKind;
use bigquerysql::{Column, SimpleCatalog, SimpleTable, Type, resolved as r, types::StructField};

pub(crate) fn catalog() -> SimpleCatalog {
    SimpleCatalog::new()
        .with_table(SimpleTable::new(
            "stamped",
            vec![
                Column::new("a", Type::Int64),
                Column::pseudo("_PARTITIONTIME", Type::Timestamp).with_writable(false),
            ],
        ))
        .with_table(SimpleTable::new(
            "source",
            vec![Column::new("a", Type::Int64)],
        ))
        .with_table(SimpleTable::new(
            "generated",
            vec![
                Column::new("a", Type::Int64),
                Column::new("computed", Type::Int64).with_writable(false),
                Column::new("b", Type::Int64),
            ],
        ))
        .with_table(SimpleTable::new(
            "source_pair",
            vec![Column::new("a", Type::Int64), Column::new("b", Type::Int64)],
        ))
        .with_table(SimpleTable::new(
            "locked",
            vec![Column::new("computed", Type::Int64).with_writable(false)],
        ))
        .with_table(SimpleTable::new(
            "open",
            vec![
                Column::new("a", Type::Int64),
                Column::pseudo("_OPEN", Type::Int64),
            ],
        ))
        .with_table(SimpleTable::new(
            "p",
            vec![
                Column::new("a", Type::Int64),
                Column::new("b", Type::String),
                Column::new(
                    "arr",
                    Type::Array(
                        Type::Struct(vec![StructField::named("x", Type::Int64)].into()).into(),
                    ),
                ),
                Column::pseudo("_PARTITIONTIME", Type::Timestamp),
                Column::pseudo("_PARTITIONDATE", Type::Date).with_writable(false),
            ],
        ))
}

fn inserted_columns(columns: &[r::ResolvedColumn]) -> Vec<&str> {
    columns.iter().map(|column| &*column.name).collect()
}

#[test]
fn a_non_writable_column_is_refused_where_it_is_written() {
    let error = super::rejected_against(
        &catalog(),
        "INSERT INTO stamped(_PARTITIONTIME) VALUES(TIMESTAMP '2020-01-01')",
    );
    assert!(matches!(error.kind(), ErrorKind::Analysis(_)), "{error:?}");
}

#[test]
fn an_omitted_insert_column_list_names_only_writable_non_pseudo_columns() {
    let r::Statement::Insert(insert) = analyzed_against(&catalog(), "INSERT INTO open VALUES(1)")
    else {
        panic!("INSERT resolves to InsertStmt")
    };
    assert_eq!(inserted_columns(&insert.insert_column_list), ["a"]);

    let r::Statement::Insert(insert) =
        analyzed_against(&catalog(), "INSERT INTO generated VALUES(1, 2)")
    else {
        panic!("INSERT resolves to InsertStmt")
    };
    assert_eq!(inserted_columns(&insert.insert_column_list), ["a", "b"]);

    let r::Statement::Merge(merge) = analyzed_against(
        &catalog(),
        "MERGE generated t USING source_pair s ON false WHEN NOT MATCHED THEN INSERT ROW",
    ) else {
        panic!("MERGE resolves to MergeStmt")
    };
    let [insert] = &merge.when_clause_list[..] else {
        panic!("MERGE has one INSERT action")
    };
    assert_eq!(inserted_columns(&insert.insert_column_list), ["a", "b"]);
    assert_eq!(insert.insert_row.as_ref().unwrap().value_list.len(), 2);
}

#[test]
fn a_column_may_allow_only_an_update_to_default() {
    let catalog = SimpleCatalog::new().with_table(SimpleTable::new(
        "t",
        vec![
            Column::new("a", Type::Int64)
                .with_writable(false)
                .with_update_unwritable_to_default(true),
        ],
    ));
    assert_outcomes_against(
        &catalog,
        &[
            ("UPDATE t SET a = DEFAULT WHERE true", ACCEPTED),
            (
                "MERGE t USING (SELECT 1 x) s ON true WHEN MATCHED THEN UPDATE SET a = DEFAULT",
                ACCEPTED,
            ),
            (
                "UPDATE t SET a = 1 WHERE true",
                "Cannot UPDATE value on non-writable column: a at [1:14]",
            ),
            (
                "UPDATE t SET a = NULL WHERE true",
                "Cannot UPDATE value on non-writable column: a at [1:14]",
            ),
            (
                "INSERT t(a) VALUES(DEFAULT)",
                "Cannot INSERT value on non-writable column: a at [1:10]",
            ),
            (
                "MERGE t USING (SELECT 1 x) s ON true WHEN MATCHED THEN UPDATE SET a = 1",
                "Cannot UPDATE value on non-writable column: a at [1:67]",
            ),
        ],
    );
}

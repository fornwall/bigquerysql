use super::{ACCEPTED_OUTRIGHT, analyzed_against, assert_replies_against};
use bigquerysql::{
    Column, Error, SimpleCatalog, SimpleTable, Type, resolved as r, types::StructField,
};

fn catalog() -> SimpleCatalog {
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
}

fn inserted_columns(columns: &[r::ResolvedColumn]) -> Vec<&str> {
    columns.iter().map(|column| &*column.name).collect()
}

#[test]
fn a_non_writable_column_is_refused_where_it_is_written() {
    assert_replies_against(
        &catalog(),
        &[
            (
                "INSERT INTO stamped(a, _PARTITIONTIME) VALUES(1, TIMESTAMP '2020-01-01')",
                "ERROR: Cannot INSERT value on non-writable column: _PARTITIONTIME [at 1:24]",
            ),
            (
                "MERGE stamped AS t USING source AS s ON t.a = s.a \
                 WHEN NOT MATCHED THEN INSERT(a, _PARTITIONTIME) VALUES(1, TIMESTAMP '2020-01-01')",
                "ERROR: Cannot INSERT value on non-writable column: _PARTITIONTIME [at 1:83]",
            ),
            (
                "UPDATE stamped SET _PARTITIONTIME = nosuch WHERE true",
                "ERROR: Cannot UPDATE value on non-writable column: _PARTITIONTIME [at 1:20]",
            ),
            (
                "INSERT INTO generated VALUES(1, 2, 3)",
                "ERROR: Inserted row has wrong column count; Has 3, expected 2 [at 1:29]",
            ),
            (
                "INSERT INTO locked VALUES(1)",
                "ERROR: No writable column in target table [at 1:1]",
            ),
            (
                "MERGE locked t USING source s ON false WHEN NOT MATCHED THEN INSERT VALUES(1)",
                "ERROR: No writable column in target table [at 1:62]",
            ),
            ("INSERT INTO open(a, _OPEN) VALUES(1, 2)", ACCEPTED_OUTRIGHT),
        ],
        Error::upstream_string,
    );
    let error = super::rejected_against(
        &catalog(),
        "INSERT INTO stamped(_PARTITIONTIME) VALUES(TIMESTAMP '2020-01-01')",
    );
    assert!(matches!(error, Error::Analysis { .. }), "{error:?}");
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
    assert_replies_against(
        &catalog,
        &[
            ("UPDATE t SET a = DEFAULT WHERE true", ACCEPTED_OUTRIGHT),
            (
                "MERGE t USING (SELECT 1 x) s ON true WHEN MATCHED THEN UPDATE SET a = DEFAULT",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "UPDATE t SET a = 1 WHERE true",
                "Cannot UPDATE value on non-writable column: a",
            ),
            (
                "UPDATE t SET a = NULL WHERE true",
                "Cannot UPDATE value on non-writable column: a",
            ),
            (
                "INSERT t(a) VALUES(DEFAULT)",
                "Cannot INSERT value on non-writable column: a",
            ),
            (
                "MERGE t USING (SELECT 1 x) s ON true WHEN MATCHED THEN UPDATE SET a = 1",
                "Cannot UPDATE value on non-writable column: a",
            ),
        ],
        super::message,
    );
}

fn partitioned_catalog() -> SimpleCatalog {
    SimpleCatalog::new().with_table(SimpleTable::new(
        "p",
        vec![
            Column::new("a", Type::Int64),
            Column::new("b", Type::String),
            Column::new(
                "arr",
                Type::Array(Type::Struct(vec![StructField::named("x", Type::Int64)].into()).into()),
            ),
            Column::pseudo("_PARTITIONTIME", Type::Timestamp),
            Column::pseudo("_PARTITIONDATE", Type::Date).with_writable(false),
        ],
    ))
}

#[test]
fn a_partitiondate_write_is_a_product_refusal() {
    assert_replies_against(
        &partitioned_catalog(),
        &[
            (
                "UPDATE p SET _PARTITIONDATE = DATE '2020-01-01' WHERE true",
                "Unsupported column in UPDATE statement.",
            ),
            (
                "UPDATE p SET _PARTITIONDATE = DEFAULT WHERE true",
                "Unsupported column in UPDATE statement.",
            ),
            (
                "INSERT p (_PARTITIONDATE, a) VALUES (DATE '2020-01-01', 1)",
                "Unsupported column '_PARTITIONDATE' in INSERT statement.",
            ),
            (
                "INSERT p (_PARTITIONDATE, a) VALUES (DEFAULT, 1)",
                "Unsupported column '_PARTITIONDATE' in INSERT statement.",
            ),
            (
                "INSERT p (_PARTITIONDATE, a) SELECT DATE '2020-01-01', 1",
                "Unsupported column '_PARTITIONDATE' in INSERT statement.",
            ),
            (
                "MERGE p t USING (SELECT 1 a) s ON t.a = s.a WHEN MATCHED THEN UPDATE SET _PARTITIONDATE = DATE '2020-01-01'",
                "Unsupported column in UPDATE statement.",
            ),
            (
                "MERGE p t USING (SELECT 1 a) s ON t.a = s.a WHEN NOT MATCHED THEN INSERT (_PARTITIONDATE, a) VALUES (DATE '2020-01-01', 1)",
                "Unsupported column '_PARTITIONDATE' in INSERT clause.",
            ),
            (
                "MERGE p t USING (SELECT 1 a) s ON t.a = s.a WHEN NOT MATCHED THEN INSERT (_PARTITIONDATE, a) VALUES (DATE '2020-01-01', 1) WHEN MATCHED THEN UPDATE SET _PARTITIONDATE = DATE '2020-01-01'",
                "Unsupported column in UPDATE statement.",
            ),
            (
                "MERGE p t USING (SELECT 1 a) s ON t.a = s.a WHEN MATCHED THEN UPDATE SET _PARTITIONDATE = DATE '2020-01-01' WHEN NOT MATCHED THEN INSERT (_PARTITIONDATE, a) VALUES (DATE '2020-01-01', 1)",
                "Unsupported column in UPDATE statement.",
            ),
            (
                "UPDATE p SET (DELETE arr WHERE x = 1), _PARTITIONDATE = DATE '2020-01-01' WHERE true",
                "Nested UPDATE not yet supported.",
            ),
            (
                "UPDATE p SET _PARTITIONDATE = DATE '2020-01-01', (DELETE arr WHERE x = 1) WHERE true",
                "Nested UPDATE not yet supported.",
            ),
            (
                "UPDATE p SET _PARTITIONDATE = nosuch WHERE true",
                "Unrecognized name: nosuch at [1:31]",
            ),
            (
                "UPDATE p SET _PARTITIONDATE = 1 WHERE true",
                "Value of type INT64 cannot be assigned to _PARTITIONDATE, which has type DATE at [1:31]",
            ),
            (
                "INSERT p (_PARTITIONDATE, a) VALUES (nosuch, 1)",
                "Unrecognized name: nosuch at [1:38]",
            ),
            (
                "INSERT p (_PARTITIONDATE, a) VALUES (1, 1)",
                "Value has type INT64 which cannot be inserted into column _PARTITIONDATE, which has type DATE at [1:38]",
            ),
            (
                "UPDATE p SET _PARTITIONDATE = DATE '2020-01-01' WHERE true ASSERT_ROWS_MODIFIED 1",
                "Unsupported UPDATE statement.",
            ),
            (
                "INSERT OR IGNORE p (_PARTITIONDATE, a) VALUES (DATE '2020-01-01', 1)",
                "Unsupported INSERT statement mode.",
            ),
        ],
        Error::bigquery_string,
    );
}

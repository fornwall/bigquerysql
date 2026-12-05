use super::{analyzed_against, assert_well_formed};
use bigquerysql::{Column, Error, SimpleCatalog, SimpleTable, Type, analyze};

fn catalog_with_a_non_writable_pseudo_column() -> SimpleCatalog {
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
}

fn refusal(sql: &str) -> String {
    analyze(sql, &catalog_with_a_non_writable_pseudo_column())
        .map(|_| String::new())
        .unwrap_err()
        .upstream_string()
}

#[test]
fn an_insert_column_list_naming_a_non_writable_column_is_refused_where_it_is_written() {
    assert_eq!(
        refusal("INSERT INTO stamped(a, _PARTITIONTIME) VALUES(1, TIMESTAMP '2020-01-01')"),
        "ERROR: Cannot INSERT value on non-writable column: _PARTITIONTIME [at 1:24]",
        "the port of `resolver_dml.cc`'s VerifyTableScanColumnIsWritable, reached from the INSERT \
         column list. BigQuery's own DML cannot be dry-run on bigquerytest-503519 (no billing \
         account), so this message is upstream's, ported with its position, not measured"
    );
}

#[test]
fn a_merge_insert_column_list_is_gated_by_the_same_rule() {
    assert_eq!(
        refusal(
            "MERGE stamped AS t USING source AS s ON t.a = s.a \
             WHEN NOT MATCHED THEN INSERT(a, _PARTITIONTIME) VALUES(1, TIMESTAMP '2020-01-01')"
        ),
        "ERROR: Cannot INSERT value on non-writable column: _PARTITIONTIME [at 1:83]",
        "upstream calls the same check from `ResolveMergeInsert`'s column list with the same \
         `\"INSERT\"` statement word, so the two spellings of an INSERT column list cannot \
         disagree"
    );
}

#[test]
fn a_writable_pseudo_column_is_still_insertable_and_an_omitted_one_is_never_expanded_into() {
    let catalog = SimpleCatalog::new().with_table(SimpleTable::new(
        "open",
        vec![
            Column::new("a", Type::Int64),
            Column::pseudo("_OPEN", Type::Int64),
        ],
    ));
    assert!(
        analyze("INSERT INTO open(a, _OPEN) VALUES(1, 2)", &catalog).is_ok(),
        "writability is a flag of its own and not a synonym for pseudo-ness: upstream gates on \
         IsWritableColumn(), which a pseudo column carries as true unless the catalog says \
         otherwise"
    );
    let dump = analyze("INSERT INTO open VALUES(1)", &catalog)
        .expect("an omitted column list expands to the writable non-pseudo columns")
        .statement()
        .debug_string();
    assert!(
        !dump.contains("_OPEN"),
        "an omitted column list never reaches a pseudo column, writable or not, so the gate \
         above is only ever asked about a column somebody wrote:\n{dump}"
    );
}

#[test]
fn the_refusal_is_an_analysis_error_and_not_an_unported_feature() {
    let error = analyze(
        "INSERT INTO stamped(_PARTITIONTIME) VALUES(TIMESTAMP '2020-01-01')",
        &catalog_with_a_non_writable_pseudo_column(),
    )
    .unwrap_err();
    assert!(
        matches!(error, Error::Analysis { .. }),
        "a gate GoogleSQL itself ships is an Analysis rejection; `Unsupported` is reserved for \
         valid GoogleSQL this crate has not ported: {error:?}"
    );
}

#[test]
fn an_omitted_insert_column_list_contains_only_writable_columns() {
    let sql = "INSERT INTO generated VALUES(1, 2)";
    let statement = analyze(sql, &catalog_with_a_non_writable_pseudo_column())
        .expect("the two values target the two writable columns")
        .into_statement();
    assert_well_formed(sql, &statement);
    let bigquerysql::resolved::Statement::Insert(insert) = statement else {
        panic!("INSERT resolves to InsertStmt")
    };
    assert_eq!(
        insert
            .insert_column_list
            .iter()
            .map(|column| &*column.name)
            .collect::<Vec<_>>(),
        ["a", "b"],
        "upstream's omitted-list expansion retains writable normal columns on both sides of a \
         non-writable normal column"
    );
}

#[test]
fn omitted_insert_column_lists_use_the_filtered_count() {
    assert_eq!(
        refusal("INSERT INTO generated VALUES(1, 2, 3)"),
        "ERROR: Inserted row has wrong column count; Has 3, expected 2 [at 1:29]",
        "the expected count belongs to the expanded writable list, not the target table's raw \
         normal-column count"
    );

    let sql = "MERGE generated t USING source_pair s ON false \
               WHEN NOT MATCHED THEN INSERT ROW";
    let statement = analyze(sql, &catalog_with_a_non_writable_pseudo_column())
        .expect("INSERT ROW has one source column for each writable target column")
        .into_statement();
    assert_well_formed(sql, &statement);
    let bigquerysql::resolved::Statement::Merge(merge) = statement else {
        panic!("MERGE resolves to MergeStmt")
    };
    let [insert] = &merge.when_clause_list[..] else {
        panic!("MERGE has one INSERT action")
    };
    assert_eq!(
        insert
            .insert_column_list
            .iter()
            .map(|column| &*column.name)
            .collect::<Vec<_>>(),
        ["a", "b"],
        "MERGE's omitted list is the same writable expansion as INSERT's"
    );
    assert_eq!(
        insert
            .insert_row
            .as_ref()
            .expect("INSERT ROW resolves its source row")
            .value_list
            .len(),
        2,
        "INSERT ROW compares the source count with the filtered target count"
    );
}

#[test]
fn an_implicit_insert_into_an_all_non_writable_table_is_refused_before_the_row() {
    for (sql, expected) in [
        (
            "INSERT INTO locked VALUES(1)",
            "ERROR: No writable column in target table [at 1:1]",
        ),
        (
            "MERGE locked t USING source s ON false WHEN NOT MATCHED THEN INSERT VALUES(1)",
            "ERROR: No writable column in target table [at 1:62]",
        ),
    ] {
        assert_eq!(
            refusal(sql),
            expected,
            "upstream rejects an empty writable expansion before resolving or counting its row: \
             {sql}"
        );
    }
}

#[test]
fn a_catalog_non_writable_update_target_is_rejected_before_its_value() {
    assert_eq!(
        refusal("UPDATE stamped SET _PARTITIONTIME = nosuch WHERE true"),
        "ERROR: Cannot UPDATE value on non-writable column: _PARTITIONTIME [at 1:20]",
        "upstream VerifyUpdateTargetIsWritable checks the catalog flag before resolving the RHS; \
         this custom catalog intentionally marks _PARTITIONTIME non-writable, unlike BigQuery"
    );
}

#[test]
fn a_catalog_column_can_allow_only_updates_to_default() {
    let catalog = SimpleCatalog::new().with_table(SimpleTable::new(
        "t",
        vec![
            Column::new("a", Type::Int64)
                .with_writable(false)
                .with_update_unwritable_to_default(true),
        ],
    ));
    for sql in [
        "UPDATE t SET a = DEFAULT WHERE true",
        "MERGE t USING (SELECT 1 x) s ON true WHEN MATCHED THEN UPDATE SET a = DEFAULT",
    ] {
        analyzed_against(&catalog, sql);
    }
    for sql in [
        "UPDATE t SET a = 1 WHERE true",
        "UPDATE t SET a = NULL WHERE true",
        "INSERT t(a) VALUES(DEFAULT)",
        "MERGE t USING (SELECT 1 x) s ON true WHEN MATCHED THEN UPDATE SET a = 1",
    ] {
        assert!(
            analyze(sql, &catalog)
                .unwrap_err()
                .message()
                .contains("non-writable column: a"),
            "sample_catalog_impl.cc's readonly_settable_to_default applies only to UPDATE DEFAULT: {sql}",
        );
    }
}

fn partitioned_catalog() -> SimpleCatalog {
    SimpleCatalog::new().with_table(SimpleTable::new(
        "p",
        vec![
            Column::new("a", Type::Int64),
            Column::new("b", Type::String),
            Column::new(
                "arr",
                Type::Array(
                    Type::Struct(
                        vec![bigquerysql::types::StructField {
                            name: Some("x".into()),
                            ty: Type::Int64,
                        }]
                        .into(),
                    )
                    .into(),
                ),
            ),
            Column::pseudo("_PARTITIONTIME", Type::Timestamp),
            Column::pseudo("_PARTITIONDATE", Type::Date).with_writable(false),
        ],
    ))
}

#[test]
fn partition_date_writes_reach_the_measured_product_rejection() {
    for (sql, expected) in [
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
    ] {
        let error = analyze(sql, &partitioned_catalog()).unwrap_err();
        assert_eq!(
            error.message(),
            expected,
            "{sql}; dry runs and real executions on smallquery-billing, 2026-09-15"
        );
        assert_eq!(error.position(), None, "{sql}");
    }
}

#[test]
fn partition_date_write_rejections_follow_resolver_errors_and_dml_surface_rules() {
    for (sql, expected) in [
        (
            "UPDATE p SET _PARTITIONDATE = nosuch WHERE true",
            "ERROR: Unrecognized name: nosuch [at 1:31]",
        ),
        (
            "UPDATE p SET _PARTITIONDATE = 1 WHERE true",
            "ERROR: Value of type INT64 cannot be assigned to _PARTITIONDATE, which has type DATE [at 1:31]",
        ),
        (
            "INSERT p (_PARTITIONDATE, a) VALUES (nosuch, 1)",
            "ERROR: Unrecognized name: nosuch [at 1:38]",
        ),
        (
            "INSERT p (_PARTITIONDATE, a) VALUES (1, 1)",
            "ERROR: Value has type INT64 which cannot be inserted into column _PARTITIONDATE, which has type DATE [at 1:38]",
        ),
        (
            "UPDATE p SET _PARTITIONDATE = DATE '2020-01-01' WHERE true ASSERT_ROWS_MODIFIED 1",
            "ERROR: Unsupported UPDATE statement.",
        ),
        (
            "INSERT OR IGNORE p (_PARTITIONDATE, a) VALUES (DATE '2020-01-01', 1)",
            "ERROR: Unsupported INSERT statement mode.",
        ),
    ] {
        assert_eq!(
            analyze(sql, &partitioned_catalog())
                .unwrap_err()
                .upstream_string(),
            expected,
            "{sql}; measured on smallquery-billing, 2026-09-15; unpositioned replies also executed"
        );
    }
}

#[test]
fn merge_checks_partition_date_updates_before_inserts_in_either_clause_order() {
    for clauses in [
        "WHEN NOT MATCHED THEN INSERT (_PARTITIONDATE, a) VALUES (DATE '2020-01-01', 1) WHEN MATCHED THEN UPDATE SET _PARTITIONDATE = DATE '2020-01-01'",
        "WHEN MATCHED THEN UPDATE SET _PARTITIONDATE = DATE '2020-01-01' WHEN NOT MATCHED THEN INSERT (_PARTITIONDATE, a) VALUES (DATE '2020-01-01', 1)",
    ] {
        let sql = format!("MERGE p t USING (SELECT 1 a) s ON t.a = s.a {clauses}");
        let error = analyze(&sql, &partitioned_catalog()).unwrap_err();
        assert_eq!(
            error.message(),
            "Unsupported column in UPDATE statement.",
            "both clause orders measured on smallquery-billing, 2026-09-15"
        );
        assert_eq!(error.position(), None);
    }
}

#[test]
fn nested_dml_rejection_precedes_partition_date_writes_in_either_item_order() {
    for items in [
        "(DELETE arr WHERE x = 1), _PARTITIONDATE = DATE '2020-01-01'",
        "_PARTITIONDATE = DATE '2020-01-01', (DELETE arr WHERE x = 1)",
    ] {
        let sql = format!("UPDATE p SET {items} WHERE true");
        let error = analyze(&sql, &partitioned_catalog()).unwrap_err();
        assert_eq!(
            error.message(),
            "Nested UPDATE not yet supported.",
            "both item orders measured by dry run and execution on smallquery-billing, 2026-09-15",
        );
        assert_eq!(error.position(), None);
    }
}

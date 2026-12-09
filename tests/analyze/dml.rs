use super::{
    ACCEPTED, analyzed, analyzed_against, assert_outcomes, assert_outcomes_against,
    assert_product_restrictions, assert_resolves, assert_unsupported, catalog, rejected, resolved,
};
use bigquerysql::ErrorKind;
use bigquerysql::dialect::ErrorExt as _;
use bigquerysql::{AnalysisKind, Column, SimpleCatalog, SimpleTable, Type, resolved as r};

#[test]
fn an_insert_without_a_column_list_writes_every_column() {
    assert_eq!(
        resolved("INSERT INTO KeyValue VALUES (1, 'a')"),
        resolved("INSERT INTO KeyValue (Key, Value) VALUES (1, 'a')"),
    );
}

#[test]
fn update_resolves_a_struct_field_path_into_a_chain_of_get_struct_field_nodes() {
    assert_eq!(
        resolved("UPDATE deep SET st.a = 1 WHERE true").trim_end(),
        "\
UpdateStmt
  column_access_list: READ_WRITE
  where_expr: Literal(Bool(true)) [BOOL]
  UpdateItem
    target: GetStructField(ColumnRef(deep.st#2) [STRUCT<a INT64, b STRUCT<c INT64, d STRING>>], 0) \
         [INT64]
    set_value: Literal(Int64(1)) [INT64]
  table_scan:
    TableScan(deep) [deep.st#2] column_index_list=[1]",
    );
}

#[test]
fn update_generalized_fields_are_rejected_before_the_base_and_value_resolve() {
    for sql in [
        "UPDATE protos SET p.(pkg.ext) = 'x' WHERE true",
        "UPDATE deep SET missing.(pkg.field) = unknown_rhs WHERE TRUE",
        "UPDATE deep SET missing[OFFSET(0)].(pkg.field) = 1 WHERE TRUE",
        "UPDATE deep SET (UPDATE missing.(pkg.field) SET x = unknown_rhs WHERE TRUE) WHERE TRUE",
        "UPDATE deep SET (UPDATE missing[0].(pkg.field) SET x = 1 WHERE TRUE) WHERE TRUE",
        "MERGE deep T USING (SELECT 1 AS x) S ON TRUE WHEN MATCHED THEN UPDATE SET missing.(pkg.field) = unknown_rhs",
    ] {
        let error = rejected(sql);
        assert_eq!(
            error.kind(),
            ErrorKind::Analysis(AnalysisKind::FeatureNotEnabled),
            "{sql}"
        );
        assert_eq!(
            error.message(),
            "UPDATE ... SET does not support generalized field access",
            "{sql}"
        );
        let start = sql.find("pkg.").unwrap();
        let end = start + sql[start..].find(')').unwrap();
        assert_eq!(error.span().unwrap().start, start, "{sql}");
        assert_eq!(error.span().unwrap().end, end, "{sql}");
    }
}

#[test]
fn generalized_update_fields_preserve_prior_statement_errors() {
    assert_outcomes(&[
        (
            "UPDATE deep SET missing.(field) = 1 WHERE unknown_where",
            "Unrecognized name: unknown_where at [1:43]",
        ),
        (
            "UPDATE deep SET missing.(field) = 1",
            "UPDATE must have a WHERE clause at [1:1]",
        ),
        (
            "UPDATE deep SET missing_first = 1, missing.(field) = 1 WHERE TRUE",
            "Unrecognized name: missing_first at [1:17]",
        ),
        (
            "UPDATE deep SET (UPDATE missing.(field)[0] SET x = 1 WHERE TRUE) WHERE TRUE",
            "The target of a nested DML statement cannot reference an array element at [1:41]",
        ),
        (
            "UPDATE no_table SET missing.(field) = unknown_rhs WHERE TRUE",
            "Table not found: no_table at [1:8]",
        ),
    ]);
}

#[test]
fn a_field_path_target_implies_a_read_of_the_column_it_is_rooted_at() {
    let access = |sql: &str| {
        let r::Statement::Update(update) = analyzed(sql) else {
            panic!("an UPDATE resolves into an UpdateStmt");
        };
        update.column_access_list
    };
    assert_eq!(
        access("UPDATE deep SET st = STRUCT(1, STRUCT(2, 'x')) WHERE true"),
        [r::ObjectAccess::Write],
    );
    assert_eq!(
        access("UPDATE deep SET st.a = 1 WHERE true"),
        [r::ObjectAccess::ReadWrite],
    );
}

#[test]
fn update_set_refuses_a_subscripted_or_json_field_target() {
    assert_outcomes(&[
        (
            "UPDATE deep SET sarr[0].e = 1 WHERE true",
            "UPDATE ... SET does not support array modification with [] at [1:22]",
        ),
        (
            "UPDATE deep SET sarr[OFFSET(0)] = STRUCT(1) WHERE true",
            "UPDATE ... SET does not support array modification with [] at [1:22]",
        ),
        (
            "UPDATE nested SET arr[0] = 1 WHERE true",
            "UPDATE ... SET does not support array modification with [] at [1:23]",
        ),
        (
            "UPDATE deep SET j.a = 1 WHERE true",
            "UPDATE ... SET does not support modifying a JSON field at [1:17]",
        ),
        (
            "UPDATE deep SET j['a'] = 1 WHERE true",
            "UPDATE ... SET does not support value modification with [] for type JSON at [1:19]",
        ),
        (
            "UPDATE deep SET n[0] = 1 WHERE true",
            "UPDATE ... SET does not support value modification with [] for type INT64 at [1:19]",
        ),
        (
            "UPDATE deep SET cs.a = 1 WHERE true",
            "Constant cs cannot be used as a column to update at [1:17]",
        ),
    ]);
    assert_eq!(
        rejected("UPDATE deep SET sarr[0].e = 1 WHERE true").kind(),
        ErrorKind::Analysis(AnalysisKind::FeatureNotEnabled),
    );
    assert_eq!(
        rejected("UPDATE deep SET n[0] = 1 WHERE true").kind(),
        ErrorKind::Analysis(AnalysisKind::InvalidClause),
    );
}

#[test]
fn update_set_on_a_whole_row_alias_is_refused() {
    assert_outcomes(&[
        (
            "UPDATE KeyValue T SET T = STRUCT(1, 'x') WHERE true",
            "UPDATE ... SET does not support updating the entire row at [1:23]",
        ),
        (
            "UPDATE KeyValue SET KeyValue = STRUCT(1, 'x') WHERE true",
            "UPDATE ... SET does not support updating the entire row at [1:21]",
        ),
    ]);
}

#[test]
fn overlapping_update_items_are_refused_within_one_clause() {
    let overlapping = [
        (
            "UPDATE deep SET st.a = 1, st.a = 2 WHERE true",
            "Update item st.a assigned more than once at [1:27]",
        ),
        (
            "UPDATE deep SET st = STRUCT(1, STRUCT(2, 'x')), st.a = 2 WHERE true",
            "Update item st.a overlaps with st at [1:49]",
        ),
        (
            "UPDATE deep SET st.b.c = 1, st.b = STRUCT(2, 'x') WHERE true",
            "Update item st.b overlaps with st.b.c at [1:29]",
        ),
    ];
    assert_outcomes(&overlapping);
    for (sql, _) in overlapping {
        assert_eq!(
            rejected(sql).kind(),
            ErrorKind::Analysis(AnalysisKind::DuplicateName),
            "for `{sql}`"
        );
    }
    assert_resolves(&[
        "UPDATE deep SET st.a = 1, st.b.c = 2 WHERE true",
        "UPDATE deep SET st.b.c = 1, st.b.d = 'x' WHERE true",
        "UPDATE deep SET st.a = 1, n = 2 WHERE true",
        "MERGE deep T USING KeyValue S ON T.n = S.Key \
         WHEN MATCHED AND S.Key = 1 THEN UPDATE SET T.st.a = 1 \
         WHEN MATCHED THEN UPDATE SET T.st.a = 2",
        "MERGE deep T USING KeyValue S ON T.n = S.Key \
         WHEN MATCHED THEN UPDATE SET T.st.a = 1 \
         WHEN NOT MATCHED BY SOURCE THEN UPDATE SET T.st.b.c = 2",
    ]);
}

#[test]
fn merge_resolves_all_three_action_types() {
    let r::Statement::Merge(merge) = analyzed(
        "MERGE KeyValue T USING KeyValue S ON T.Key = S.Key \
         WHEN MATCHED THEN UPDATE SET Value = S.Value \
         WHEN NOT MATCHED THEN INSERT (Key, Value) VALUES (S.Key, S.Value) \
         WHEN NOT MATCHED BY SOURCE AND T.Key > 0 THEN DELETE",
    ) else {
        panic!("MERGE resolves to MergeStmt");
    };
    assert_eq!(
        merge.column_access_list,
        [r::ObjectAccess::ReadWrite, r::ObjectAccess::Write]
    );
    let [update, insert, delete] = &merge.when_clause_list[..] else {
        panic!("three WHEN clauses");
    };
    assert_eq!(update.match_type, r::MergeMatchType::Matched);
    assert_eq!(update.action_type, r::MergeActionType::Update);
    assert_eq!(update.update_item_list.len(), 1);
    assert_eq!(insert.match_type, r::MergeMatchType::NotMatchedByTarget);
    assert_eq!(insert.action_type, r::MergeActionType::Insert);
    assert_eq!(insert.insert_column_list.len(), 2);
    assert_eq!(delete.match_type, r::MergeMatchType::NotMatchedBySource);
    assert_eq!(delete.action_type, r::MergeActionType::Delete);
    assert!(delete.match_expr.is_some());
}

#[test]
fn merge_insert_row_matches_the_explicit_form() {
    let explicit = resolved(
        "MERGE KeyValue T USING KeyValue S ON T.Key = S.Key \
         WHEN NOT MATCHED THEN INSERT (Key, Value) VALUES (S.Key, S.Value)",
    );
    assert_eq!(
        resolved(
            "MERGE KeyValue T USING KeyValue S ON T.Key = S.Key \
             WHEN NOT MATCHED THEN INSERT ROW"
        ),
        explicit,
    );
    assert_eq!(
        explicit.trim_end(),
        "\
MergeStmt
  column_access_list: READ_WRITE, WRITE
  merge_expr: $equal(ColumnRef(KeyValue.Key#1) [INT64], ColumnRef(KeyValue.Key#3) [INT64]) [BOOL]
  table_scan:
    TableScan(KeyValue AS T) [KeyValue.Key#1, KeyValue.Value#2] column_index_list=[0, 1]
  from_scan:
    TableScan(KeyValue AS S) [KeyValue.Key#3, KeyValue.Value#4] column_index_list=[0, 1]
  MergeWhen NOT_MATCHED_BY_TARGET INSERT
    insert_column_list: KeyValue.Key#1, KeyValue.Value#2
    value: ColumnRef(KeyValue.Key#3) [INT64]
    value: ColumnRef(KeyValue.Value#4) [STRING]",
    );
}

#[test]
fn merge_rejects_actions_in_the_wrong_match_clause() {
    assert_outcomes(&[
        (
            "MERGE KeyValue T USING KeyValue S ON T.Key = S.Key \
             WHEN MATCHED THEN INSERT (Key) VALUES (S.Key)",
            "INSERT is only allowed for NOT MATCHED BY TARGET clause at [1:70]",
        ),
        (
            "MERGE KeyValue T USING KeyValue S ON T.Key = S.Key \
             WHEN NOT MATCHED THEN UPDATE SET Value = S.Value",
            "UPDATE is not allowed for NOT MATCHED BY TARGET clause at [1:74]",
        ),
        (
            "MERGE KeyValue T USING KeyValue S ON T.Key = S.Key \
             WHEN NOT MATCHED THEN DELETE",
            "DELETE is not allowed for NOT MATCHED BY TARGET clause at [1:74]",
        ),
    ]);
}

#[test]
fn merge_when_scopes_hide_the_absent_side() {
    assert_outcomes(&[
        (
            "MERGE KeyValue T USING KeyValue S ON T.Key = S.Key \
             WHEN NOT MATCHED BY SOURCE AND S.Key > 0 THEN DELETE",
            "Unrecognized name: S at [1:83]",
        ),
        (
            "MERGE KeyValue T USING KeyValue S ON T.Key = S.Key \
             WHEN NOT MATCHED AND T.Key > 0 THEN INSERT ROW",
            "Unrecognized name: T at [1:73]",
        ),
    ]);
}

fn merge_catalog() -> SimpleCatalog {
    SimpleCatalog::new().with_table(SimpleTable::new("m", vec![Column::new("a", Type::Int64)]))
}

#[test]
fn a_correlated_subquery_in_a_merge_clause_is_refused_after_resolution() {
    assert_outcomes_against(
        &merge_catalog(),
        &[
            (
                "MERGE m t USING (SELECT 1 a) s ON t.a=s.a WHEN MATCHED AND (SELECT t.a)>0 THEN UPDATE SET a=s.a",
                "Correlated Subquery is unsupported in WHEN clause.",
            ),
            (
                "MERGE m t USING (SELECT 1 a) s ON t.a=s.a WHEN MATCHED THEN UPDATE SET a=(SELECT s.a)",
                "Correlated Subquery is unsupported in UPDATE clause.",
            ),
            (
                "MERGE m t USING (SELECT 1 a) s ON t.a=s.a WHEN NOT MATCHED THEN INSERT(a) VALUES ((SELECT s.a))",
                "Correlated Subquery is unsupported in INSERT clause.",
            ),
            (
                "MERGE m t USING (SELECT 1 a) s ON t.a=s.a WHEN NOT MATCHED BY SOURCE THEN UPDATE SET a=(SELECT t.a)",
                "Correlated Subquery is unsupported in UPDATE clause.",
            ),
            (
                "MERGE m t USING (SELECT 1 a) s ON t.a=s.a WHEN MATCHED THEN UPDATE SET a=(SELECT (SELECT x) FROM UNNEST([1]) x)",
                "Correlated Subquery is unsupported in UPDATE clause.",
            ),
            (
                "MERGE m t USING (SELECT 1 a) s ON t.a=s.a WHEN MATCHED THEN UPDATE SET a=WITH(x AS 1, (SELECT x))",
                "Correlated Subquery is unsupported in UPDATE clause.",
            ),
            (
                "MERGE m t USING (SELECT 1 a) s ON t.a=s.a WHEN MATCHED THEN UPDATE SET a=ARRAY_LENGTH(ARRAY(SELECT x FROM UNNEST([1]) x WHERE x=s.a))",
                "Correlated Subquery is unsupported in UPDATE clause.",
            ),
            (
                "MERGE m t USING (SELECT 1 a) s ON t.a=s.a WHEN MATCHED AND false AND EXISTS(SELECT 1 FROM UNNEST([1]) x WHERE t.a=1) THEN UPDATE SET a=s.a",
                "Correlated Subquery is unsupported in WHEN clause.",
            ),
            (
                "MERGE m t USING (SELECT 1 a) s ON t.a=s.a WHEN MATCHED THEN UPDATE SET a=(SELECT MAX(x) FROM UNNEST([1]) x)",
                ACCEPTED,
            ),
            (
                "MERGE m t USING (SELECT 1 a) s ON t.a=s.a WHEN MATCHED AND EXISTS(SELECT 1) THEN UPDATE SET a=s.a",
                ACCEPTED,
            ),
            (
                "MERGE m t USING (SELECT 1 a) s ON t.a=s.a WHEN NOT MATCHED THEN INSERT(a) VALUES ((SELECT 1))",
                ACCEPTED,
            ),
        ],
    );
}

#[test]
fn the_first_merge_clause_with_a_correlated_subquery_is_reported() {
    assert_outcomes_against(
        &merge_catalog(),
        &[
            (
                "MERGE m t USING (SELECT 1 a) s ON t.a=s.a WHEN NOT MATCHED THEN INSERT(a) VALUES ((SELECT s.a)) WHEN MATCHED THEN UPDATE SET a=(SELECT s.a)",
                "Correlated Subquery is unsupported in INSERT clause.",
            ),
            (
                "MERGE m t USING (SELECT 1 a) s ON t.a=s.a WHEN MATCHED THEN UPDATE SET a=(SELECT s.a) WHEN NOT MATCHED THEN INSERT(a) VALUES ((SELECT s.a))",
                "Correlated Subquery is unsupported in UPDATE clause.",
            ),
            (
                "MERGE m t USING (SELECT 1 a) s ON t.a=s.a WHEN MATCHED THEN UPDATE SET a=(SELECT s.a) WHEN MATCHED AND EXISTS(SELECT 1 FROM UNNEST([1]) x WHERE s.a>0) THEN DELETE",
                "Correlated Subquery is unsupported in UPDATE clause.",
            ),
            (
                "MERGE m t USING (SELECT 1 a) s ON t.a=s.a WHEN MATCHED AND EXISTS(SELECT 1 FROM UNNEST([1]) x WHERE s.a>0) THEN UPDATE SET a=(SELECT s.a)",
                "Correlated Subquery is unsupported in WHEN clause.",
            ),
            (
                "MERGE m t USING (SELECT 1 a) s ON t.a=s.a AND EXISTS(SELECT 1) WHEN MATCHED THEN UPDATE SET a=(SELECT s.a)",
                "Correlated Subquery is unsupported in UPDATE clause.",
            ),
            (
                "MERGE m t USING (SELECT 1 a) s ON t.a=s.a WHEN MATCHED THEN UPDATE SET a=(SELECT s.a) WHEN NOT MATCHED THEN INSERT(no_such_column) VALUES (1)",
                "Column no_such_column is not present in target table  at [1:116]",
            ),
        ],
    );
}

#[test]
fn insert_modes_and_assert_rows_modified_are_product_restrictions() {
    assert_product_restrictions(&[
        (
            "INSERT IGNORE INTO KeyValue (Key) VALUES (1)",
            "Unsupported INSERT statement mode.",
        ),
        (
            "INSERT OR IGNORE INTO KeyValue (Key) VALUES (1)",
            "Unsupported INSERT statement mode.",
        ),
        (
            "INSERT REPLACE INTO KeyValue (Key) VALUES (1)",
            "Unsupported INSERT statement mode.",
        ),
        (
            "INSERT OR REPLACE INTO KeyValue (Key) VALUES (1)",
            "Unsupported INSERT statement mode.",
        ),
        (
            "INSERT UPDATE INTO KeyValue (Key) VALUES (1)",
            "Unsupported INSERT statement mode.",
        ),
        (
            "INSERT OR UPDATE INTO KeyValue (Key) VALUES (1)",
            "Unsupported INSERT statement mode.",
        ),
        (
            "INSERT OR REPLACE INTO KeyValue (Key) VALUES (1) ASSERT_ROWS_MODIFIED 1",
            "Unsupported INSERT statement mode.",
        ),
        (
            "INSERT INTO KeyValue (Key) VALUES (1) ASSERT_ROWS_MODIFIED 1",
            "Unsupported INSERT statement.",
        ),
        (
            "insert into KeyValue (Key, Value) values (1,'a') assert_rows_modified 1",
            "Unsupported INSERT statement.",
        ),
        (
            "DELETE FROM KeyValue WHERE true ASSERT_ROWS_MODIFIED 1",
            "Unsupported DELETE statement.",
        ),
        (
            "UPDATE KeyValue SET Value = 'a' WHERE true ASSERT_ROWS_MODIFIED 1",
            "Unsupported UPDATE statement.",
        ),
    ]);
}

#[test]
fn a_version_clause_resolves_to_nothing() {
    for clause in ["AT (5)", "AT ('not a timestamp')", "AT (nosuch)"] {
        assert_eq!(
            resolved(&format!(
                "INSERT INTO KeyValue {clause} (Key, Value) VALUES (1, 'a')"
            )),
            resolved("INSERT INTO KeyValue (Key, Value) VALUES (1, 'a')"),
        );
    }
    assert_eq!(
        resolved("DELETE FROM KeyValue WITH TIMESTAMP WHERE Key = 1"),
        resolved("DELETE FROM KeyValue WHERE Key = 1"),
    );
    assert_eq!(
        resolved("UPDATE KeyValue AT (CURRENT_TIMESTAMP()) SET Value = 'a' WHERE Key = 1"),
        resolved("UPDATE KeyValue SET Value = 'a' WHERE Key = 1"),
    );
}

#[test]
fn dml_statement_shapes_are_checked() {
    assert_outcomes(&[
        (
            "INSERT INTO KeyValue (Key, Value) VALUES (1)",
            "Inserted row has wrong column count; Has 1, expected 2 at [1:42]",
        ),
        (
            "INSERT INTO KeyValue (Key, Value) SELECT Key FROM KeyValue",
            "Inserted row has wrong column count; Has 1, expected 2 at [1:35]",
        ),
        (
            "INSERT INTO KeyValue (Key, key) VALUES (1, 2)",
            "INSERT has columns with duplicate name: key at [1:28]",
        ),
        (
            "INSERT INTO KeyValue (Nonesuch) VALUES (1)",
            "Column Nonesuch is not present in table KeyValue at [1:23]",
        ),
        (
            "INSERT INTO KeyValue (Key) VALUES ('abc')",
            "Value has type STRING which cannot be inserted into column Key, which has \
             type INT64 at [1:36]",
        ),
        (
            "INSERT INTO KeyValue (Key) SELECT 'a'",
            "Query column 1 has type STRING which cannot be inserted into column Key, \
             which has type INT64 at [1:28]",
        ),
        (
            "INSERT INTO KeyValue (Key) VALUES (Key)",
            "Unrecognized name: Key at [1:36]",
        ),
        (
            "INSERT INTO NoColumns SELECT 1",
            "No writable column in target table at [1:1]",
        ),
        (
            "DELETE FROM KeyValue",
            "DELETE must have a WHERE clause at [1:1]",
        ),
        (
            "UPDATE KeyValue SET Value = 'a'",
            "UPDATE must have a WHERE clause at [1:1]",
        ),
        (
            "DELETE FROM KeyValue WHERE 1",
            "WHERE clause should return type BOOL, but returns INT64 at [1:28]",
        ),
        (
            "UPDATE KeyValue SET Nonesuch = 1 WHERE true",
            "Unrecognized name: Nonesuch at [1:21]",
        ),
        (
            "UPDATE KeyValue SET Value = 'a', Value = 'b' WHERE true",
            "Update item Value assigned more than once at [1:34]",
        ),
        (
            "UPDATE KeyValue SET Value = Key WHERE true",
            "Value of type INT64 cannot be assigned to Value, which has type STRING at [1:29]",
        ),
        (
            "UPDATE KeyValue SET Value='a' FROM KeyValue WHERE true",
            "Alias KeyValue in the FROM clause was already defined as the UPDATE target at [1:31]",
        ),
        (
            "DELETE FROM KeyValue WITH OFFSET WHERE true",
            "Non-nested DELETE statement does not support WITH OFFSET at [1:22]",
        ),
        (
            "UPDATE KeyValue WITH OFFSET SET Value = 'a' WHERE true",
            "Non-nested UPDATE statement does not support WITH OFFSET at [1:17]",
        ),
        (
            "INSERT INTO KeyValue.a[0] VALUES (1)",
            "Non-nested INSERT statement requires a table name at [1:24]",
        ),
        (
            "DELETE FROM KeyValue.a[0] WHERE true",
            "Non-nested DELETE statement requires a table name at [1:24]",
        ),
        (
            "INSERT INTO KeyValue (Key) VALUES (1) ON CONFLICT DO NOTHING",
            "ON CONFLICT is not supported at [1:39]",
        ),
        (
            "DELETE FROM KeyValue WHERE true THEN RETURN *",
            "THEN RETURN is not supported at [1:33]",
        ),
        (
            "INSERT INTO KeyValue (Key) VALUES (1) THEN RETURN *",
            "THEN RETURN is not supported at [1:39]",
        ),
        (
            "UPDATE KeyValue SET Value = 'a' WHERE true THEN RETURN *",
            "THEN RETURN is not supported at [1:44]",
        ),
        (
            "DELETE FROM KeyValue WHERE true THEN RETURN WITH ACTION *",
            "THEN RETURN is not supported at [1:33]",
        ),
    ]);
    assert_outcomes(&[
        (
            "INSERT INTO KeyValue (Key) VALUES (1) ON CONFLICT DO NOTHING",
            "ON CONFLICT is not supported at [1:39]",
        ),
        (
            "DELETE FROM KeyValue WHERE true THEN RETURN *",
            "THEN RETURN is not supported at [1:33]",
        ),
        (
            "INSERT INTO KeyValue (Key) VALUES (1) THEN RETURN *",
            "THEN RETURN is not supported at [1:39]",
        ),
        (
            "UPDATE KeyValue SET Value = 'a' WHERE true THEN RETURN *",
            "THEN RETURN is not supported at [1:44]",
        ),
    ]);
}

#[test]
fn an_explicitly_cast_string_is_not_a_literal_in_a_dml_value() {
    assert_outcomes(&[
        (
            "INSERT INTO dated (d) VALUES (CAST('2020-01-01' AS STRING))",
            "Value has type STRING which cannot be inserted into column d, which has type \
             DATE at [1:31]",
        ),
        (
            "UPDATE dated SET d = CAST('2020-01-01' AS STRING) WHERE true",
            "Value of type STRING cannot be assigned to d, which has type DATE at [1:22]",
        ),
    ]);
    assert_outcomes(&[(
        "INSERT INTO dated (d) VALUES (CAST(NULL AS STRING))",
        "Value has type STRING which cannot be inserted into column d, which has type DATE at \
             [1:31]",
    )]);
}

#[test]
fn an_anonymous_struct_is_inserted_into_a_named_column() {
    assert_resolves(&[
        "INSERT INTO nested (st) VALUES (STRUCT(1, 'a'))",
        "INSERT INTO nested (st) VALUES (STRUCT(1 AS A, 'a' AS B))",
        "UPDATE nested SET st = STRUCT(1, 'a') WHERE true",
        "SELECT ARRAY<STRUCT<x INT64>>[STRUCT(1)]",
        "SELECT ARRAY<STRUCT<x INT64, y STRING>>[STRUCT(1, 'a')]",
        "SELECT ARRAY<STRUCT<x INT64>>[STRUCT(1 AS X)]",
        "SELECT ARRAY<STRUCT<x INT64, y STRING>>[STRUCT(1 AS y, 'a' AS x)]",
        "SELECT STRUCT<a ARRAY<STRUCT<x INT64>>>([STRUCT(1)])",
        "SELECT ARRAY<STRUCT<x STRUCT<a INT64>>>[STRUCT(STRUCT(1))]",
        "SELECT ARRAY<STRUCT<x STRUCT<a INT64>>>[STRUCT(STRUCT(1 AS b))]",
        "SELECT STRUCT<p STRUCT<q STRUCT<r INT64>>>(STRUCT(STRUCT(1)))",
        "SELECT ARRAY<STRUCT<x ARRAY<STRUCT<a INT64>>>>[STRUCT([STRUCT(1)])]",
    ]);
    assert_outcomes(&[
        (
            "INSERT INTO nested (st) VALUES (STRUCT('a', 1))",
            "Value has type STRUCT<STRING, INT64> which cannot be inserted into column st, which \
             has type STRUCT<a INT64, b STRING> at [1:33]",
        ),
        (
            "SELECT ARRAY<STRUCT<x INT64>>[STRUCT('a')]",
            "Array element type STRUCT<STRING> does not coerce to STRUCT<x INT64> at [1:31]",
        ),
    ]);
}

#[test]
fn an_untyped_literal_output_column_escapes_the_assignment_rule() {
    assert_resolves(&[
        "INSERT INTO KeyValue (Value) SELECT NULL",
        "CREATE TABLE tt (a INT64) AS SELECT NULL AS a",
        "CREATE TABLE tt (a ARRAY<INT64>) AS SELECT [] AS a",
    ]);
    assert_unsupported(&[
        "CREATE TABLE tt (a STRING) AS SELECT [] AS a",
        "CREATE TABLE tt (a INT64) AS SELECT [] AS a",
    ]);
    assert_outcomes(&[
        (
            "CREATE TABLE tt (a STRING) AS SELECT 1 AS a",
            "Column 'a' has type STRING which cannot be coerced from query output type \
             INT64 at [1:18]",
        ),
        (
            "INSERT INTO KeyValue (Value) SELECT 1",
            "Query column 1 has type INT64 which cannot be inserted into column Value, \
             which has type STRING at [1:30]",
        ),
    ]);
    // An untyped literal the assignment rule waves through still reaches the declared type
    // through the cast wrapper; BigQuery accepts all three.
    for sql in [
        "CREATE TABLE tt (a ARRAY<INT64>) AS SELECT NULL AS a",
        "CREATE TABLE tt (a STRUCT<x INT64>) AS SELECT NULL AS a",
        "CREATE TABLE tt (a ARRAY<STRING>) AS SELECT [] AS a",
    ] {
        assert!(resolved(sql).contains("$create_as_cast"), "for `{sql}`");
    }
    // Only a literal written as the output column itself escapes the rule.
    assert_outcomes(&[
        (
            "CREATE TABLE tt (a STRING) AS SELECT NULL AS a LIMIT 1",
            "Column 'a' has type STRING which cannot be coerced from query output type \
             INT64 at [1:18]",
        ),
        (
            "CREATE TABLE tt (a STRING) AS SELECT a FROM (SELECT NULL AS a)",
            "Column 'a' has type STRING which cannot be coerced from query output type \
             INT64 at [1:18]",
        ),
        (
            "CREATE TABLE tt (a STRING) AS WITH q AS (SELECT NULL AS a) SELECT a FROM q",
            "Column 'a' has type STRING which cannot be coerced from query output type \
             INT64 at [1:18]",
        ),
        (
            "CREATE TABLE tt (a STRING) AS SELECT CAST(NULL AS INT64) AS a",
            "Column 'a' has type STRING which cannot be coerced from query output type \
             INT64 at [1:18]",
        ),
        (
            "CREATE TABLE tt (a STRING) AS SELECT ARRAY<INT64>[] AS a",
            "Column 'a' has type STRING which cannot be coerced from query output type \
             ARRAY<INT64> at [1:18]",
        ),
    ]);
}

#[test]
fn an_assignment_mismatch_is_reported_at_the_column_that_has_one() {
    assert_outcomes(&[
        (
            "CREATE TABLE tt (a FLOAT64, b STRING) AS SELECT 1 AS a, 1 AS b",
            "Column 'b' has type STRING which cannot be coerced from query output type \
             INT64 at [1:29]",
        ),
        (
            "CREATE TABLE tt (a STRING, b STRING) AS SELECT NULL AS a, 1 AS b",
            "Column 'b' has type STRING which cannot be coerced from query output type \
             INT64 at [1:28]",
        ),
        (
            "INSERT INTO KeyValue (Value, Key) SELECT 1, 'a'",
            "Query column 1 has type INT64 which cannot be inserted into column Value, \
             which has type STRING at [1:35]",
        ),
        (
            "INSERT INTO KeyValue (Value, Key) SELECT NULL, 'a'",
            "Query column 2 has type STRING which cannot be inserted into column Key, \
             which has type INT64 at [1:35]",
        ),
        (
            "CREATE TABLE tt (a NUMERIC) AS SELECT BIGNUMERIC '1' AS a",
            "Column 'a' has type NUMERIC which cannot be coerced from query output type \
             BIGNUMERIC at [1:18]",
        ),
        (
            "CREATE TABLE tt (a JSON) AS SELECT 1 AS a",
            "Column 'a' has type JSON which cannot be coerced from query output type \
             INT64 at [1:18]",
        ),
        (
            "CREATE TABLE tt (a STRUCT<x INT64>) AS SELECT STRUCT(1 AS y, 2 AS z) AS a",
            "Column 'a' has type STRUCT<x INT64> which cannot be coerced from query \
             output type STRUCT<y INT64, z INT64> at [1:18]",
        ),
    ]);
    assert_resolves(&[
        "CREATE TABLE tt (a FLOAT64, b INT64) AS SELECT 1 AS a, 1 AS b",
        "CREATE TABLE tt (a BIGNUMERIC) AS SELECT NUMERIC '1' AS a",
        "CREATE TABLE tt (a FLOAT64) AS SELECT BIGNUMERIC '1' AS a",
        "CREATE TABLE tt (a JSON) AS SELECT NULL AS a",
        "CREATE TABLE tt (a INTERVAL) AS SELECT NULL AS a",
        "CREATE TABLE tt (a GEOGRAPHY) AS SELECT NULL AS a",
        "CREATE TABLE tt (a ARRAY<STRUCT<x INT64>>) AS SELECT [] AS a",
        "INSERT INTO KeyValue (Key, Value) SELECT 1, NULL",
    ]);
}

#[test]
fn truncate_tables_where_clause_is_refused_before_its_target_is_resolved() {
    assert_outcomes(&[
        (
            "TRUNCATE TABLE KeyValue WHERE Key > 3",
            "TRUNCATE TABLE with WHERE clause is not supported. at [1:1]",
        ),
        (
            "TRUNCATE TABLE KeyValue WHERE 3",
            "TRUNCATE TABLE with WHERE clause is not supported. at [1:1]",
        ),
        (
            "TRUNCATE TABLE KeyValue WHERE nosuchcolumn > 3",
            "TRUNCATE TABLE with WHERE clause is not supported. at [1:1]",
        ),
        (
            "TRUNCATE TABLE no_such_table WHERE TRUE",
            "TRUNCATE TABLE with WHERE clause is not supported. at [1:1]",
        ),
        (
            "TRUNCATE TABLE no_such_table",
            "Table not found: no_such_table at [1:16]",
        ),
    ]);
}

#[test]
fn insert_query_assignment_does_not_use_values_literal_coercion() {
    assert_outcomes(&[
        (
            "INSERT INTO dated (d) SELECT '2020-01-01'",
            "Query column 1 has type STRING which cannot be inserted into column d, which has type DATE at [1:23]",
        ),
        (
            "INSERT INTO KeyValue (Value) SELECT NULL LIMIT 1",
            "Query column 1 has type INT64 which cannot be inserted into column Value, which has type STRING at [1:30]",
        ),
        (
            "INSERT INTO KeyValue (Value) SELECT x FROM (SELECT NULL AS x)",
            "Query column 1 has type INT64 which cannot be inserted into column Value, which has type STRING at [1:30]",
        ),
        (
            "INSERT INTO KeyValue (Key) SELECT []",
            "Could not cast literal [] to type INT64 at [1:35]",
        ),
        (
            "INSERT INTO KeyValue (Key, Value) SELECT [], 1",
            "Query column 2 has type INT64 which cannot be inserted into column Value, which has type STRING at [1:35]",
        ),
    ]);
}

#[test]
fn insert_query_casts_preserve_source_columns() {
    for sql in [
        "INSERT INTO measured SELECT 1",
        "INSERT INTO measured SELECT Key FROM KeyValue",
        "INSERT INTO measured SELECT Key FROM KeyValue ORDER BY Key",
        "INSERT INTO measured SELECT 1 UNION ALL SELECT 2",
        "INSERT INTO KeyValue SELECT 1, NULL",
        "INSERT INTO nested (arr) SELECT NULL",
    ] {
        let r::Statement::Insert(insert) = analyzed(sql) else {
            panic!("{sql}")
        };
        let r::InsertSource::Query {
            query: r::Scan::Project(project),
            output_column_list,
        } = insert.source
        else {
            panic!("{sql}")
        };
        assert_eq!(project.column_list, output_column_list, "{sql}");
        assert!(
            project
                .exprs
                .iter()
                .all(|expr| expr.column.table_name.as_ref() == "$insert_cast"),
            "{sql}"
        );
        assert!(!project.input.column_list().is_empty(), "{sql}");
        for (output, target) in output_column_list.iter().zip(&insert.insert_column_list) {
            assert!(output.ty.equals(&target.ty), "{sql}");
        }
    }
}

#[test]
fn insert_query_undeclared_parameters_default_before_assignment() {
    use bigquerysql::{
        AnalyzeOptions, NamedParameters, QueryParameters, UndeclaredParameters, analyze_with,
    };
    let options = AnalyzeOptions::default()
        .with_query_parameters(QueryParameters::UndeclaredNamed(NamedParameters::default()));
    let sql = "INSERT INTO measured SELECT @p";
    let analysis = analyze_with(sql, &catalog(), &options).expect(sql);
    assert_eq!(
        analysis.undeclared_parameters(),
        Some(&UndeclaredParameters::Named(
            [(String::from("p"), Type::Int64)].into()
        ))
    );
    assert!(
        analysis
            .statement()
            .debug_string()
            .contains("Cast(ColumnRef($insert.$col1#2) [INT64]) [FLOAT64]")
    );
    let sql = "INSERT INTO KeyValue (Value) SELECT @p";
    assert_eq!(
        analyze_with(sql, &catalog(), &options)
            .expect_err(sql)
            .upstream_string(),
        "ERROR: Query column 1 has type INT64 which cannot be inserted into column Value, which has type STRING [at 1:30]"
    );
}

#[test]
fn insert_query_casts_apply_target_collation_to_literals_and_columns() {
    use bigquerysql::types::Collation;
    let catalog = SimpleCatalog::new()
        .with_table(SimpleTable::new(
            "plain",
            vec![
                Column::new("v", Type::Float64),
                Column::new("s", Type::String),
            ],
        ))
        .with_table(SimpleTable::new(
            "ci",
            vec![
                Column::new("v", Type::Float64),
                Column::new("s", Type::String).with_collation(Collation::UndCi),
                Column::new("arr", Type::Array(Type::String.into()))
                    .with_collation(Collation::Children(vec![Collation::UndCi].into())),
            ],
        ));
    for sql in [
        "INSERT INTO ci (v, s) SELECT 1, 'abc'",
        "INSERT INTO ci (v, s) SELECT 1, s FROM plain",
        "INSERT INTO ci (s, arr) SELECT 'abc', []",
        "INSERT INTO plain SELECT 1, COLLATE('abc', 'und:ci')",
    ] {
        let r::Statement::Insert(insert) = analyzed_against(&catalog, sql) else {
            panic!("{sql}")
        };
        let r::InsertSource::Query {
            query: r::Scan::Project(project),
            ..
        } = insert.source
        else {
            panic!("{sql}")
        };
        assert!(
            project
                .exprs
                .iter()
                .all(|computed| computed.expr.value_collation() == computed.column.collation),
            "{sql}"
        );
        assert!(
            project
                .exprs
                .iter()
                .any(|computed| matches!(computed.expr, r::Expr::Cast { .. })),
            "{sql}"
        );
    }
}

#[test]
fn cast_collation_must_be_compatible_with_the_result_type() {
    use bigquerysql::resolved::visit::{NodeMut, VisitableMut};
    use bigquerysql::types::Collation;
    let mut statement = analyzed("INSERT INTO measured SELECT Key FROM KeyValue");
    let mut changed = false;
    statement.for_each_node_mut(|node| {
        if let NodeMut::Expr(r::Expr::Cast { collation, .. }) = node {
            *collation = Collation::UndCi;
            changed = true;
        }
    });
    assert!(changed);
    let violations = r::validate::validate(&statement);
    assert!(
        violations
            .iter()
            .any(|violation| violation.kind == r::validate::ViolationKind::TypeMismatch),
        "{violations:?}"
    );
}

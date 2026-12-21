use super::{
    ACCEPTED, analyzed, analyzed_against, assert_outcomes, assert_outcomes_against, catalog,
    rejected, resolved,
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

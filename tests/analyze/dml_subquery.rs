use super::analyzed_against;
use bigquerysql::{Column, SimpleCatalog, SimpleTable, Type, analyze};

fn catalog() -> SimpleCatalog {
    SimpleCatalog::new().with_table(SimpleTable::new("m", vec![Column::new("a", Type::Int64)]))
}

const MERGE: &str = "MERGE m t USING (SELECT 1 a) s ON t.a=s.a ";

#[test]
fn merge_clause_correlation_is_rejected_after_resolution() {
    for (clause, site) in [
        (
            "WHEN MATCHED AND (SELECT t.a)>0 THEN UPDATE SET a=s.a",
            "WHEN",
        ),
        ("WHEN MATCHED THEN UPDATE SET a=(SELECT s.a)", "UPDATE"),
        (
            "WHEN NOT MATCHED THEN INSERT(a) VALUES ((SELECT s.a))",
            "INSERT",
        ),
        (
            "WHEN NOT MATCHED BY SOURCE THEN UPDATE SET a=(SELECT t.a)",
            "UPDATE",
        ),
        (
            "WHEN MATCHED THEN UPDATE SET a=(SELECT (SELECT x) FROM UNNEST([1]) x)",
            "UPDATE",
        ),
        (
            "WHEN MATCHED THEN UPDATE SET a=WITH(x AS 1, (SELECT x))",
            "UPDATE",
        ),
        (
            "WHEN MATCHED THEN UPDATE SET a=ARRAY_LENGTH(ARRAY(SELECT x FROM UNNEST([1]) x WHERE x=s.a))",
            "UPDATE",
        ),
        (
            "WHEN MATCHED AND false AND EXISTS(SELECT 1 FROM UNNEST([1]) x WHERE t.a=1) THEN UPDATE SET a=s.a",
            "WHEN",
        ),
    ] {
        let sql = format!("{MERGE}{clause}");
        let error = analyze(&sql, &catalog()).unwrap_err();
        assert_eq!(
            error.message(),
            format!("Correlated Subquery is unsupported in {site} clause.")
        );
        assert_eq!(
            error.position(),
            None,
            "{sql}; BigQuery dry runs and execution, 2026-09-15"
        );
    }
}

#[test]
fn merge_clause_order_precedes_later_actions_and_join_subquery_restrictions() {
    for (clause, expected) in [
        (
            "WHEN NOT MATCHED THEN INSERT(a) VALUES ((SELECT s.a)) WHEN MATCHED THEN UPDATE SET a=(SELECT s.a)",
            "INSERT",
        ),
        (
            "WHEN MATCHED THEN UPDATE SET a=(SELECT s.a) WHEN NOT MATCHED THEN INSERT(a) VALUES ((SELECT s.a))",
            "UPDATE",
        ),
        (
            "WHEN MATCHED THEN UPDATE SET a=(SELECT s.a) WHEN MATCHED AND EXISTS(SELECT 1 FROM UNNEST([1]) x WHERE s.a>0) THEN DELETE",
            "UPDATE",
        ),
        (
            "WHEN MATCHED AND EXISTS(SELECT 1 FROM UNNEST([1]) x WHERE s.a>0) THEN UPDATE SET a=(SELECT s.a)",
            "WHEN",
        ),
    ] {
        let sql = format!("{MERGE}{clause}");
        assert_eq!(
            analyze(&sql, &catalog()).unwrap_err().message(),
            format!("Correlated Subquery is unsupported in {expected} clause.")
        );
    }
    let sql = "MERGE m t USING (SELECT 1 a) s ON t.a=s.a AND EXISTS(SELECT 1) WHEN MATCHED THEN UPDATE SET a=(SELECT s.a)";
    assert_eq!(
        analyze(sql, &catalog()).unwrap_err().message(),
        "Correlated Subquery is unsupported in UPDATE clause."
    );
    let sql = format!(
        "{MERGE}WHEN MATCHED THEN UPDATE SET a=(SELECT s.a) WHEN NOT MATCHED THEN INSERT(no_such_column) VALUES (1)"
    );
    assert_eq!(
        analyze(&sql, &catalog()).unwrap_err().message(),
        "Column no_such_column is not present in target table "
    );
}

#[test]
fn merge_accepts_noncorrelated_clause_subqueries() {
    for clause in [
        "WHEN MATCHED THEN UPDATE SET a=(SELECT MAX(x) FROM UNNEST([1]) x)",
        "WHEN MATCHED AND EXISTS(SELECT 1) THEN UPDATE SET a=s.a",
        "WHEN NOT MATCHED THEN INSERT(a) VALUES ((SELECT 1))",
    ] {
        let sql = format!("{MERGE}{clause}");
        analyzed_against(&catalog(), &sql);
    }
}

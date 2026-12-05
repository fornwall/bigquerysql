use super::*;

#[test]
fn renamed_function_columns_preserve_nested_query_scopes() {
    let catalog = crate::SimpleCatalog::new();
    for body in [
        "(SELECT n FROM UNNEST([1,2]) n WITH OFFSET o WHERE n=x ORDER BY o LIMIT 1)",
        "(WITH a AS (SELECT n FROM UNNEST([1,2]) n) SELECT (SELECT MAX(b.n) FROM a b WHERE b.n=a.n) FROM a LIMIT 1)",
        "ARRAY(SELECT n FROM UNNEST([1,2]) n UNION DISTINCT SELECT x)",
        "(SELECT ARRAY_AGG(n ORDER BY n DESC LIMIT 1)[OFFSET(0)] FROM UNNEST([1,2]) n)",
        "(SELECT SUM(n) OVER (PARTITION BY n ORDER BY n) FROM UNNEST([1]) n)",
        "(SELECT one FROM (SELECT x AS n, 1 AS k) PIVOT(SUM(n) FOR k IN (1 AS one)))",
        "(SELECT n FROM (SELECT x AS a) UNPIVOT(n FOR label IN (a)))",
        "WITH(a AS x, b AS a+1, (SELECT b))",
    ] {
        let sql = format!("CREATE TEMP FUNCTION f(x INT64) AS ({body})");
        let mut statement = crate::analyze(&sql, &catalog)
            .unwrap_or_else(|error| panic!("{sql}: {error}"))
            .into_statement();
        assert!(validate::validate(&statement).is_empty(), "{sql}");
        let Statement::CreateFunction(function) = &mut statement else {
            panic!("function declaration");
        };
        let body = function.function_expression.as_mut().unwrap();
        let original = body.clone();
        body.map_column_ids(|id| id + 1_000);
        assert_ne!(*body, original, "{sql}");
        assert!(validate::validate(&statement).is_empty(), "{sql}");
        let Statement::CreateFunction(function) = &mut statement else {
            unreachable!();
        };
        let body = function.function_expression.as_mut().unwrap();
        body.map_column_ids(|id| id - 1_000);
        assert_eq!(*body, original, "{sql}");
    }
}

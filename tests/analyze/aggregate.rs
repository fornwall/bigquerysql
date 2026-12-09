use super::assert_outcomes;

macro_rules! sum_two_arguments_at {
    ($column:literal) => {
        concat!(
            "No matching signature for aggregate function SUM\n  Argument types: INT64, INT64\n  \
             Signature: SUM(INT64)\n    Signature accepts at most 1 argument, found 2 \
             arguments\n  Signature: SUM(FLOAT64)\n    Signature accepts at most 1 argument, \
             found 2 arguments\n  Signature: SUM(NUMERIC)\n    Signature accepts at most 1 \
             argument, found 2 arguments\n  Signature: SUM(BIGNUMERIC)\n    Signature accepts at \
             most 1 argument, found 2 arguments\n  Signature: SUM(INTERVAL)\n    Signature \
             accepts at most 1 argument, found 2 arguments at [1:",
            $column,
            "]"
        )
    };
}

const SUM_NO_ARGUMENTS: &str = "No matching signature for aggregate function SUM with no \
     arguments\n  Signature: SUM(INT64)\n    Signature requires at least 1 argument, found 0 \
     arguments\n  Signature: SUM(FLOAT64)\n    Signature requires at least 1 argument, found 0 \
     arguments\n  Signature: SUM(NUMERIC)\n    Signature requires at least 1 argument, found 0 \
     arguments\n  Signature: SUM(BIGNUMERIC)\n    Signature requires at least 1 argument, found 0 \
     arguments\n  Signature: SUM(INTERVAL)\n    Signature requires at least 1 argument, found 0 \
     arguments at [1:8]";

#[test]
fn aggregate_arguments_resolve_before_the_clause_is_checked() {
    assert_outcomes(&[
        ("SELECT MAX(nosuch)", "Unrecognized name: nosuch at [1:12]"),
        (
            "SELECT 1 FROM (SELECT 1 AS x) t WHERE SUM(nosuch) > 0",
            "Unrecognized name: nosuch at [1:43]",
        ),
        (
            "SELECT MIN([1])",
            "MIN is not defined for arguments of type ARRAY<INT64> at [1:8]",
        ),
        ("SELECT SUM()", SUM_NO_ARGUMENTS),
        (
            "SELECT COUNT()",
            "No matching signature for aggregate function COUNT with no arguments\n  \
                   Signature: COUNT(T1)\n    \
                   Signature requires at least 1 argument, found 0 arguments at [1:8]",
        ),
        (
            "SELECT MIN(1,1)",
            "No matching signature for aggregate function MIN\n  \
                   Argument types: INT64, INT64\n  \
                   Signature: MIN(T1)\n    \
                   Signature accepts at most 1 argument, found 2 arguments at [1:8]",
        ),
        (
            "SELECT 1 FROM UNNEST([1]) AS x WHERE SUM(x, x) = 1",
            sum_two_arguments_at!(38),
        ),
        (
            "SELECT 1 FROM UNNEST([1]) AS x GROUP BY SUM(x, x)",
            sum_two_arguments_at!(41),
        ),
    ]);
}

#[test]
fn safe_is_refused_on_an_aggregate_after_the_call_resolves() {
    assert_outcomes(&[
        (
            "SELECT SAFE.SUM(nosuch) FROM (SELECT 1 AS x)",
            "Unrecognized name: nosuch at [1:17]",
        ),
        (
            "SELECT SAFE.SUM(x, x) FROM (SELECT 1 AS x)",
            sum_two_arguments_at!(8),
        ),
        (
            "SELECT 1 FROM (SELECT 1 AS x) WHERE SAFE.SUM(x) = 1",
            "Aggregate function SUM not allowed in WHERE clause at [1:37]",
        ),
        (
            "SELECT SAFE.SUM(x IGNORE NULLS) FROM (SELECT 1 AS x)",
            "IGNORE NULLS and RESPECT NULLS are not allowed for aggregate function sum at \
                   [1:8]",
        ),
        (
            "SELECT SAFE.MIN(x IGNORE NULLS) FROM (SELECT 1 AS x)",
            "IGNORE NULLS and RESPECT NULLS are not allowed for aggregate function min at \
                   [1:8]",
        ),
        (
            "SELECT SAFE.STDDEV(x IGNORE NULLS) FROM (SELECT 1.0 AS x)",
            "IGNORE NULLS and RESPECT NULLS are not allowed for aggregate function stddev \
                   at [1:8]",
        ),
        (
            "SELECT SAFE.COUNT(* IGNORE NULLS) FROM (SELECT 1 AS x)",
            "IGNORE NULLS and RESPECT NULLS are not allowed for aggregate function \
                   $count_star at [1:8]",
        ),
        (
            "SELECT SAFE.SUM(1)",
            "Aggregate function SUM not allowed in SELECT without FROM clause at [1:8]",
        ),
        (
            "SELECT SAFE.COUNT(*)",
            "Aggregate function COUNT(*) not allowed in SELECT without FROM clause at [1:8]",
        ),
        (
            "SELECT SAFE.SUM(x) FROM (SELECT 1 AS x)",
            "SAFE is unsupported with aggregate function sum",
        ),
        (
            "SELECT SAFE.COUNT(DISTINCT CAST(NULL AS ARRAY<INT64>)) \
                  FROM UNNEST([1, 2]) AS u",
            "SAFE is unsupported with aggregate function count",
        ),
        (
            "SELECT SAFE.COUNT(DISTINCT CAST(NULL AS JSON)) FROM UNNEST([1, 2]) AS u",
            "Aggregate functions with DISTINCT cannot be used with arguments of type JSON \
                   at [1:8]",
        ),
        (
            "SELECT SAFE.COUNT(DISTINCT CAST(NULL AS ARRAY<JSON>)) \
                  FROM UNNEST([1, 2]) AS u",
            "Aggregate functions with DISTINCT cannot be used with arguments of type ARRAY \
                   containing JSON at [1:8]",
        ),
    ]);
}

#[test]
fn a_nested_aggregate_is_reported_at_the_inner_call() {
    assert_outcomes(&[
        (
            "SELECT 1 FROM UNNEST([1]) AS x WHERE SUM(SUM(x)) = 1",
            "Aggregate function SUM not allowed in WHERE clause at [1:42]",
        ),
        (
            "SELECT 1 FROM UNNEST([1]) AS x GROUP BY SUM(SUM(x))",
            "Aggregate function SUM not allowed in GROUP BY at [1:45]",
        ),
        (
            "SELECT 1 FROM UNNEST([1]) AS x WHERE SUM(x, SUM(x)) = 1",
            "Aggregate function SUM not allowed in WHERE clause at [1:45]",
        ),
        (
            "SELECT SUM(x, SUM(x)) FROM UNNEST([1]) AS x",
            sum_two_arguments_at!(8),
        ),
    ]);
}

#[test]
fn aggregates_are_refused_in_clauses_that_forbid_them() {
    assert_outcomes(&[
        (
            "SELECT SUM(1)",
            "Aggregate function SUM not allowed in SELECT without FROM clause at [1:8]",
        ),
        (
            "SELECT COUNT(*)",
            "Aggregate function COUNT(*) not allowed in SELECT without FROM clause at [1:8]",
        ),
        (
            "SELECT ANY_VALUE([1])",
            "Aggregate function ANY_VALUE not allowed in SELECT without FROM clause \
                   at [1:8]",
        ),
        (
            "SELECT COUNT(DISTINCT [1])",
            "Aggregate function COUNT not allowed in SELECT without FROM clause at [1:8]",
        ),
        (
            "SELECT 1 FROM UNNEST([1]) AS x WHERE SUM(x) = 1",
            "Aggregate function SUM not allowed in WHERE clause at [1:38]",
        ),
        (
            "SELECT 1 FROM UNNEST([1]) AS x GROUP BY SUM(x)",
            "Aggregate function SUM not allowed in GROUP BY at [1:41]",
        ),
        (
            "SELECT 1 FROM UNNEST([1]) AS x WHERE MIN([x]) = 1",
            "MIN is not defined for arguments of type ARRAY<INT64> at [1:38]",
        ),
        (
            "SELECT 1 FROM UNNEST([1]) AS x WHERE COUNT(DISTINCT [x]) = 1",
            "Aggregate function COUNT not allowed in WHERE clause at [1:38]",
        ),
        (
            "SELECT 1 FROM UNNEST([1]) AS x WHERE COUNT(*) = 1",
            "Aggregate function COUNT(*) not allowed in WHERE clause at [1:38]",
        ),
    ]);
}

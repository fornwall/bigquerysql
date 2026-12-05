use super::{ACCEPTED_OUTRIGHT, assert_service_replies};

struct Case {
    sql: &'static str,
    port: &'static str,
    divergence: Option<Divergence>,
}

struct Divergence {
    service: &'static str,
    why: &'static str,
}

const fn agrees(sql: &'static str, port: &'static str) -> Case {
    Case {
        sql,
        port,
        divergence: None,
    }
}

const fn diverges(
    sql: &'static str,
    port: &'static str,
    service: &'static str,
    why: &'static str,
) -> Case {
    Case {
        sql,
        port,
        divergence: Some(Divergence { service, why }),
    }
}

#[track_caller]
fn assert_ordering(cases: &[Case]) {
    for case in cases {
        assert_service_replies(&[(case.sql, case.port)]);
        if let Some(Divergence { service, why }) = case.divergence {
            assert_ne!(
                case.port, service,
                "\n`{}` now answers exactly what the service answers, so `{why}` \
                 looks closed: rebuild this row with `agrees`.",
                case.sql,
            );
        }
    }
}

#[test]
fn a_composite_pair_with_no_supertype_reaches_the_signature_rejection() {
    assert_ordering(&[
        agrees(
            "SELECT IF(true, CAST(NULL AS ARRAY<INT64>), \
                  CAST(NULL AS ARRAY<STRING>))",
            "No matching signature for function IF\n  \
                   Argument types: BOOL, ARRAY<INT64>, ARRAY<STRING>\n  \
                   Signature: IF(BOOL, T1, T1)\n    \
                   Unable to find common supertype for templated argument <T1>\n      \
                   Input types for <T1>: {ARRAY<INT64>, ARRAY<STRING>} at [1:8]",
        ),
        agrees(
            "SELECT IF(true, STRUCT(1 AS a), STRUCT('x' AS a))",
            "No matching signature for function IF\n  \
                   Argument types: BOOL, STRUCT<a INT64>, STRUCT<a STRING>\n  \
                   Signature: IF(BOOL, T1, T1)\n    \
                   Unable to find common supertype for templated argument <T1>\n      \
                   Input types for <T1>: {STRUCT<a INT64>, STRUCT<a STRING>} at [1:8]",
        ),
        agrees(
            "SELECT COALESCE(STRUCT(1 AS a), STRUCT(1.5 AS a), STRUCT('x' AS a))",
            "No matching signature for function COALESCE\n  \
                   Argument types: STRUCT<a INT64>, STRUCT<a FLOAT64>, STRUCT<a STRING>\n  \
                   Signature: COALESCE([T1, ...])\n    \
                   Unable to find common supertype for templated argument <T1>\n      \
                   Input types for <T1>: {STRUCT<a DOUBLE>, STRUCT<a INT64>, STRUCT<a STRING>} \
                   at [1:8]",
        ),
        agrees(
            "SELECT IF(true, STRUCT(STRUCT(1 AS x) AS a, 'x' AS b), \
                  STRUCT(STRUCT(1.5 AS x) AS a, true AS b))",
            "No matching signature for function IF\n  \
                   Argument types: BOOL, STRUCT<a STRUCT<x INT64>, b STRING>, \
                   STRUCT<a STRUCT<x FLOAT64>, b BOOL>\n  \
                   Signature: IF(BOOL, T1, T1)\n    \
                   Unable to find common supertype for templated argument <T1>\n      \
                   Input types for <T1>: {STRUCT<a STRUCT<x DOUBLE>, b BOOL>, \
                   STRUCT<a STRUCT<x INT64>, b STRING>} at [1:8]",
        ),
    ]);
}

#[test]
fn the_qualify_pre_pass_matches_upstreams_guard_scope_and_cleanup_order() {
    assert_ordering(&[
        agrees(
            "SELECT x FROM (SELECT 1 AS x, 2 AS y) t GROUP BY x QUALIFY t.y > 0",
            "QUALIFY clause expression references t.y which is neither grouped nor \
                   aggregated at [1:60]",
        ),
        agrees(
            "SELECT y FROM (SELECT 1 AS x, 2 AS y) GROUP BY y \
                  QUALIFY SUM(y) OVER \
                  (ROWS BETWEEN x PRECEDING AND CURRENT ROW) = 1",
            "window frame expression references column x which is neither grouped nor \
                   aggregated at [1:84]",
        ),
        agrees(
            "SELECT x FROM (SELECT 1 AS x, 2 AS y) GROUP BY x QUALIFY COUNT(*) > 1",
            "The QUALIFY clause requires analytic function to be present at [1:58]",
        ),
        agrees(
            "SELECT x FROM (SELECT 1 AS x, 2 AS y) QUALIFY COUNT(*) > 1",
            "SELECT list expression references column x which is neither grouped nor \
                   aggregated at [1:8]",
        ),
    ]);
}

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

#[test]
fn an_aggregate_in_a_forbidden_clause_answers_its_argument_first() {
    assert_ordering(&[
        agrees("SELECT MAX(nosuch)", "Unrecognized name: nosuch at [1:12]"),
        agrees(
            "SELECT 1 FROM (SELECT 1 AS x) t WHERE SUM(nosuch) > 0",
            "Unrecognized name: nosuch at [1:43]",
        ),
        agrees(
            "SELECT MIN([1])",
            "MIN is not defined for arguments of type ARRAY<INT64> at [1:8]",
        ),
        agrees("SELECT SUM()", SUM_NO_ARGUMENTS),
        agrees(
            "SELECT COUNT()",
            "No matching signature for aggregate function COUNT with no arguments\n  \
                   Signature: COUNT(T1)\n    \
                   Signature requires at least 1 argument, found 0 arguments at [1:8]",
        ),
        agrees(
            "SELECT MIN(1,1)",
            "No matching signature for aggregate function MIN\n  \
                   Argument types: INT64, INT64\n  \
                   Signature: MIN(T1)\n    \
                   Signature accepts at most 1 argument, found 2 arguments at [1:8]",
        ),
        agrees(
            "SELECT 1 FROM UNNEST([1]) AS x WHERE SUM(x, x) = 1",
            sum_two_arguments_at!(38),
        ),
        agrees(
            "SELECT 1 FROM UNNEST([1]) AS x GROUP BY SUM(x, x)",
            sum_two_arguments_at!(41),
        ),
    ]);
}

const SUM_NO_ARGUMENTS: &str = "No matching signature for aggregate function SUM with no \
     arguments\n  Signature: SUM(INT64)\n    Signature requires at least 1 argument, found 0 \
     arguments\n  Signature: SUM(FLOAT64)\n    Signature requires at least 1 argument, found 0 \
     arguments\n  Signature: SUM(NUMERIC)\n    Signature requires at least 1 argument, found 0 \
     arguments\n  Signature: SUM(BIGNUMERIC)\n    Signature requires at least 1 argument, found 0 \
     arguments\n  Signature: SUM(INTERVAL)\n    Signature requires at least 1 argument, found 0 \
     arguments at [1:8]";

#[test]
fn safe_on_an_aggregate_is_refused_only_after_the_call_resolves() {
    assert_ordering(&[
        agrees(
            "SELECT SAFE.SUM(nosuch) FROM (SELECT 1 AS x)",
            "Unrecognized name: nosuch at [1:17]",
        ),
        agrees(
            "SELECT SAFE.SUM(x, x) FROM (SELECT 1 AS x)",
            sum_two_arguments_at!(8),
        ),
        agrees(
            "SELECT 1 FROM (SELECT 1 AS x) WHERE SAFE.SUM(x) = 1",
            "Aggregate function SUM not allowed in WHERE clause at [1:37]",
        ),
        agrees(
            "SELECT SAFE.SUM(x IGNORE NULLS) FROM (SELECT 1 AS x)",
            "IGNORE NULLS and RESPECT NULLS are not allowed for aggregate function sum at \
                   [1:8]",
        ),
        agrees(
            "SELECT SAFE.MIN(x IGNORE NULLS) FROM (SELECT 1 AS x)",
            "IGNORE NULLS and RESPECT NULLS are not allowed for aggregate function min at \
                   [1:8]",
        ),
        agrees(
            "SELECT SAFE.STDDEV(x IGNORE NULLS) FROM (SELECT 1.0 AS x)",
            "IGNORE NULLS and RESPECT NULLS are not allowed for aggregate function stddev \
                   at [1:8]",
        ),
        agrees(
            "SELECT SAFE.COUNT(* IGNORE NULLS) FROM (SELECT 1 AS x)",
            "IGNORE NULLS and RESPECT NULLS are not allowed for aggregate function \
                   $count_star at [1:8]",
        ),
        agrees(
            "SELECT SAFE.SUM(1)",
            "Aggregate function SUM not allowed in SELECT without FROM clause at [1:8]",
        ),
        agrees(
            "SELECT SAFE.COUNT(*)",
            "Aggregate function COUNT(*) not allowed in SELECT without FROM clause at [1:8]",
        ),
        agrees(
            "SELECT SAFE.SUM(x) FROM (SELECT 1 AS x)",
            "SAFE is unsupported with aggregate function sum",
        ),
        agrees(
            "SELECT SAFE.COUNT(DISTINCT CAST(NULL AS ARRAY<INT64>)) \
                  FROM UNNEST([1, 2]) AS u",
            "SAFE is unsupported with aggregate function count",
        ),
        agrees(
            "SELECT SAFE.COUNT(DISTINCT CAST(NULL AS JSON)) FROM UNNEST([1, 2]) AS u",
            "Aggregate functions with DISTINCT cannot be used with arguments of type JSON \
                   at [1:8]",
        ),
        agrees(
            "SELECT SAFE.COUNT(DISTINCT CAST(NULL AS ARRAY<JSON>)) \
                  FROM UNNEST([1, 2]) AS u",
            "Aggregate functions with DISTINCT cannot be used with arguments of type ARRAY \
                   containing JSON at [1:8]",
        ),
    ]);
}

#[test]
fn a_nested_aggregate_in_a_forbidden_clause_answers_at_the_inner_call() {
    assert_ordering(&[
        agrees(
            "SELECT 1 FROM UNNEST([1]) AS x WHERE SUM(SUM(x)) = 1",
            "Aggregate function SUM not allowed in WHERE clause at [1:42]",
        ),
        agrees(
            "SELECT 1 FROM UNNEST([1]) AS x GROUP BY SUM(SUM(x))",
            "Aggregate function SUM not allowed in GROUP BY at [1:45]",
        ),
        agrees(
            "SELECT 1 FROM UNNEST([1]) AS x WHERE SUM(x, SUM(x)) = 1",
            "Aggregate function SUM not allowed in WHERE clause at [1:45]",
        ),
        agrees(
            "SELECT SUM(x, SUM(x)) FROM UNNEST([1]) AS x",
            sum_two_arguments_at!(8),
        ),
    ]);
}

#[test]
fn a_well_formed_aggregate_in_a_forbidden_clause_agrees_already() {
    assert_ordering(&[
        agrees(
            "SELECT SUM(1)",
            "Aggregate function SUM not allowed in SELECT without FROM clause at [1:8]",
        ),
        agrees(
            "SELECT COUNT(*)",
            "Aggregate function COUNT(*) not allowed in SELECT without FROM clause at [1:8]",
        ),
        agrees(
            "SELECT ANY_VALUE([1])",
            "Aggregate function ANY_VALUE not allowed in SELECT without FROM clause \
                   at [1:8]",
        ),
        agrees(
            "SELECT COUNT(DISTINCT [1])",
            "Aggregate function COUNT not allowed in SELECT without FROM clause at [1:8]",
        ),
        agrees(
            "SELECT 1 FROM UNNEST([1]) AS x WHERE SUM(x) = 1",
            "Aggregate function SUM not allowed in WHERE clause at [1:38]",
        ),
        agrees(
            "SELECT 1 FROM UNNEST([1]) AS x GROUP BY SUM(x)",
            "Aggregate function SUM not allowed in GROUP BY at [1:41]",
        ),
        agrees(
            "SELECT 1 FROM UNNEST([1]) AS x WHERE MIN([x]) = 1",
            "MIN is not defined for arguments of type ARRAY<INT64> at [1:38]",
        ),
        agrees(
            "SELECT 1 FROM UNNEST([1]) AS x WHERE COUNT(DISTINCT [x]) = 1",
            "Aggregate function COUNT not allowed in WHERE clause at [1:38]",
        ),
        agrees(
            "SELECT 1 FROM UNNEST([1]) AS x WHERE COUNT(*) = 1",
            "Aggregate function COUNT(*) not allowed in WHERE clause at [1:38]",
        ),
    ]);
}

#[test]
fn an_analytic_in_a_forbidden_clause_answers_the_clause_first() {
    assert_ordering(&[
        agrees(
            "SELECT nosuchfn() OVER ()",
            "Analytic function not allowed in SELECT without FROM clause at [1:8]",
        ),
        agrees(
            "SELECT SQRT(123) OVER ()",
            "Analytic function not allowed in SELECT without FROM clause at [1:8]",
        ),
        agrees(
            "SELECT 1 FROM UNNEST([1]) AS x WHERE nosuchfn() OVER () = 1",
            "Analytic function not allowed in WHERE clause at [1:38]",
        ),
        agrees(
            "SELECT 1 FROM UNNEST([1]) AS x WHERE ROW_NUMBER() OVER (ORDER BY nosuch) = 1",
            "Analytic function not allowed in WHERE clause at [1:38]",
        ),
        agrees(
            "SELECT 1 FROM UNNEST([1]) AS x WHERE ROW_NUMBER() OVER (ORDER BY [x]) = 1",
            "Analytic function not allowed in WHERE clause at [1:38]",
        ),
    ]);
}

#[test]
fn an_analytic_inside_an_aggregate_argument_answers_the_clause_first() {
    assert_ordering(&[
        agrees(
            "SELECT 1 FROM UNNEST([1]) AS x WHERE SUM(ROW_NUMBER() OVER ()) = 1",
            "Analytic function not allowed in WHERE clause at [1:42]",
        ),
        agrees(
            "SELECT 1 FROM UNNEST([1]) AS x WHERE SUM(nosuchfn() OVER ()) = 1",
            "Analytic function not allowed in WHERE clause at [1:42]",
        ),
        agrees(
            "SELECT 1 FROM UNNEST([1]) AS x WHERE COUNT(DISTINCT ROW_NUMBER() OVER ()) = 1",
            "Analytic function not allowed in WHERE clause at [1:53]",
        ),
        agrees(
            "SELECT 1 FROM UNNEST([1]) AS x WHERE SUM(SUM(ROW_NUMBER() OVER ())) = 1",
            "Analytic function not allowed in WHERE clause at [1:46]",
        ),
        agrees(
            "SELECT 1 FROM UNNEST([1]) AS x GROUP BY SUM(COUNT(x) OVER ())",
            "Analytic function not allowed in GROUP BY at [1:45]",
        ),
        agrees(
            "SELECT COUNT(*) FROM UNNEST([1]) AS x HAVING SUM(ROW_NUMBER() OVER ()) = 1",
            "Analytic function not allowed in HAVING clause at [1:50]",
        ),
        agrees(
            "SELECT SUM(ROW_NUMBER() OVER ())",
            "Analytic function not allowed in SELECT without FROM clause at [1:12]",
        ),
        agrees(
            "SELECT 1 FROM UNNEST([1]) AS x LIMIT SUM(ROW_NUMBER() OVER ())",
            "Analytic function not allowed in LIMIT OFFSET at [1:42]",
        ),
        agrees(
            "SELECT 1 FROM UNNEST([1]) AS x JOIN UNNEST([2]) AS y \
                  ON SUM(ROW_NUMBER() OVER ()) = y",
            "Analytic function not allowed in ON clause at [1:61]",
        ),
        agrees(
            "SELECT 1 FROM UNNEST([SUM(ROW_NUMBER() OVER ())])",
            "Analytic function not allowed in UNNEST at [1:27]",
        ),
        agrees(
            "SELECT ROW_NUMBER() OVER (ORDER BY SUM(ROW_NUMBER() OVER ())) \
                  FROM UNNEST([1]) AS x",
            "Analytic function not allowed in Window ORDER BY at [1:40]",
        ),
        agrees(
            "SELECT ROW_NUMBER() OVER (PARTITION BY SUM(ROW_NUMBER() OVER ())) \
                  FROM UNNEST([1]) AS x",
            "Analytic function not allowed in PARTITION BY at [1:44]",
        ),
        agrees(
            "CREATE TABLE sq_scratch.anz_probe_zz (p INT64, x INT64) \
                  CLUSTER BY SUM(RANK() OVER ())",
            "Analytic function not allowed in CLUSTER BY at [1:72]",
        ),
        agrees(
            "CREATE TABLE sq_scratch.anz_probe_zz (p INT64, x INT64) \
                  PARTITION BY SUM(RANK() OVER ())",
            "Analytic function not allowed in PARTITION BY at [1:74]",
        ),
        agrees(
            "SELECT SUM(ROW_NUMBER() OVER ()) FROM UNNEST([1]) AS x",
            "Analytic functions cannot be arguments to aggregate functions at [1:8]",
        ),
        agrees(
            "SELECT 1 FROM UNNEST([1]) AS x QUALIFY SUM(ROW_NUMBER() OVER ()) = 1",
            "Analytic functions cannot be arguments to aggregate functions at [1:40]",
        ),
        agrees(
            "SELECT 1 FROM UNNEST([1]) AS x ORDER BY SUM(ROW_NUMBER() OVER ())",
            "Analytic functions cannot be arguments to aggregate functions at [1:41]",
        ),
        agrees(
            "SELECT SUM(RANK() OVER ()) FROM UNNEST([1]) AS x",
            "Window ORDER BY is required for analytic function rank at [1:24]",
        ),
        agrees(
            "SELECT SUM(nosuchfn() OVER ()) FROM UNNEST([1]) AS x",
            "Function not found: nosuchfn at [1:12]",
        ),
    ]);
}

#[test]
fn an_analytic_window_check_answers_after_the_signature_match() {
    assert_ordering(&[
        agrees(
            "SELECT RANK(1) OVER () FROM UNNEST([1]) AS x",
            "No matching signature for analytic function RANK\n  \
                   Argument types: INT64\n  Signature: RANK()\n    \
                   Signature accepts at most 0 arguments, found 1 argument at [1:8]",
        ),
        agrees(
            "SELECT PERCENTILE_CONT(DISTINCT x, 0) OVER () FROM UNNEST(['a']) AS x",
            PERCENTILE_CONT_STRING,
        ),
        agrees(
            "SELECT FIRST_VALUE() OVER () FROM UNNEST([1]) AS x",
            "No matching signature for analytic function FIRST_VALUE with no arguments\n  \
                   Signature: FIRST_VALUE(T1)\n    \
                   Signature requires at least 1 argument, found 0 arguments at [1:8]",
        ),
        agrees(
            "SELECT LAST_VALUE() OVER () FROM UNNEST([1]) AS x",
            "No matching signature for analytic function LAST_VALUE with no arguments\n  \
                   Signature: LAST_VALUE(T1)\n    \
                   Signature requires at least 1 argument, found 0 arguments at [1:8]",
        ),
        agrees(
            "SELECT LAG() OVER () FROM UNNEST([1]) AS x",
            "No matching signature for analytic function LAG with no arguments\n  \
                   Signature: LAG(T1, [INT64], [T1])\n    \
                   Signature requires at least 1 argument, found 0 arguments at [1:8]",
        ),
        agrees(
            "SELECT LEAD() OVER () FROM UNNEST([1]) AS x",
            "No matching signature for analytic function LEAD with no arguments\n  \
                   Signature: LEAD(T1, [INT64], [T1])\n    \
                   Signature requires at least 1 argument, found 0 arguments at [1:8]",
        ),
        agrees(
            "SELECT NTH_VALUE(x) OVER () FROM UNNEST([1]) AS x",
            "No matching signature for analytic function NTH_VALUE\n  \
                   Argument types: INT64\n  Signature: NTH_VALUE(T1, INT64)\n    \
                   Signature requires at least 2 arguments, found 1 argument at [1:8]",
        ),
        agrees(
            "SELECT NTILE('a') OVER () FROM UNNEST([1]) AS x",
            "No matching signature for analytic function NTILE\n  \
                   Argument types: STRING\n  Signature: NTILE(INT64)\n    \
                   Argument 1: Unable to coerce type STRING to expected type INT64 at [1:8]",
        ),
        agrees(
            "SELECT DENSE_RANK(1) OVER () FROM UNNEST([1]) AS x",
            "No matching signature for analytic function DENSE_RANK\n  \
                   Argument types: INT64\n  Signature: DENSE_RANK()\n    \
                   Signature accepts at most 0 arguments, found 1 argument at [1:8]",
        ),
        agrees(
            "SELECT PERCENT_RANK(1) OVER () FROM UNNEST([1]) AS x",
            "No matching signature for analytic function PERCENT_RANK\n  \
                   Argument types: INT64\n  Signature: PERCENT_RANK()\n    \
                   Signature accepts at most 0 arguments, found 1 argument at [1:8]",
        ),
        agrees(
            "SELECT CUME_DIST(1) OVER () FROM UNNEST([1]) AS x",
            "No matching signature for analytic function CUME_DIST\n  \
                   Argument types: INT64\n  Signature: CUME_DIST()\n    \
                   Signature accepts at most 0 arguments, found 1 argument at [1:8]",
        ),
        agrees(
            "SELECT ROW_NUMBER(1) OVER (ORDER BY x ROWS BETWEEN UNBOUNDED PRECEDING \
                  AND CURRENT ROW) FROM UNNEST([1]) AS x",
            "No matching signature for analytic function ROW_NUMBER\n  \
                   Argument types: INT64\n  Signature: ROW_NUMBER()\n    \
                   Signature accepts at most 0 arguments, found 1 argument at [1:8]",
        ),
        agrees(
            "SELECT PERCENTILE_DISC(x) OVER (ORDER BY x) FROM UNNEST([1.0]) AS x",
            "No matching signature for aggregate function PERCENTILE_DISC\n  \
                   Argument types: FLOAT64\n  Signature: PERCENTILE_DISC(T1, FLOAT64)\n    \
                   Signature requires at least 2 arguments, found 1 argument\n  \
                   Signature: PERCENTILE_DISC(T1, NUMERIC)\n    \
                   Signature requires at least 2 arguments, found 1 argument\n  \
                   Signature: PERCENTILE_DISC(T1, BIGNUMERIC)\n    \
                   Signature requires at least 2 arguments, found 1 argument at [1:8]",
        ),
    ]);
}

const PERCENTILE_CONT_STRING: &str = "No matching signature for aggregate function \
     PERCENTILE_CONT\n  Argument types: STRING, INT64\n  Signature: PERCENTILE_CONT(FLOAT64, \
     FLOAT64)\n    Argument 1: Unable to coerce type STRING to expected type FLOAT64\n  \
     Signature: PERCENTILE_CONT(NUMERIC, NUMERIC)\n    Argument 1: Unable to coerce type STRING \
     to expected type NUMERIC\n  Signature: PERCENTILE_CONT(BIGNUMERIC, BIGNUMERIC)\n    \
     Argument 1: Unable to coerce type STRING to expected type BIGNUMERIC at [1:8]";

#[test]
fn a_window_rule_still_answers_when_the_signature_matches() {
    assert_ordering(&[
        agrees(
            "SELECT RANK() OVER () FROM UNNEST([1]) AS x",
            "Window ORDER BY is required for analytic function rank at [1:20]",
        ),
        agrees(
            "SELECT RANK() OVER (ORDER BY x ROWS BETWEEN 1 PRECEDING AND CURRENT ROW) \
                  FROM UNNEST([1]) AS x",
            "Window framing clause is not allowed for analytic function rank at [1:32]",
        ),
        agrees(
            "SELECT PERCENTILE_CONT(DISTINCT x, 0) OVER (ORDER BY x) \
                  FROM UNNEST([1.0]) AS x",
            "Window ORDER BY is not allowed for analytic function percentile_cont \
                   at [1:45]",
        ),
        agrees(
            "SELECT RANK() OVER (PARTITION BY nosuchcol) FROM UNNEST([1]) AS x",
            "Window ORDER BY is required for analytic function rank at [1:20]",
        ),
        agrees(
            "SELECT RANK() OVER (PARTITION BY CAST(NULL AS JSON)) FROM UNNEST([1]) AS x",
            "Window ORDER BY is required for analytic function rank at [1:20]",
        ),
        agrees(
            "SELECT SUM(DISTINCT x) OVER (ORDER BY x) FROM UNNEST([1]) AS x",
            "Window ORDER BY is not allowed if DISTINCT is specified at [1:30]",
        ),
        agrees(
            "SELECT PERCENTILE_DISC(DISTINCT 'a', 0) OVER (ORDER BY x) \
                  FROM UNNEST([1.0]) AS x",
            "Window ORDER BY is not allowed for analytic function percentile_disc \
                   at [1:47]",
        ),
    ]);
}

#[test]
fn an_options_entry_checks_its_name_then_its_value_then_the_operator() {
    assert_ordering(&[
        agrees(
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) \
                  OPTIONS(zzz_not_an_option = nosuchcolumn)",
            "Unknown option: zzz_not_an_option at [1:56]",
        ),
        agrees(
            "ALTER TABLE sq_scratch.sweep SET OPTIONS(zzz_not_an_option += ['a'])",
            "Unknown option: zzz_not_an_option at [1:42]",
        ),
        agrees(
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(description += ['a'])",
            "Option description value has type ARRAY<STRING> which cannot be coerced to \
                   expected type STRING at [1:71]",
        ),
        agrees(
            "ALTER TABLE sq_scratch.sweep SET OPTIONS(description += 'a')",
            "Operators '+=' and '-=' are not allowed for option description at [1:42]",
        ),
        agrees(
            "ALTER TABLE sq_scratch.nosuchtable_zz SET OPTIONS(zzz_not_an_option = 1)",
            "Unknown option: zzz_not_an_option at [1:51]",
        ),
    ]);
}

macro_rules! mr {
    ($options:literal) => {
        concat!(
            "SELECT * FROM (SELECT 1 AS id) MATCH_RECOGNIZE(ORDER BY id MEASURES max(id) AS m ",
            "PATTERN (A) DEFINE A AS true OPTIONS(",
            $options,
            "))"
        )
    };
}

#[test]
fn a_match_recognize_option_clears_the_shared_funnel_before_its_own_checks_run() {
    assert_ordering(&[
        agrees(
            mr!("use_longest_match += 1"),
            "Option use_longest_match value has type INT64 which cannot be coerced to \
                   expected type BOOL at [1:140]",
        ),
        agrees(
            mr!("use_longest_match = foo"),
            "Option use_longest_match value has type STRING which cannot be coerced to \
                   expected type BOOL at [1:139]",
        ),
        agrees(
            mr!("nosuchopt = 1 + 'a'"),
            "Unknown option: nosuchopt at [1:119]",
        ),
        agrees(
            mr!("nosuchopt += 1"),
            "Unknown option: nosuchopt at [1:119]",
        ),
        agrees(
            mr!("description += ['a']"),
            "Unknown option: description at [1:119]",
        ),
        agrees(
            mr!("use_longest_match += true"),
            "Operators '+=' and '-=' are not allowed for option use_longest_match at [1:119]",
        ),
        agrees(
            mr!("use_longest_match = true, use_longest_match = false"),
            "MATCH_RECOGNIZE option `use_longest_match` cannot be specified multiple times \
                   at [1:145]",
        ),
        agrees(
            mr!("use_longest_match = true, use_longest_match = 1"),
            "Option use_longest_match value has type INT64 which cannot be coerced to \
                   expected type BOOL at [1:165]",
        ),
        agrees(
            mr!("use_longest_match = 1, use_longest_match = true"),
            "Option use_longest_match value has type INT64 which cannot be coerced to \
                   expected type BOOL at [1:139]",
        ),
        agrees(
            mr!("use_longest_match = true, nosuchopt = 1"),
            "Unknown option: nosuchopt at [1:145]",
        ),
        agrees(
            mr!("nosuchopt = 1, use_longest_match = true"),
            "Unknown option: nosuchopt at [1:119]",
        ),
        agrees(
            mr!("use_longest_match = true, use_longest_match += true"),
            "Operators '+=' and '-=' are not allowed for option use_longest_match at [1:145]",
        ),
        agrees(
            mr!("use_longest_match = NULL"),
            "MATCH_RECOGNIZE option `use_longest_match` cannot be NULL at [1:119]",
        ),
        agrees(
            mr!("use_longest_match = NULL, use_longest_match = false"),
            "MATCH_RECOGNIZE option `use_longest_match` cannot be NULL at [1:119]",
        ),
        agrees(
            mr!("use_longest_match = false, use_longest_match = NULL"),
            "MATCH_RECOGNIZE option `use_longest_match` cannot be specified multiple times \
                   at [1:146]",
        ),
        agrees(
            mr!("use_longest_match = true IS NOT NULL"),
            "MATCH_RECOGNIZE option `use_longest_match` requires a boolean literal or \
                   parameter at [1:119]",
        ),
        agrees(
            mr!("use_longest_match = (SELECT true)"),
            "MATCH_RECOGNIZE option `use_longest_match` requires a boolean literal or \
                   parameter at [1:119]",
        ),
        agrees(
            mr!("use_longest_match = COUNT(*)"),
            "Aggregate function COUNT(*) not allowed in option at [1:139]",
        ),
        agrees(
            mr!("use_longest_match = nosuchcolumn.field"),
            "Unrecognized name: nosuchcolumn at [1:139]",
        ),
        agrees(
            mr!("use_longest_match = CAST(1 AS BOOL), use_longest_match = true"),
            "MATCH_RECOGNIZE option `use_longest_match` cannot be specified multiple times \
                   at [1:156]",
        ),
        agrees(
            mr!("use_longest_match += nosuchcolumn.field"),
            "Unrecognized name: nosuchcolumn at [1:140]",
        ),
        agrees(
            mr!("use_longest_match = true, use_longest_match = (SELECT true)"),
            "MATCH_RECOGNIZE option `use_longest_match` cannot be specified multiple times \
                   at [1:145]",
        ),
        agrees(
            mr!("use_longest_match = (SELECT true), use_longest_match = true"),
            "MATCH_RECOGNIZE option `use_longest_match` requires a boolean literal or \
                   parameter at [1:119]",
        ),
    ]);
}

const MATCH_RECOGNIZE_UNREACHABLE_PROBES: &[Case] = &[
    agrees(mr!("nosuchopt = 1"), "Unknown option: nosuchopt at [1:119]"),
    agrees(
        mr!("description = 'a'"),
        "Unknown option: description at [1:119]",
    ),
    agrees(
        mr!("`use longest match` = 1"),
        "Unknown option: `use longest match` at [1:119]",
    ),
    agrees(
        mr!("USE_LONGEST_MATCH = 1"),
        "Option USE_LONGEST_MATCH value has type INT64 which cannot be coerced to expected \
               type BOOL at [1:139]",
    ),
    agrees(
        mr!("use_longest_match = 1"),
        "Option use_longest_match value has type INT64 which cannot be coerced to expected \
               type BOOL at [1:139]",
    ),
    agrees(
        mr!("use_longest_match = 'a'"),
        "Option use_longest_match value has type STRING which cannot be coerced to expected \
               type BOOL at [1:139]",
    ),
    agrees(
        mr!("use_longest_match = ['a']"),
        "Option use_longest_match value has type ARRAY<STRING> which cannot be coerced to \
               expected type BOOL at [1:139]",
    ),
    agrees(
        mr!("use_longest_match = STRUCT(1 AS a)"),
        "Option use_longest_match value has type STRUCT<a INT64> which cannot be coerced to \
               expected type BOOL at [1:139]",
    ),
];

#[test]
fn the_funnel_leaves_two_of_upstreams_match_recognize_option_sentences_unreachable() {
    assert_ordering(MATCH_RECOGNIZE_UNREACHABLE_PROBES);
    for case in MATCH_RECOGNIZE_UNREACHABLE_PROBES {
        for sentence in [
            "Unrecognized MATCH_RECOGNIZE option",
            "requires a boolean value, but found",
        ] {
            assert!(
                !case.port.contains(sentence),
                "\n`{}`\n  is pinned to `{}`, which is `{sentence}`.\n\
                 The funnel BigQuery runs ahead of upstream's loop declares one name here and \
                 types it BOOL, so an unknown name is spent on `Unknown option:` and a non-BOOL \
                 value on `Option <n> value has type … which cannot be coerced …` first. Eight \
                 further names measured inside a MATCH_RECOGNIZE OPTIONS list on 2026-07-31 all \
                 answered `Unknown option:`.",
                case.sql,
                case.port,
            );
        }
    }
}

#[test]
fn a_group_by_item_naming_a_select_alias_validates_before_it_reads_the_path() {
    assert_ordering(&[
        agrees(
            "SELECT SUM(x) AS s FROM (SELECT 1 AS x, 2 AS y) GROUP BY s.a",
            "Column s contains an aggregation function, which is not allowed in \
                   GROUP BY at [1:58]",
        ),
        agrees(
            "SELECT ROW_NUMBER() OVER () AS r FROM (SELECT 1 AS x, 2 AS y) GROUP BY r.a",
            "Column r contains an analytic function, which is not allowed in \
                   GROUP BY at [1:72]",
        ),
        agrees(
            "SELECT y AS s FROM (SELECT 1 AS x, 2 AS y) GROUP BY s.a",
            "Cannot GROUP BY field references from SELECT list alias s at [1:53]",
        ),
        agrees(
            "SELECT SUM(x GROUP BY y) OVER () AS r FROM (SELECT 1 AS x, 2 AS y) GROUP BY r",
            "Column r contains a GROUP BY modifier, which is not allowed in \
                   GROUP BY at [1:77]",
        ),
        agrees(
            "SELECT ROW_NUMBER() OVER () AS r, y FROM (SELECT 1 AS x, 2 AS y) \
                  GROUP BY y HAVING r > 0",
            "Column r contains an analytic function, which is not allowed in \
                   HAVING clause at [1:84]",
        ),
    ]);
}

#[test]
fn a_struct_constructor_grouping_key_answers_where_the_key_resolves() {
    const THE_SERVICE_ANSWERS_IT_LAST: &str = "the service raises its unpositioned struct \
         grouping refusal only once the rest of the query has resolved, so every positioned \
         error outranks it; this analyzer raises it where the key resolves.";
    const STRUCT_KEY: &str =
        "Struct constructors are not supported within group by keys of type STRUCT.";
    assert_ordering(&[
        agrees(
            "SELECT k FROM (SELECT 1 k) GROUP BY STRUCT(k AS f), k",
            STRUCT_KEY,
        ),
        diverges(
            "SELECT STRUCT(k AS f) FROM (SELECT 1 k) GROUP BY STRUCT(k AS f)",
            STRUCT_KEY,
            "SELECT list expression references column k which is neither grouped nor \
                   aggregated at [1:15]",
            THE_SERVICE_ANSWERS_IT_LAST,
        ),
        diverges(
            "SELECT COUNT(*) FROM (SELECT 1 k) GROUP BY STRUCT(k AS f) HAVING COUNT(z) > 0",
            STRUCT_KEY,
            "Unrecognized name: z at [1:72]",
            THE_SERVICE_ANSWERS_IT_LAST,
        ),
        diverges(
            "SELECT STRUCT(x AS f) AS s, COUNT(*) AS n FROM (SELECT 1 x) GROUP BY STRUCT(x AS f) \
             HAVING COUNT(*) > 0",
            STRUCT_KEY,
            "SELECT list expression references column x which is neither grouped nor \
                   aggregated at [1:15]",
            THE_SERVICE_ANSWERS_IT_LAST,
        ),
        diverges(
            "SELECT STRUCT(x AS f) AS s, COUNT(*) AS n FROM (SELECT 1 x) GROUP BY STRUCT(x AS f) \
             ORDER BY n",
            STRUCT_KEY,
            "SELECT list expression references column x which is neither grouped nor \
                   aggregated at [1:15]",
            THE_SERVICE_ANSWERS_IT_LAST,
        ),
        diverges(
            "SELECT SAFE.LENGTH('a'), (SELECT COUNT(*) FROM UNNEST([1]) z GROUP BY STRUCT(z AS a))",
            STRUCT_KEY,
            "SAFE with function length is not supported.",
            "the service answers the struct grouping refusal and a SAFE call in written order, \
             as it does for a key in a called function's body; this analyzer raises the struct \
             refusal where the key resolves, and for a called body ahead of every SAFE call.",
        ),
    ]);
}

#[test]
fn a_value_table_rule_stands_behind_the_call_rules_and_ahead_of_the_ddl_field_rule() {
    assert_ordering(&[
        agrees(
            "SELECT AS VALUE SAFE.SUM(x) FROM t",
            "SAFE is unsupported with aggregate function sum",
        ),
        agrees(
            "SELECT AS VALUE COUNT(DISTINCT STRUCT(x AS a)) FROM t",
            "Aggregate functions with DISTINCT cannot be used with arguments of \
                   type STRUCT",
        ),
        agrees(
            "SELECT AS VALUE BIT_AND(DISTINCT x) OVER () FROM t",
            "Analytic function bit_and does not support DISTINCT.",
        ),
        agrees(
            "CREATE TABLE tt AS SELECT AS STRUCT 1",
            "CREATE TABLE AS SELECT AS [VALUE|STRUCT] is unsupported",
        ),
        agrees(
            "CREATE TABLE tt AS SELECT AS STRUCT SAFE.SUM(x) AS a FROM t",
            "CREATE TABLE AS SELECT AS [VALUE|STRUCT] is unsupported",
        ),
        agrees(
            "CREATE TABLE tt OPTIONS(description='a', description='b') \
                  AS SELECT AS STRUCT 1 AS a",
            "CREATE TABLE AS SELECT AS [VALUE|STRUCT] is unsupported",
        ),
    ]);
}

const DDL_COLLATION: &str = "Collation 'binary' is unsupported.";
const CALL_COLLATION: &str = "Collation 'binary' in collate function is not supported.";

#[test]
fn a_ddl_collation_name_answers_after_six_shape_rules_and_before_five_naming_ones() {
    assert_ordering(&[
        agrees(
            "CREATE TABLE sq_scratch.zz_w39 AS SELECT AS VALUE COLLATE('a','binary')",
            "CREATE TABLE AS SELECT AS [VALUE|STRUCT] is unsupported",
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_w39 AS SELECT COLLATE(name,'binary') AS x \
                  FROM sq_scratch.gt_person TABLESAMPLE RESERVOIR (1 ROWS)",
            "Unsupported sampling method RESERVOIR for TABLESAMPLE.",
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_w39 (x STRING COLLATE 'binary') CLUSTER BY UPPER(x)",
            "Entries in the CLUSTER BY clause must be column names",
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_w39 (x STRING COLLATE 'binary', PRIMARY KEY (x))",
            "Enforcement of primary keys is not supported",
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_w39 (x STRING COLLATE 'binary') \
                  OPTIONS(use_longest_match = true)",
            "Unsupported option 'use_longest_match' in table OPTIONS",
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_w39 (x STRING COLLATE 'binary') \
                  OPTIONS(require_partition_filter = true)",
            "require_partition_filter value in table OPTIONS is only supported for \
                   a CREATE TABLE statement with a PARTITION BY clause",
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_w39 (x STRING COLLATE 'binary', \
                  y ARRAY<INT64> NOT NULL)",
            "NOT NULL cannot be applied to ARRAY field 'y'. NULL arrays are always \
                   stored as an empty array.",
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_w39 (x STRING COLLATE 'binary', `bad!name` INT64)",
            DDL_COLLATION,
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_w39 (x STRING COLLATE 'binary', _partition_zz INT64)",
            DDL_COLLATION,
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_w39 (x STRING COLLATE 'binary') CLUSTER BY x, x",
            DDL_COLLATION,
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_w39 (x STRING COLLATE 'binary', y BYTES) \
                  CLUSTER BY y",
            DDL_COLLATION,
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_w39 (a STRING COLLATE 'binary', b STRING, \
                  c STRING, d STRING, e STRING) CLUSTER BY a, b, c, d, e",
            DDL_COLLATION,
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_w39 (x STRING COLLATE 'binary', \
                  PRIMARY KEY () NOT ENFORCED)",
            DDL_COLLATION,
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_w39 AS SELECT COLLATE(name,'binary') AS x \
                  FROM sq_scratch.gt_person TABLESAMPLE SYSTEM (10 ROWS)",
            DDL_COLLATION,
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_w39 AS SELECT SAFE.COUNT(*) AS c, \
                  COLLATE('a','binary') AS x FROM (SELECT 1 AS y)",
            DDL_COLLATION,
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_w39 AS SELECT ARRAY_AGG(DISTINCT y) OVER () AS a, \
                  COLLATE('b','binary') AS x FROM (SELECT 1 AS y)",
            DDL_COLLATION,
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_w39 (x STRING COLLATE 'und:ci', \
                  y STRING COLLATE 'binary') CLUSTER BY x",
            DDL_COLLATION,
        ),
    ]);
}

#[test]
fn a_collate_calls_name_answers_after_the_ddl_rules_and_before_the_query_naming_rules() {
    assert_ordering(&[
        agrees(
            "SELECT COLLATE(name,'binary') FROM sq_scratch.gt_person \
                  TABLESAMPLE SYSTEM (10 ROWS)",
            "Units for SYSTEM sampling must be PERCENT.",
        ),
        agrees(
            "SELECT SAFE.COUNT(*), COLLATE('a','binary') FROM (SELECT 1 AS x)",
            "SAFE is unsupported with aggregate function $count_star",
        ),
        agrees(
            "SELECT COUNT(DISTINCT s), COLLATE('a','binary') \
                  FROM (SELECT STRUCT(1 AS a) AS s)",
            "Aggregate functions with DISTINCT cannot be used with arguments of \
                   type STRUCT",
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_w39 (`bad!name` STRING) \
                  AS SELECT 'a' AS `bad!name` FROM (SELECT COLLATE('b','binary') AS c)",
            "Illegal field name: bad!name",
        ),
        agrees("SELECT AS VALUE COLLATE('a','binary')", CALL_COLLATION),
        agrees("SELECT COLLATE('a','binary') AS `bad!name`", CALL_COLLATION),
        agrees(
            "SELECT ARRAY_AGG(DISTINCT y) OVER (), COLLATE('a','binary') \
                  FROM (SELECT 1 AS y)",
            CALL_COLLATION,
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_w39 (x BYTES) CLUSTER BY x \
                  AS SELECT CAST('a' AS BYTES) AS x FROM (SELECT COLLATE('b','binary') AS c)",
            CALL_COLLATION,
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_w39 (_partition_zz STRING) \
                  AS SELECT 'a' AS _partition_zz FROM (SELECT COLLATE('b','binary') AS c)",
            CALL_COLLATION,
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_w39 (x STRING, PRIMARY KEY () NOT ENFORCED) \
                  AS SELECT 'a' AS x FROM (SELECT COLLATE('b','binary') AS c)",
            CALL_COLLATION,
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_w39 (x STRING COLLATE 'aa') \
                  AS SELECT COLLATE('b','bb') AS x FROM (SELECT COLLATE('c','cc') AS z)",
            "Collation 'aa' is unsupported.",
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_w39 (x STRING) \
                  AS SELECT COLLATE('a','binary') AS x FROM (SELECT 1)",
            CALL_COLLATION,
        ),
    ]);
}

const RESERVED_PARTITION: &str = "Invalid field name \"_partition_zz\". Field names are not \
    allowed to start with the (case-insensitive) prefixes _PARTITION, _TABLE_, _FILE_, \
    _ROW_TIMESTAMP, __ROOT__, _COLIDENTIFIER, and __DREMEL_PK_MERGED_STRUCT_";
const ILLEGAL_FIELD: &str = "Illegal field name: bad!name";
const VIEW_VALUE_TABLE: &str = "CREATE VIEW AS SELECT AS [VALUE|STRUCT] is unsupported";
const CTAS_VALUE_TABLE: &str = "CREATE TABLE AS SELECT AS [VALUE|STRUCT] is unsupported";
const RESERVOIR: &str = "Unsupported sampling method RESERVOIR for TABLESAMPLE.";
const AGGREGATION_THRESHOLD: &str = "SELECT WITH AGGREGATION_THRESHOLD must query at least one \
    table with privacy policy or specify threshold and privacy_unit_column options.";

#[test]
fn a_collate_call_reaching_no_output_column_is_exempt_inside_a_stored_view_body() {
    assert_ordering(&[
        agrees(
            "SELECT 1 AS x FROM (SELECT COLLATE('a','binary') AS c)",
            CALL_COLLATION,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v AS \
                  SELECT 1 AS x FROM (SELECT COLLATE('a','binary') AS c)",
            ACCEPTED_OUTRIGHT,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT LENGTH(COLLATE('a','binary')) AS x",
            ACCEPTED_OUTRIGHT,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v AS \
                  SELECT 1 AS x FROM (SELECT 1 AS y) WHERE COLLATE('a','binary') = 'z'",
            ACCEPTED_OUTRIGHT,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT COLLATE('a','binary') AS x",
            DDL_COLLATION,
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_x22_t AS \
                  SELECT 1 AS x FROM (SELECT COLLATE('a','binary') AS c)",
            CALL_COLLATION,
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_x22_t AS \
                  SELECT 1 AS x FROM (SELECT 1 AS y) WHERE COLLATE('a','binary') = 'z'",
            CALL_COLLATION,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v AS \
                  SELECT AS VALUE STRUCT(1 AS a) FROM (SELECT COLLATE('a','binary') AS c)",
            VIEW_VALUE_TABLE,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v AS \
                  SELECT name AS x FROM sq_scratch.gt_person TABLESAMPLE RESERVOIR (1 ROWS), \
                  (SELECT COLLATE('a','binary') AS c)",
            RESERVOIR,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v AS \
                  SELECT COLLATE('a','aa') AS x FROM (SELECT COLLATE('b','bb') AS c)",
            "Collation 'aa' is unsupported.",
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v AS \
                  SELECT 1 AS `bad!name` FROM (SELECT COLLATE('a','binary') AS c)",
            ILLEGAL_FIELD,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v (`bad!name`) AS \
                  SELECT 1 AS x FROM (SELECT COLLATE('a','binary') AS c)",
            ILLEGAL_FIELD,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v AS \
                  SELECT WITH AGGREGATION_THRESHOLD COUNT(*) AS c \
                  FROM (SELECT 1 AS uid, COLLATE('a','binary') AS z)",
            AGGREGATION_THRESHOLD,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v AS \
                  SELECT 1 AS _partition_zz FROM (SELECT COLLATE('a','binary') AS c)",
            RESERVED_PARTITION,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v (_partition_zz) AS \
                  SELECT 1 AS x FROM (SELECT COLLATE('a','binary') AS c)",
            RESERVED_PARTITION,
        ),
    ]);
}

#[test]
fn inside_a_stored_view_body_only_reservoir_is_an_unsupported_sampling_method() {
    const BERNOULLI: &str = "Unsupported sampling method BERNOULLI for TABLESAMPLE.";
    const ZZBOGUS: &str = "Unsupported sampling method ZZBOGUS for TABLESAMPLE.";
    const POISSON: &str = "Unsupported sampling method POISSON for TABLESAMPLE.";
    const RESERVOIR_TRAILS_THE_VALUE_TABLE_RULE: &str = "the service refuses RESERVOIR ahead of \
         the DDL value-table sentence and every other sampling method behind it, while \
         `validate` runs `ddl_value_table` before the single `tablesample_method`. At POISSON \
         the same statement answers `CREATE TABLE AS SELECT AS [VALUE|STRUCT] is unsupported`. \
         On a materialized view the service answers `Materialized view query cannot use \
         TABLESAMPLE operator.`, so a materialized view body is exempt from nothing.";
    assert_ordering(&[
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v AS \
                  SELECT name AS x FROM sq_scratch.gt_person TABLESAMPLE SYSTEM (10 PERCENT)",
            ACCEPTED_OUTRIGHT,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v AS \
                  SELECT name AS x FROM sq_scratch.gt_person TABLESAMPLE reservoir (1 ROWS)",
            RESERVOIR,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v AS \
                  SELECT name AS x FROM sq_scratch.gt_person TABLESAMPLE ReSeRvOiR (1 ROWS)",
            RESERVOIR,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT name AS _partition_zz \
                  FROM sq_scratch.gt_person TABLESAMPLE RESERVOIR (1 ROWS)",
            RESERVOIR,
        ),
        agrees(
            "SELECT name AS x FROM sq_scratch.gt_person TABLESAMPLE BERNOULLI (10 PERCENT)",
            BERNOULLI,
        ),
        agrees(
            "SELECT name AS x FROM sq_scratch.gt_person TABLESAMPLE ZZBOGUS (10 PERCENT)",
            ZZBOGUS,
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_x22_t AS SELECT name AS x \
                  FROM sq_scratch.gt_person TABLESAMPLE BERNOULLI (10 PERCENT)",
            BERNOULLI,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT x \
                  FROM (SELECT name AS x FROM sq_scratch.gt_person) \
                  TABLESAMPLE RESERVOIR (1 ROWS)",
            RESERVOIR,
        ),
        agrees(
            "SELECT name AS x FROM sq_scratch.gt_person TABLESAMPLE POISSON (10 PERCENT)",
            POISSON,
        ),
        agrees(
            "SELECT name AS x FROM sq_scratch.gt_person TABLESAMPLE zz_bogus (10 PERCENT)",
            "Unsupported sampling method ZZ_BOGUS for TABLESAMPLE.",
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT name AS x \
                  FROM sq_scratch.gt_person TABLESAMPLE BERNOULLI (10 PERCENT)",
            ACCEPTED_OUTRIGHT,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT name AS x \
                  FROM sq_scratch.gt_person TABLESAMPLE ZZBOGUS (10 PERCENT)",
            ACCEPTED_OUTRIGHT,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT name AS x \
                  FROM sq_scratch.gt_person TABLESAMPLE POISSON (10 PERCENT)",
            ACCEPTED_OUTRIGHT,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT name AS x \
                  FROM sq_scratch.gt_person TABLESAMPLE reservoir_zz (1 ROWS)",
            ACCEPTED_OUTRIGHT,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT name AS x \
                  FROM sq_scratch.gt_person TABLESAMPLE zzreservoir (1 ROWS)",
            ACCEPTED_OUTRIGHT,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT x \
                  FROM (SELECT name AS x FROM sq_scratch.gt_person) \
                  TABLESAMPLE BERNOULLI (10 PERCENT)",
            ACCEPTED_OUTRIGHT,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT name AS _partition_zz \
                  FROM sq_scratch.gt_person TABLESAMPLE BERNOULLI (10 PERCENT)",
            RESERVED_PARTITION,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v OPTIONS(use_longest_match = true) \
                  AS SELECT name AS x FROM sq_scratch.gt_person \
                  TABLESAMPLE BERNOULLI (10 PERCENT)",
            "Unsupported option 'use_longest_match' in table OPTIONS",
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT AS VALUE STRUCT(name AS a) \
                  FROM sq_scratch.gt_person TABLESAMPLE BERNOULLI (10 PERCENT)",
            VIEW_VALUE_TABLE,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT COLLATE(name,'binary') AS x \
                  FROM sq_scratch.gt_person TABLESAMPLE BERNOULLI (10 PERCENT)",
            DDL_COLLATION,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT COLLATE(name,'aa') AS x \
                  FROM sq_scratch.gt_person TABLESAMPLE BERNOULLI (10 PERCENT)",
            "Collation 'aa' is unsupported.",
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT name AS `bad!name` \
                  FROM sq_scratch.gt_person TABLESAMPLE BERNOULLI (10 PERCENT)",
            ILLEGAL_FIELD,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT WITH AGGREGATION_THRESHOLD \
                  COUNT(*) AS c FROM sq_scratch.gt_person TABLESAMPLE BERNOULLI (10 PERCENT)",
            AGGREGATION_THRESHOLD,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT SAFE.COUNT(*) AS c \
                  FROM sq_scratch.gt_person TABLESAMPLE BERNOULLI (10 PERCENT)",
            ACCEPTED_OUTRIGHT,
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_x22_t AS SELECT AS VALUE name \
                  FROM sq_scratch.gt_person TABLESAMPLE POISSON (10 PERCENT)",
            CTAS_VALUE_TABLE,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT COLLATE(name,'binary') AS x \
                  FROM sq_scratch.gt_person TABLESAMPLE RESERVOIR (1 ROWS)",
            RESERVOIR,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT name AS `bad!name` \
                  FROM sq_scratch.gt_person TABLESAMPLE RESERVOIR (1 ROWS)",
            RESERVOIR,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT WITH AGGREGATION_THRESHOLD \
                  COUNT(*) AS c FROM sq_scratch.gt_person TABLESAMPLE RESERVOIR (1 ROWS)",
            RESERVOIR,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT SAFE.COUNT(*) AS c \
                  FROM sq_scratch.gt_person TABLESAMPLE RESERVOIR (1 ROWS)",
            RESERVOIR,
        ),
        diverges(
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT AS VALUE STRUCT(name AS a) \
                FROM sq_scratch.gt_person TABLESAMPLE RESERVOIR (1 ROWS)",
            VIEW_VALUE_TABLE,
            RESERVOIR,
            RESERVOIR_TRAILS_THE_VALUE_TABLE_RULE,
        ),
        diverges(
            "CREATE TABLE sq_scratch.zz_x22_t AS SELECT AS VALUE name \
                FROM sq_scratch.gt_person TABLESAMPLE RESERVOIR (1 ROWS)",
            CTAS_VALUE_TABLE,
            RESERVOIR,
            RESERVOIR_TRAILS_THE_VALUE_TABLE_RULE,
        ),
    ]);
}

#[test]
fn a_temp_view_body_is_exempt_from_the_whole_pass_and_from_nothing_at_the_service() {
    const NOTHING_IS_EXEMPT_THERE: &str = "`validate` returns early for \
         `creates_a_temporary_object`, so a temp view body reaches no rule of the pass, and the \
         service exempts it from none: RESERVOIR answers `Unsupported sampling method RESERVOIR \
         for TABLESAMPLE.` while SYSTEM and BERNOULLI answer `CREATE TEMP VIEW is \
         unsupported`.";
    assert_ordering(&[
        diverges(
            "CREATE TEMP VIEW sq_scratch.zz_x22_v AS SELECT name AS x \
                FROM sq_scratch.gt_person TABLESAMPLE RESERVOIR (1 ROWS)",
            ACCEPTED_OUTRIGHT,
            RESERVOIR,
            NOTHING_IS_EXEMPT_THERE,
        ),
        diverges(
            "CREATE TEMP VIEW sq_scratch.zz_x22_v AS SELECT name AS x \
                FROM sq_scratch.gt_person TABLESAMPLE SYSTEM (10 PERCENT)",
            ACCEPTED_OUTRIGHT,
            "CREATE TEMP VIEW is unsupported",
            NOTHING_IS_EXEMPT_THERE,
        ),
        diverges(
            "CREATE TEMP VIEW sq_scratch.zz_x22_v AS SELECT name AS x \
                FROM sq_scratch.gt_person TABLESAMPLE BERNOULLI (10 PERCENT)",
            ACCEPTED_OUTRIGHT,
            "CREATE TEMP VIEW is unsupported",
            NOTHING_IS_EXEMPT_THERE,
        ),
    ]);
}

#[test]
fn all_four_tablesample_shape_sentences_stand_down_in_a_stored_view_body() {
    const UNITS: &str = "Units for SYSTEM sampling must be PERCENT.";
    const REPEATABLE: &str = "REPEATABLE clause is unsupported.";
    const WEIGHT: &str = "WITH WEIGHT is unsupported with TABLESAMPLE.";
    const BASE_TABLES: &str = "TABLESAMPLE SYSTEM can only be applied directly to base tables.";
    assert_ordering(&[
        agrees(
            "SELECT name AS x FROM sq_scratch.gt_person TABLESAMPLE SYSTEM (10 ROWS)",
            UNITS,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v AS \
                  SELECT name AS x FROM sq_scratch.gt_person TABLESAMPLE SYSTEM (10 ROWS)",
            ACCEPTED_OUTRIGHT,
        ),
        agrees(
            "SELECT name AS x FROM sq_scratch.gt_person \
                  TABLESAMPLE SYSTEM (10 PERCENT) REPEATABLE (1)",
            REPEATABLE,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT name AS x FROM sq_scratch.gt_person \
                  TABLESAMPLE SYSTEM (10 PERCENT) REPEATABLE (1)",
            ACCEPTED_OUTRIGHT,
        ),
        agrees(
            "SELECT name AS x FROM sq_scratch.gt_person \
                  TABLESAMPLE SYSTEM (10 PERCENT) WITH WEIGHT",
            WEIGHT,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT name AS x FROM sq_scratch.gt_person \
                  TABLESAMPLE SYSTEM (10 PERCENT) WITH WEIGHT",
            ACCEPTED_OUTRIGHT,
        ),
        agrees(
            "SELECT x FROM (SELECT 1 AS x) TABLESAMPLE SYSTEM (10 PERCENT)",
            BASE_TABLES,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v AS \
                  SELECT x FROM (SELECT 1 AS x) TABLESAMPLE SYSTEM (10 PERCENT)",
            ACCEPTED_OUTRIGHT,
        ),
        agrees(
            "SELECT name AS x FROM sq_scratch.gt_person TABLESAMPLE RESERVOIR (1 ROWS)",
            RESERVOIR,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v AS \
                  SELECT name AS x FROM sq_scratch.gt_person TABLESAMPLE RESERVOIR (1 ROWS)",
            RESERVOIR,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT name AS x FROM sq_scratch.gt_person \
                  TABLESAMPLE RESERVOIR (10 PERCENT) WITH WEIGHT",
            RESERVOIR,
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_x22_t AS \
                  SELECT name AS x FROM sq_scratch.gt_person TABLESAMPLE SYSTEM (10 ROWS)",
            UNITS,
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_x22_t AS \
                  SELECT x FROM (SELECT 1 AS x) TABLESAMPLE SYSTEM (10 PERCENT)",
            BASE_TABLES,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT AS VALUE STRUCT(name AS a) \
                  FROM sq_scratch.gt_person TABLESAMPLE SYSTEM (10 ROWS)",
            VIEW_VALUE_TABLE,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT COLLATE(name,'binary') AS x \
                  FROM sq_scratch.gt_person TABLESAMPLE SYSTEM (10 ROWS)",
            DDL_COLLATION,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT name AS `bad!name` \
                  FROM sq_scratch.gt_person TABLESAMPLE SYSTEM (10 ROWS)",
            ILLEGAL_FIELD,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT WITH AGGREGATION_THRESHOLD \
                  COUNT(*) AS c FROM sq_scratch.gt_person TABLESAMPLE SYSTEM (10 ROWS)",
            AGGREGATION_THRESHOLD,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT name AS _partition_zz \
                  FROM sq_scratch.gt_person TABLESAMPLE SYSTEM (10 ROWS)",
            RESERVED_PARTITION,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT 1 AS x FROM sq_scratch.gt_person \
                  TABLESAMPLE SYSTEM (10 ROWS), (SELECT COLLATE('a','binary') AS c)",
            ACCEPTED_OUTRIGHT,
        ),
    ]);
}

#[test]
fn a_resolver_gate_reading_the_annotation_answers_before_the_collation_name_does() {
    assert_ordering(&[
        agrees(
            "SELECT 1 FROM (SELECT COLLATE('a','und:ci') AS k) a \
                  JOIN (SELECT COLLATE('b','binary') AS k) b USING (k)",
            "Column 'k' in USING has types that do not support equality comparison: \
                   STRING at [1:103]",
        ),
        agrees(
            "SELECT 1 FROM (SELECT COLLATE('a','en:ci') AS k) a \
                  JOIN (SELECT COLLATE('b','fr:ci') AS k) b USING (k)",
            "Column 'k' in USING has types that do not support equality comparison: \
                   STRING at [1:101]",
        ),
        agrees(
            "SELECT 1 FROM (SELECT COLLATE('a','binary') AS k) a \
                  JOIN (SELECT COLLATE('b','binary') AS k) b USING (k)",
            CALL_COLLATION,
        ),
        agrees(
            "SELECT COLLATE('a','binary') = COLLATE('b','und:ci')",
            "Collation conflict: \"und:ci\" vs. \"binary\". Collation on argument 2 \
                   (\"und:ci\") in function = is not compatible with other arguments at [1:8]",
        ),
        agrees(
            "SELECT CONCAT(COLLATE('a','en:ci'), COLLATE('b','fr:ci'))",
            "Collation conflict: \"fr:ci\" vs. \"en:ci\". Collation on argument 2 \
                   (\"fr:ci\") in function CONCAT is not compatible with other arguments \
                   at [1:8]",
        ),
        agrees(
            "SELECT COLLATE('a','en:ci') AS k UNION ALL SELECT COLLATE('b','fr:ci')",
            "Collation conflict: \"fr:ci\" vs. \"en:ci\"; in column 1, item 2 of \
                   set operation scan at [1:1]",
        ),
        agrees(
            "SELECT SUM(COLLATE('a','binary'))",
            "No matching signature for aggregate function SUM\n  \
                   Argument types: STRING\n  Signature: SUM(INT64)\n    \
                   Argument 1: Unable to coerce type STRING to expected type INT64\n  \
                   Signature: SUM(FLOAT64)\n    \
                   Argument 1: Unable to coerce type STRING to expected type FLOAT64\n  \
                   Signature: SUM(NUMERIC)\n    \
                   Argument 1: Unable to coerce type STRING to expected type NUMERIC\n  \
                   Signature: SUM(BIGNUMERIC)\n    \
                   Argument 1: Unable to coerce type STRING to expected type BIGNUMERIC\n  \
                   Signature: SUM(INTERVAL)\n    \
                   Argument 1: Unable to coerce type STRING to expected type INTERVAL \
                   at [1:8]",
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_w39 (x STRING COLLATE 'binary', x STRING)",
            "Duplicate column name x in CREATE TABLE at [1:60]",
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_w39 (x INT64 COLLATE 'binary')",
            "COLLATE can only be applied to columns or expressions of type STRING, \
                   but was applied to INT64 at [1:41]",
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_w39 (x STRING COLLATE 'binary') \
                  OPTIONS(zzz_nope = 1)",
            "Unknown option: zzz_nope at [1:68]",
        ),
    ]);
}

#[test]
fn the_last_collation_name_a_ddl_statement_writes_is_the_one_it_names() {
    assert_ordering(&[
        agrees(
            "CREATE TABLE sq_scratch.zz_w39 (x STRING COLLATE 'aa', y STRING COLLATE 'bb', \
                  z STRING COLLATE 'cc')",
            "Collation 'cc' is unsupported.",
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_w39 (x STRING COLLATE 'aa', y STRING COLLATE 'bb') \
                  DEFAULT COLLATE 'cc'",
            "Collation 'cc' is unsupported.",
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_w39 (x STRUCT<a STRING COLLATE 'aa', \
                  b STRING COLLATE 'bb'>)",
            "Collation 'bb' is unsupported.",
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_w39 (x ARRAY<STRING COLLATE 'aa'>)",
            "Collation 'aa' is unsupported.",
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_w39 (x INT64) DEFAULT COLLATE 'binary'",
            DDL_COLLATION,
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_w39 AS SELECT COLLATE('a','aa') AS p, \
                  COLLATE('b','bb') AS q",
            "Collation 'bb' is unsupported.",
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_v39 AS SELECT COLLATE('a','aa') AS p, \
                  COLLATE('b','bb') AS q",
            "Collation 'bb' is unsupported.",
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_w39 AS SELECT STRUCT(COLLATE('a','binary') AS f) AS s",
            DDL_COLLATION,
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_w39 AS SELECT [COLLATE('a','binary')] AS s",
            DDL_COLLATION,
        ),
        agrees(
            "SELECT COLLATE('a','aa'), COLLATE('b','bb'), COLLATE('c','cc')",
            "Collation 'aa' in collate function is not supported.",
        ),
        agrees(
            "SELECT COLLATE(COLLATE('a','aa'), 'bb')",
            "Collation 'bb' in collate function is not supported.",
        ),
        agrees(
            "SELECT COLLATE('b','bb') FROM (SELECT COLLATE('a','aa') AS z)",
            "Collation 'aa' in collate function is not supported.",
        ),
        agrees(
            "SELECT x FROM (SELECT COLLATE('a','aa') AS x) WHERE COLLATE('b','bb') = 'z'",
            "Collation 'aa' in collate function is not supported.",
        ),
        agrees(
            "SELECT (SELECT COLLATE('a','aa')), COLLATE('b','bb')",
            "Collation 'aa' in collate function is not supported.",
        ),
    ]);
}

#[test]
fn tablesamples_method_leads_the_pass_and_its_four_shape_refusals_trail_the_ddl_rules() {
    const UNITS: &str = "Units for SYSTEM sampling must be PERCENT.";
    assert_ordering(&[
        agrees(
            "CREATE TABLE sq_scratch.zz_w39 AS SELECT AS VALUE name \
                  FROM sq_scratch.gt_person TABLESAMPLE SYSTEM (10 ROWS)",
            "CREATE TABLE AS SELECT AS [VALUE|STRUCT] is unsupported",
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_w39 (x STRING) PARTITION BY x \
                  AS SELECT name AS x FROM sq_scratch.gt_person \
                  TABLESAMPLE SYSTEM (10 ROWS)",
            "PARTITION BY expression must be DATE(<timestamp_column>), \
                   DATE(<datetime_column>), \
                   DATETIME_TRUNC(<datetime_column>, DAY/HOUR/MONTH/YEAR), a DATE column, \
                   TIMESTAMP_TRUNC(<timestamp_column>, DAY/HOUR/MONTH/YEAR), \
                   DATE_TRUNC(<date_column>, MONTH/YEAR), or \
                   RANGE_BUCKET(<int64_column>, GENERATE_ARRAY(<int64_value>, \
                   <int64_value>[, <int64_value>]))",
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_w39 CLUSTER BY UPPER(x) \
                  AS SELECT name AS x FROM sq_scratch.gt_person \
                  TABLESAMPLE SYSTEM (10 ROWS)",
            "Entries in the CLUSTER BY clause must be column names",
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_w39 (x STRING, PRIMARY KEY (x)) \
                  AS SELECT name AS x FROM sq_scratch.gt_person \
                  TABLESAMPLE SYSTEM (10 ROWS)",
            "Enforcement of primary keys is not supported",
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_w39 (x STRING) \
                  OPTIONS(use_longest_match = true) \
                  AS SELECT name AS x FROM sq_scratch.gt_person \
                  TABLESAMPLE SYSTEM (10 ROWS)",
            "Unsupported option 'use_longest_match' in table OPTIONS",
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_w39 (x STRING) \
                  OPTIONS(require_partition_filter = true) \
                  AS SELECT name AS x FROM sq_scratch.gt_person \
                  TABLESAMPLE SYSTEM (10 ROWS)",
            "require_partition_filter value in table OPTIONS is only supported for \
                   a CREATE TABLE statement with a PARTITION BY clause",
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_w39 (x STRING, y ARRAY<INT64> NOT NULL) \
                  AS SELECT name AS x, [1] AS y FROM sq_scratch.gt_person \
                  TABLESAMPLE SYSTEM (10 ROWS)",
            "NOT NULL cannot be applied to ARRAY field 'y'. NULL arrays are always \
                   stored as an empty array.",
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_w39 (`bad!name` STRING) \
                  AS SELECT name AS `bad!name` FROM sq_scratch.gt_person \
                  TABLESAMPLE SYSTEM (10 ROWS)",
            "Illegal field name: bad!name",
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_w39 (x STRING, PRIMARY KEY () NOT ENFORCED) \
                  AS SELECT name AS x FROM sq_scratch.gt_person \
                  TABLESAMPLE SYSTEM (10 ROWS)",
            UNITS,
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_w39 (_partition_zz STRING) \
                  AS SELECT name AS _partition_zz FROM sq_scratch.gt_person \
                  TABLESAMPLE SYSTEM (10 ROWS)",
            UNITS,
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_w39 (x BYTES) CLUSTER BY x \
                  AS SELECT CAST(name AS BYTES) AS x FROM sq_scratch.gt_person \
                  TABLESAMPLE SYSTEM (10 ROWS)",
            UNITS,
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_w39 AS SELECT SAFE.COUNT(*) AS c \
                  FROM sq_scratch.gt_person TABLESAMPLE SYSTEM (10 ROWS)",
            UNITS,
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_w39 (`bad!name` STRING) \
                  AS SELECT name AS `bad!name` FROM sq_scratch.gt_person \
                  TABLESAMPLE RESERVOIR (1 ROWS)",
            "Unsupported sampling method RESERVOIR for TABLESAMPLE.",
        ),
        agrees(
            "SELECT name FROM sq_scratch.gt_person TABLESAMPLE SYSTEM (1 PERCENT) \
                  REPEATABLE(1)",
            "REPEATABLE clause is unsupported.",
        ),
        agrees(
            "SELECT name FROM sq_scratch.gt_person TABLESAMPLE SYSTEM (1 PERCENT) \
                  WITH WEIGHT",
            "WITH WEIGHT is unsupported with TABLESAMPLE.",
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_w39 AS SELECT COLLATE(name,'binary') AS x \
                  FROM sq_scratch.gt_person TABLESAMPLE SYSTEM (1 PERCENT) REPEATABLE(1)",
            DDL_COLLATION,
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_w39 AS SELECT COLLATE(name,'binary') AS x \
                  FROM sq_scratch.gt_person TABLESAMPLE SYSTEM (1 PERCENT) WITH WEIGHT",
            DDL_COLLATION,
        ),
    ]);
}

#[test]
fn the_array_is_distinct_rule_trails_the_sampling_and_aggregate_rules_and_leads_the_naming_ones() {
    const REFUSED: &str = "Type ARRAY<DOUBLE> is not supported by ARRAY_IS_DISTINCT function.";
    const DISTINCT_ARRAY: &str = "Aggregate functions with DISTINCT cannot be used with \
        arguments of type ARRAY";
    assert_ordering(&[
        agrees(
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT64>)) \
                  FROM sq_scratch.gt_person TABLESAMPLE RESERVOIR (1 ROWS)",
            "Unsupported sampling method RESERVOIR for TABLESAMPLE.",
        ),
        agrees(
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT64>)) AS a \
                  FROM sq_scratch.gt_person TABLESAMPLE SYSTEM (10 ROWS)",
            "Units for SYSTEM sampling must be PERCENT.",
        ),
        agrees(
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT64>)), SAFE.COUNT(*) \
                  FROM UNNEST([1]) AS x",
            "SAFE is unsupported with aggregate function $count_star",
        ),
        agrees(
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT64>)), COUNT(DISTINCT [1]) \
                  FROM UNNEST([1]) AS x",
            DISTINCT_ARRAY,
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_aid_t3 OPTIONS(use_longest_match = true) \
                  AS SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT64>)) AS a",
            "Unsupported option 'use_longest_match' in table OPTIONS",
        ),
        agrees(
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT64>)), \
                  COLLATE('a', 'binary')",
            REFUSED,
        ),
        agrees(
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT64>)), \
                  ([1] IS DISTINCT FROM [2])",
            REFUSED,
        ),
        agrees(
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT64>)), \
                  ARRAY_AGG(DISTINCT x) OVER () FROM UNNEST([1]) AS x",
            REFUSED,
        ),
        agrees(
            "SELECT AS VALUE ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT64>))",
            REFUSED,
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_aid_t2 AS SELECT \
                  ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT64>)) AS _PARTITIONX",
            REFUSED,
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_aid_t4 CLUSTER BY a, a AS SELECT \
                  ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT64>)) AS a",
            REFUSED,
        ),
    ]);
}

#[test]
fn alter_schema_list_refusals_answer_ahead_of_every_option_value() {
    const VALUES_LEAD: &str = "the service judges an ALTER SCHEMA option's value, location's \
         included, ahead of `Unknown option: location` and ahead of a later repeated name, \
         use_longest_match or replica_kms_key; the port answers those list refusals first";
    const LOCATION: &str = "Unknown option: location";
    const UUID_LOCATION: &str = "Found unsupported function call 'GENERATE_UUID'; failed to set \
         'location' in OPTIONS()";
    const UUID_DESCRIPTION: &str = "Found unsupported function call 'GENERATE_UUID'; failed to \
         evaluate 'description' in schema OPTIONS";
    assert_ordering(&[
        diverges(
            "ALTER SCHEMA opt_schema SET OPTIONS(location = GENERATE_UUID())",
            LOCATION,
            UUID_LOCATION,
            VALUES_LEAD,
        ),
        diverges(
            "ALTER SCHEMA opt_schema SET OPTIONS(location = (SELECT 'US'))",
            LOCATION,
            "Expected constant expression but found unsupported statement or clause; failed to \
             set 'location' in OPTIONS()",
            VALUES_LEAD,
        ),
        diverges(
            "ALTER SCHEMA opt_schema SET OPTIONS(location = GENERATE_UUID(), location = 'US')",
            LOCATION,
            UUID_LOCATION,
            VALUES_LEAD,
        ),
        diverges(
            "ALTER SCHEMA opt_schema SET OPTIONS(location = 'US', location = GENERATE_UUID())",
            LOCATION,
            UUID_LOCATION,
            VALUES_LEAD,
        ),
        diverges(
            "ALTER SCHEMA opt_schema SET OPTIONS(replica_kms_key = GENERATE_UUID())",
            "Unknown option: replica_kms_key",
            "Found unsupported function call 'GENERATE_UUID'; failed to evaluate \
             'replica_kms_key' in schema OPTIONS",
            VALUES_LEAD,
        ),
        diverges(
            "ALTER SCHEMA opt_schema SET OPTIONS(\
             replica_kms_key = 'key', description = GENERATE_UUID())",
            "Unknown option: replica_kms_key",
            UUID_DESCRIPTION,
            VALUES_LEAD,
        ),
        diverges(
            "ALTER SCHEMA opt_schema SET OPTIONS(\
             description = GENERATE_UUID(), description = 'literal')",
            "'description' is specified more than once in schema OPTIONS",
            UUID_DESCRIPTION,
            VALUES_LEAD,
        ),
    ]);
}

#[test]
fn the_safe_ascii_bytes_refusal_shares_array_is_distincts_walk_and_trails_the_aggregate_rules() {
    const ASCII: &str = "SAFE with function ascii is not supported.";
    const ARRAY: &str = "Type ARRAY<DOUBLE> is not supported by ARRAY_IS_DISTINCT function.";
    const LENGTH: &str = "SAFE with function length is not supported.";
    const MD5: &str = "SAFE with function md5 is not supported.";
    const DISTINCT: &str = "SAFE with function array_is_distinct is not supported.";
    const STRUCT: &str =
        "Type ARRAY<STRUCT<a INT64>> is not supported by ARRAY_IS_DISTINCT function.";
    const INCLUDES: &str = "Function ARRAY_INCLUDES is not yet implemented.";
    let aggregate_arg = agrees(
        "SELECT COUNT(ARRAY_IS_DISTINCT([1.0])) FROM UNNEST([1]) AS x GROUP BY SAFE.LENGTH('a')",
        LENGTH,
    );
    let aggregate_arg_swapped = agrees(
        "SELECT COUNT(SAFE.LENGTH('a')) FROM UNNEST([1]) AS x GROUP BY ARRAY_IS_DISTINCT([1.0])",
        ARRAY,
    );
    const NESTED_CALLS_ANSWER_IN_PRE_ORDER: &str = "the service reads the SAFE prefix on \
         entering a call and the ARRAY_IS_DISTINCT element type or ARRAY_INCLUDES on leaving \
         it, so a refused call nested inside such a call answers first; the port answers the \
         first refused call of the resolved tree in pre-order";
    assert_ne!(
        aggregate_arg.port, aggregate_arg_swapped.port,
        "both answer with the GROUP BY key, so neither refusal outranks the other by class: \
         the walk's own order decides, and it is the *resolved tree*'s."
    );
    assert_ordering(&[
        agrees(
            "SELECT SAFE.ASCII(b'a') AS a, SAFE.SUM(x) AS b FROM UNNEST([1]) x",
            "SAFE is unsupported with aggregate function sum",
        ),
        agrees(
            "SELECT SAFE.SUM(x) AS b, SAFE.ASCII(b'a') AS a FROM UNNEST([1]) x",
            "SAFE is unsupported with aggregate function sum",
        ),
        agrees(
            "SELECT SAFE.ASCII(b'a') AS a, ARRAY_IS_DISTINCT([1.0]) AS b",
            ASCII,
        ),
        agrees(
            "SELECT ARRAY_IS_DISTINCT([1.0]) AS b, SAFE.ASCII(b'a') AS a",
            ARRAY,
        ),
        agrees(
            "SELECT SAFE.ASCII(b'a') AS a FROM (SELECT 1 AS y) \
                  TABLESAMPLE BERNOULLI (10 PERCENT)",
            "Unsupported sampling method BERNOULLI for TABLESAMPLE.",
        ),
        agrees("SELECT SAFE.ASCII(b'a') AS a, SAFE.LENGTH('a') AS b", ASCII),
        diverges(
            "SELECT ARRAY_IS_DISTINCT([CAST(SAFE.ASCII(b'a') AS FLOAT64)])",
            ARRAY,
            ASCII,
            NESTED_CALLS_ANSWER_IN_PRE_ORDER,
        ),
        agrees(
            "SELECT SAFE.LENGTH(CAST(ARRAY_IS_DISTINCT([1.0]) AS STRING))",
            LENGTH,
        ),
        agrees(
            "SELECT ARRAY_IS_DISTINCT([1.0]) OR SAFE.LENGTH('a') IS NULL",
            ARRAY,
        ),
        diverges(
            "SELECT ARRAY_IS_DISTINCT([IF(ARRAY_IS_DISTINCT([STRUCT(1 AS a)]), 1.0, 2.0)])",
            ARRAY,
            STRUCT,
            NESTED_CALLS_ANSWER_IN_PRE_ORDER,
        ),
        diverges(
            "SELECT ARRAY_INCLUDES([IF(ARRAY_IS_DISTINCT([1.0]), 1, 2)], 1)",
            INCLUDES,
            ARRAY,
            NESTED_CALLS_ANSWER_IN_PRE_ORDER,
        ),
        diverges(
            "SELECT ARRAY_IS_DISTINCT([IF(ARRAY_INCLUDES([1], 1), 1.0, 2.0)])",
            ARRAY,
            INCLUDES,
            NESTED_CALLS_ANSWER_IN_PRE_ORDER,
        ),
        agrees("SELECT SAFE.ASCII(SAFE.MD5('a'))", ASCII),
        agrees("SELECT SAFE.ASCII(CAST(SAFE.MD5('a') AS STRING))", MD5),
        agrees("SELECT SAFE.ASCII('a')", ACCEPTED_OUTRIGHT),
        agrees("SELECT SAFE.ARRAY_IS_DISTINCT([1])", DISTINCT),
        agrees("SELECT SAFE.ARRAY_IS_DISTINCT([1.0])", DISTINCT),
        aggregate_arg,
        aggregate_arg_swapped,
        agrees(
            "SELECT ARRAY_IS_DISTINCT([1.0]) FROM UNNEST([1]) AS x WHERE SAFE.LENGTH('a') > 0",
            LENGTH,
        ),
        agrees(
            "SELECT SAFE.LENGTH('a') FROM UNNEST([1]) AS x WHERE ARRAY_IS_DISTINCT([1.0])",
            ARRAY,
        ),
    ]);
}

#[test]
fn an_array_is_distinct_element_refusal_stands_down_where_the_whole_pass_does() {
    const REFUSED: &str = "Type ARRAY<DOUBLE> is not supported by ARRAY_IS_DISTINCT function.";
    const UNGROUPABLE: &str = "ARRAY_IS_DISTINCT cannot be used on argument of type \
        ARRAY<GEOGRAPHY> because the array's element type does not support grouping at [1:43]";
    const NO_PRIMARY_KEY: &str = "an unenforced foreign key the port answers nothing about \
        outranks this rule at the service. Dry runs 2026-08-02: with `true AS b` in place of the \
        call, the same CREATE TABLE answers `Table sq_scratch.gt_person does not have Primary \
        Key constraints` either way.";
    assert_ordering(&[
        agrees(
            "CREATE VIEW sq_scratch.zz_aid_v AS SELECT \
                  ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT64>)) AS b",
            ACCEPTED_OUTRIGHT,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_aid_v AS SELECT \
                  ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<GEOGRAPHY>)) AS b",
            UNGROUPABLE,
        ),
        agrees(
            "CREATE FUNCTION sq_scratch.zz_aid_f() AS \
                  (ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT64>)))",
            ACCEPTED_OUTRIGHT,
        ),
        agrees(
            "CREATE FUNCTION sq_scratch.zz_aid_f() AS \
                  (ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<GEOGRAPHY>)))",
            UNGROUPABLE,
        ),
        agrees(
            "CREATE TABLE FUNCTION sq_scratch.zz_aid_tf() AS SELECT \
                  ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT64>)) AS b",
            ACCEPTED_OUTRIGHT,
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_aid_t AS SELECT \
                  ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT64>)) AS b",
            REFUSED,
        ),
        agrees(
            "ASSERT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT64>))",
            REFUSED,
        ),
        agrees(
            "CREATE MODEL sq_scratch.zz_aid_m \
                  OPTIONS(model_type='linear_reg', input_label_cols=['label']) AS SELECT \
                  1 AS label, ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT64>)) AS f",
            REFUSED,
        ),
        agrees(
            "CREATE MATERIALIZED VIEW sq_scratch.zz_aid_mv AS SELECT \
                  ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT64>)) AS b, COUNT(*) AS c \
                  FROM sq_scratch.gt_person GROUP BY 1",
            REFUSED,
        ),
        agrees(
            "CREATE TEMP TABLE zz_aid_tt AS SELECT \
                ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT64>)) AS b",
            A_LONE_TEMPORARY_TABLE_WANTS_A_SCRIPT,
        ),
        diverges(
            "CREATE TABLE sq_scratch.zz_aid_fk2 (a INT64, b BOOL, FOREIGN KEY (a) \
                REFERENCES sq_scratch.gt_person(id) NOT ENFORCED) AS SELECT 1 AS a, \
                ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT64>)) AS b",
            ACCEPTED_OUTRIGHT,
            "Table sq_scratch.gt_person does not have Primary Key constraints",
            NO_PRIMARY_KEY,
        ),
    ]);
}

#[test]
fn a_views_option_list_answers_five_rules_later_than_a_tables_does() {
    const OPTION: &str = "Unsupported option 'use_longest_match' in table OPTIONS";
    const DUPLICATE: &str = "'friendly_name' is specified more than once in table OPTIONS";
    assert_ordering(&[
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v OPTIONS(use_longest_match = true) \
                  AS SELECT AS VALUE STRUCT(1 AS a)",
            "CREATE VIEW AS SELECT AS [VALUE|STRUCT] is unsupported",
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v OPTIONS(use_longest_match = true) \
                  AS SELECT name AS x FROM sq_scratch.gt_person TABLESAMPLE RESERVOIR (1 ROWS)",
            "Unsupported sampling method RESERVOIR for TABLESAMPLE.",
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v OPTIONS(use_longest_match = true) \
                  AS SELECT COLLATE('a','binary') AS x",
            DDL_COLLATION,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v \
                  OPTIONS(friendly_name = 'a', friendly_name = 'b') \
                  AS SELECT COLLATE('a','binary') AS x",
            DDL_COLLATION,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v OPTIONS(use_longest_match = true) \
                  AS SELECT 1 AS `bad!name`",
            "Illegal field name: bad!name",
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v \
                  OPTIONS(friendly_name = 'a', friendly_name = 'b') \
                  AS SELECT 1 AS `bad!name`",
            "Illegal field name: bad!name",
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v OPTIONS(use_longest_match = true) \
                  AS SELECT STRUCT(1 AS `bad!name`) AS s",
            "Illegal field name: bad!name",
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v (_partition_zz) \
                  OPTIONS(use_longest_match = true) AS SELECT 1 AS x",
            OPTION,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v OPTIONS(use_longest_match = true) \
                  AS SELECT WITH AGGREGATION_THRESHOLD COUNT(*) AS c FROM (SELECT 1 AS uid)",
            "SELECT WITH AGGREGATION_THRESHOLD must query at least one table with \
                   privacy policy or specify threshold and privacy_unit_column options.",
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v OPTIONS(use_longest_match = true) \
                  AS SELECT WITH AGGREGATION_THRESHOLD \
                  OPTIONS(max_groups_contributed=2, threshold=1, privacy_unit_column=uid) \
                  COUNT(*) AS c FROM (SELECT 1 AS uid)",
            "Unsupported option for SELECT WITH AGGREGATION_THRESHOLD: \
                   max_groups_contributed",
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v OPTIONS(use_longest_match = true) \
                  AS SELECT 1 AS x FROM (SELECT COLLATE('a','binary') AS c)",
            OPTION,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v OPTIONS(use_longest_match = true) \
                  AS SELECT ARRAY_AGG(DISTINCT y) OVER () AS a FROM (SELECT 1 AS y)",
            OPTION,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v OPTIONS(use_longest_match = true) \
                  AS SELECT SAFE.COUNT(*) AS c FROM (SELECT 1 AS y)",
            OPTION,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v OPTIONS(use_longest_match = true) \
                  AS SELECT 1 AS _partition_zz",
            OPTION,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v \
                  OPTIONS(friendly_name = 'a', friendly_name = 'b') \
                  AS SELECT 1 AS _partition_zz",
            DUPLICATE,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v OPTIONS(use_longest_match = true) \
                  AS SELECT 1 AS x",
            OPTION,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v OPTIONS(zzz_nope = 1) \
                  AS SELECT COLLATE('a','binary') AS x",
            "Unknown option: zzz_nope at [1:41]",
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_x22_v OPTIONS(use_longest_match = true) \
                  AS SELECT name AS x FROM sq_scratch.gt_person TABLESAMPLE SYSTEM (10 ROWS)",
            OPTION,
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_x22_t OPTIONS(use_longest_match = true) \
                  AS SELECT COLLATE('a','binary') AS x",
            OPTION,
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_x22_t OPTIONS(use_longest_match = true) \
                  AS SELECT 1 AS `bad!name`",
            OPTION,
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_x22_t OPTIONS(use_longest_match = true) \
                  AS SELECT 1 AS _partition_zz",
            OPTION,
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_x22_t OPTIONS(use_longest_match = true) \
                  AS SELECT name AS x FROM sq_scratch.gt_person TABLESAMPLE SYSTEM (10 ROWS)",
            OPTION,
        ),
    ]);
}

const NESTED_RECURSIVE: &str = "WITH RECURSIVE is only allowed at the top level of the SELECT, \
    CREATE TABLE AS SELECT, CREATE VIEW, INSERT, EXPORT DATA statements.";

const TABLE_METADATA_ANSWERS_FIRST: &str = "the layer that answers agrees - table metadata \
    ahead of this pass - and only the wording differs, BigQuery's `Not found: Table ...` \
    against upstream's `Table not found: ...`.";

const A_LONE_TEMPORARY_TABLE_WANTS_A_SCRIPT: &str =
    "Use of CREATE TEMPORARY TABLE requires a script or session";

const RANGE_PARTITION_COUNT_IS_NOT_DECIDED_HERE: &str = "the service folds an accepted \
    integer-range partition's bounds and refuses the *value* -- `The number of possible \
    partitions for range partitioning is 1000000, exceeding the limit of 10000.` -- ahead of \
    the repeated clustering field, while the neighbouring `GENERATE_ARRAY(0, 100, -10)` row \
    holds `Interval must be larger than 0 for range partition.` back behind it. Closing this \
    needs constant folding in this port, not a reordering.";

#[test]
fn the_statement_kinds_the_with_recursive_sentence_names_are_the_ones_that_accept_one() {
    const WITH_RECURSIVE_NOT_AT_A_TOP_LEVEL: &str = "WITH RECURSIVE is only allowed at the top \
        level of the SELECT, CREATE TABLE AS SELECT, CREATE VIEW, INSERT, EXPORT DATA statements.";
    assert_ordering(&[
        agrees(
            "WITH RECURSIVE r AS (SELECT 1 AS n UNION ALL SELECT n FROM r WHERE false) SELECT n \
                FROM r",
            ACCEPTED_OUTRIGHT,
        ),
        agrees(
            "WITH RECURSIVE r AS (SELECT 1 AS n UNION ALL SELECT n FROM r WHERE false) SELECT n \
                FROM r ORDER BY n LIMIT 3",
            ACCEPTED_OUTRIGHT,
        ),
        agrees(
            "(WITH RECURSIVE r AS (SELECT 1 AS n UNION ALL SELECT n FROM r WHERE false) SELECT n \
                FROM r)",
            ACCEPTED_OUTRIGHT,
        ),
        agrees(
            "WITH RECURSIVE r AS (SELECT 1 AS n UNION ALL SELECT n FROM r WHERE false) (SELECT n \
                FROM r)",
            ACCEPTED_OUTRIGHT,
        ),
        agrees(
            "WITH RECURSIVE a AS (SELECT 1 AS n UNION ALL SELECT n FROM a WHERE false), b AS \
                (SELECT n FROM a) SELECT n FROM b",
            ACCEPTED_OUTRIGHT,
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_wr_ctas AS WITH RECURSIVE r AS (SELECT 1 AS n UNION ALL \
                SELECT n FROM r WHERE false) SELECT n FROM r",
            ACCEPTED_OUTRIGHT,
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_wr_cols (n INT64) AS WITH RECURSIVE r AS (SELECT 1 AS n \
                UNION ALL SELECT n FROM r WHERE false) SELECT n FROM r",
            ACCEPTED_OUTRIGHT,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_wr_view AS WITH RECURSIVE r AS (SELECT 1 AS n UNION ALL \
                SELECT n FROM r WHERE false) SELECT n FROM r",
            ACCEPTED_OUTRIGHT,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_wr_vcols (n) AS WITH RECURSIVE r AS (SELECT 1 AS n UNION \
                ALL SELECT n FROM r WHERE false) SELECT n FROM r",
            ACCEPTED_OUTRIGHT,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_wr_view3 AS (WITH RECURSIVE r AS (SELECT 1 AS n UNION ALL \
                SELECT n FROM r WHERE false) SELECT n FROM r)",
            ACCEPTED_OUTRIGHT,
        ),
        agrees(
            "CREATE MATERIALIZED VIEW sq_scratch.zz_wr_mv AS WITH RECURSIVE r AS (SELECT 1 AS n \
                UNION ALL SELECT n FROM r WHERE false) SELECT n FROM r",
            WITH_RECURSIVE_NOT_AT_A_TOP_LEVEL,
        ),
        agrees(
            "EXPORT DATA OPTIONS(uri='gs://sq-nope/x-*.csv', format='CSV') AS WITH RECURSIVE r AS \
                (SELECT 1 AS n UNION ALL SELECT n FROM r WHERE false) SELECT n FROM r",
            ACCEPTED_OUTRIGHT,
        ),
    ]);
}

#[test]
fn no_nesting_site_the_service_refuses_a_with_recursive_in_is_accepted_here() {
    assert_ordering(&[
        agrees(
            "SELECT (WITH RECURSIVE r AS (SELECT 1 AS n UNION ALL SELECT n FROM r WHERE false) \
                SELECT n FROM r LIMIT 1) AS x",
            NESTED_RECURSIVE,
        ),
        agrees(
            "SELECT * FROM (WITH RECURSIVE r AS (SELECT 1 AS n UNION ALL SELECT n FROM r WHERE \
                false) SELECT n FROM r)",
            NESTED_RECURSIVE,
        ),
        agrees(
            "SELECT * FROM sq_scratch.gt_person WHERE EXISTS (WITH RECURSIVE r AS (SELECT 1 AS n \
                UNION ALL SELECT n FROM r WHERE false) SELECT n FROM r)",
            NESTED_RECURSIVE,
        ),
        agrees(
            "SELECT ARRAY(WITH RECURSIVE r AS (SELECT 1 AS n UNION ALL SELECT n FROM r WHERE \
                false) SELECT n FROM r) AS a",
            NESTED_RECURSIVE,
        ),
        agrees(
            "SELECT * FROM UNNEST([1]) AS u JOIN (WITH RECURSIVE r AS (SELECT 1 AS n UNION ALL \
                SELECT n FROM r WHERE false) SELECT n FROM r) AS q ON u = q.n",
            NESTED_RECURSIVE,
        ),
        agrees(
            "SELECT CASE WHEN true THEN (WITH RECURSIVE r AS (SELECT 1 AS n UNION ALL SELECT n \
                FROM r WHERE false) SELECT n FROM r LIMIT 1) END AS x",
            NESTED_RECURSIVE,
        ),
        agrees(
            "SELECT 1 AS n UNION ALL (WITH RECURSIVE r AS (SELECT 1 AS n UNION ALL SELECT n FROM r \
                WHERE false) SELECT n FROM r)",
            NESTED_RECURSIVE,
        ),
        agrees(
            "WITH w AS (WITH RECURSIVE r AS (SELECT 1 AS n UNION ALL SELECT n FROM r WHERE false) \
                SELECT n FROM r) SELECT n FROM w",
            NESTED_RECURSIVE,
        ),
        agrees(
            "WITH RECURSIVE outer_r AS (SELECT 1 AS n UNION ALL SELECT n FROM outer_r WHERE \
                false), inner_holder AS (WITH RECURSIVE q AS (SELECT 1 AS m UNION ALL SELECT m \
                FROM q WHERE false) SELECT m FROM q) SELECT n FROM outer_r",
            NESTED_RECURSIVE,
        ),
        agrees(
            "WITH RECURSIVE outer_r AS (SELECT 1 AS n UNION ALL SELECT (WITH RECURSIVE inner_r AS \
                (SELECT 1 AS m UNION ALL SELECT m FROM inner_r WHERE false) SELECT m FROM inner_r \
                LIMIT 1) FROM outer_r WHERE false) SELECT n FROM outer_r",
            NESTED_RECURSIVE,
        ),
        agrees(
            "CREATE VIEW sq_scratch.zz_wr_view2 AS SELECT (WITH RECURSIVE r AS (SELECT 1 AS n \
                UNION ALL SELECT n FROM r WHERE false) SELECT n FROM r LIMIT 1) AS x",
            NESTED_RECURSIVE,
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_wr_ctas2 AS SELECT (WITH RECURSIVE r AS (SELECT 1 AS n \
                UNION ALL SELECT n FROM r WHERE false) SELECT n FROM r LIMIT 1) AS x",
            NESTED_RECURSIVE,
        ),
        agrees(
            "SELECT (WITH RECURSIVE r AS (SELECT 1 AS n) SELECT n FROM r LIMIT 1) AS x",
            NESTED_RECURSIVE,
        ),
        agrees(
            "SELECT 1 AS n |> WHERE (WITH RECURSIVE r AS (SELECT 1 AS m UNION ALL SELECT m FROM r \
                WHERE false) SELECT m FROM r LIMIT 1) = 1",
            NESTED_RECURSIVE,
        ),
        agrees(
            "SELECT (WITH r AS (SELECT 1 AS n) SELECT n FROM r LIMIT 1) AS x",
            ACCEPTED_OUTRIGHT,
        ),
        agrees(
            "SELECT * FROM (WITH r AS (SELECT 1 AS n) SELECT n FROM r)",
            ACCEPTED_OUTRIGHT,
        ),
    ]);
}

const PIPE_RECURSIVE: &str = "WITH RECURSIVE is not supported in pipe syntax.";

#[test]
fn a_pipe_with_recursive_is_refused_ahead_of_resolution_in_written_order() {
    assert_ordering(&[
        agrees("SELECT 1 |> WITH RECURSIVE t AS (SELECT 5)", PIPE_RECURSIVE),
        agrees(
            "SELECT nosuch |> WITH RECURSIVE t AS (SELECT 5)",
            PIPE_RECURSIVE,
        ),
        agrees(
            "SELECT 1 |> WITH RECURSIVE t AS (SELECT nosuch)",
            PIPE_RECURSIVE,
        ),
        agrees(
            "SELECT 1 |> WHERE nosuch |> WITH RECURSIVE t AS (SELECT 5)",
            PIPE_RECURSIVE,
        ),
        agrees(
            "SELECT 1 |> WITH RECURSIVE t AS (SELECT 1 AS n UNION ALL SELECT n + 1 FROM t WHERE \
                n < 3) |> CROSS JOIN t",
            PIPE_RECURSIVE,
        ),
        agrees(
            "SELECT * FROM (SELECT 1 |> WITH RECURSIVE t AS (SELECT 5))",
            PIPE_RECURSIVE,
        ),
        agrees(
            "SELECT (SELECT 1 |> WITH RECURSIVE t AS (SELECT 5) |> CROSS JOIN t)",
            PIPE_RECURSIVE,
        ),
        agrees(
            "WITH RECURSIVE q AS (SELECT 1 |> WITH RECURSIVE t AS (SELECT 5)) SELECT * FROM q",
            PIPE_RECURSIVE,
        ),
        agrees(
            "ASSERT (SELECT 1 |> WITH RECURSIVE t AS (SELECT 5)) = 1",
            PIPE_RECURSIVE,
        ),
        agrees(
            "SELECT * FROM (WITH RECURSIVE q AS (SELECT 1) SELECT 1) |> WITH RECURSIVE t AS \
                (SELECT 5)",
            NESTED_RECURSIVE,
        ),
        agrees(
            "SELECT * FROM (WITH RECURSIVE q AS (SELECT 1) SELECT 1), (SELECT 1 |> WITH \
                RECURSIVE t AS (SELECT 5))",
            NESTED_RECURSIVE,
        ),
        agrees(
            "SELECT * FROM (SELECT 1 |> WITH RECURSIVE t AS (SELECT 5)), (WITH RECURSIVE q AS \
                (SELECT 1) SELECT 1)",
            PIPE_RECURSIVE,
        ),
        agrees(
            "SELECT (SELECT 1 |> WITH RECURSIVE t AS (SELECT 5)) FROM (WITH RECURSIVE q AS \
                (SELECT 1) SELECT 1)",
            PIPE_RECURSIVE,
        ),
        agrees(
            "SELECT * FROM (WITH RECURSIVE q AS (SELECT 1) SELECT 1) WHERE (SELECT 1 |> WITH \
                RECURSIVE t AS (SELECT 5)) = 1",
            NESTED_RECURSIVE,
        ),
        agrees(
            "SELECT 1 |> WITH t AS (SELECT 5) |> WITH t2 AS (SELECT 5)",
            ACCEPTED_OUTRIGHT,
        ),
        agrees(
            "WITH RECURSIVE q AS (SELECT 1 AS x) SELECT 1 |> WITH t AS (SELECT 5)",
            ACCEPTED_OUTRIGHT,
        ),
        agrees(
            "SELECT * FROM (SELECT 1 |> WITH RECURSIVE t AS (SELECT 5)) JOIN (SELECT * FROM (WITH \
                RECURSIVE q AS (SELECT 1) SELECT 1)) ON true",
            PIPE_RECURSIVE,
        ),
        agrees(
            "SELECT nosuch |> WITH RECURSIVE t AS (SELECT 5) |> WHERE (WITH RECURSIVE q AS \
                (SELECT 1 AS x) SELECT x FROM q) = 1",
            PIPE_RECURSIVE,
        ),
        agrees(
            "SELECT (WITH RECURSIVE q AS (SELECT 1) SELECT 1) |> WITH RECURSIVE t AS (SELECT 5)",
            NESTED_RECURSIVE,
        ),
        agrees(
            "SELECT ARRAY(WITH RECURSIVE q AS (SELECT 1) SELECT 1) AS a |> WITH RECURSIVE t AS \
                (SELECT 5)",
            NESTED_RECURSIVE,
        ),
        agrees(
            "WITH w AS (WITH RECURSIVE r AS (SELECT 1) SELECT 1) SELECT 1 |> WITH RECURSIVE t AS \
                (SELECT 5)",
            NESTED_RECURSIVE,
        ),
        agrees(
            "SELECT 1 FROM (SELECT 1) WHERE EXISTS (WITH RECURSIVE q AS (SELECT 1) SELECT 1) |> \
                WITH RECURSIVE t AS (SELECT 5)",
            NESTED_RECURSIVE,
        ),
        agrees(
            "SELECT * FROM ((WITH RECURSIVE q AS (SELECT 1) SELECT 1) |> WITH RECURSIVE t AS \
                (SELECT 5))",
            NESTED_RECURSIVE,
        ),
        agrees(
            "SELECT * FROM ((WITH RECURSIVE q AS (SELECT 1) SELECT 1) |> WHERE true)",
            NESTED_RECURSIVE,
        ),
        agrees(
            "SELECT nosuch, (WITH RECURSIVE q AS (SELECT 1 AS x) SELECT x FROM q) |> WITH \
                RECURSIVE t AS (SELECT 5)",
            NESTED_RECURSIVE,
        ),
        agrees(
            "CREATE TABLE sq_scratch.t_pwr_rv AS SELECT * FROM (WITH RECURSIVE q AS (SELECT 1) \
                SELECT 1) |> WITH RECURSIVE t AS (SELECT 5)",
            NESTED_RECURSIVE,
        ),
        agrees(
            "CREATE VIEW sq_scratch.v_pwr_rv OPTIONS(zzz_nope=1) AS SELECT 1 AS x |> WITH \
                RECURSIVE t AS (SELECT 5)",
            PIPE_RECURSIVE,
        ),
        agrees(
            "CREATE MATERIALIZED VIEW sq_scratch.mv_pwr_rv AS SELECT 1 AS x |> WITH RECURSIVE t \
                AS (SELECT 5)",
            PIPE_RECURSIVE,
        ),
        agrees(
            "CREATE APPROX VIEW sq_scratch.av_pwr AS SELECT 1 AS x |> WITH RECURSIVE t AS \
                (SELECT 5)",
            "CREATE APPROX VIEW is not supported",
        ),
        diverges(
            "SELECT * FROM sq_scratch.no_such_table_rv |> WITH RECURSIVE t AS (SELECT 5)",
            "Table not found: sq_scratch.no_such_table_rv at [1:15]",
            "Not found: Table bigquerytest-503519:sq_scratch.no_such_table_rv was not found in \
             location US",
            TABLE_METADATA_ANSWERS_FIRST,
        ),
        diverges(
            "SELECT * FROM (SELECT 1 |> WITH RECURSIVE t AS (SELECT 5)) JOIN \
                sq_scratch.no_such_table_rv ON true",
            "Table not found: sq_scratch.no_such_table_rv at [1:65]",
            "Not found: Table bigquerytest-503519:sq_scratch.no_such_table_rv was not found in \
             location US",
            TABLE_METADATA_ANSWERS_FIRST,
        ),
    ]);
}

#[test]
fn a_persistent_routine_body_refuses_both_placements_and_a_temporary_one_neither() {
    assert_ordering(&[
        agrees(
            "CREATE FUNCTION sq_scratch.f_pwr_rv() AS ((SELECT 1 |> WITH RECURSIVE t AS \
                (SELECT 5)))",
            PIPE_RECURSIVE,
        ),
        agrees(
            "CREATE FUNCTION sq_scratch.f_pwr_rv2() AS ((SELECT * FROM (WITH RECURSIVE q AS \
                (SELECT 1) SELECT 1)))",
            NESTED_RECURSIVE,
        ),
        agrees(
            "CREATE FUNCTION sq_scratch.f_pwr_q1() AS ((SELECT * FROM (WITH RECURSIVE q AS \
                (SELECT 1) SELECT 1) |> WITH RECURSIVE t AS (SELECT 5)))",
            NESTED_RECURSIVE,
        ),
        agrees(
            "CREATE FUNCTION sq_scratch.f_pwr_q2() AS ((WITH RECURSIVE q AS (SELECT 1 AS x) \
                SELECT x FROM q))",
            NESTED_RECURSIVE,
        ),
        agrees(
            "CREATE FUNCTION sq_scratch.f_pwr_q3() AS ((SELECT nosuch, (WITH RECURSIVE q AS \
                (SELECT 1 AS x) SELECT x FROM q)))",
            NESTED_RECURSIVE,
        ),
        agrees(
            "CREATE TABLE FUNCTION sq_scratch.tf_pwr_q1() AS (SELECT 1 AS x |> WITH RECURSIVE t \
                AS (SELECT 5))",
            PIPE_RECURSIVE,
        ),
        agrees(
            "CREATE TABLE FUNCTION sq_scratch.tf_pwr_q2() AS (SELECT * FROM (WITH RECURSIVE q AS \
                (SELECT 1) SELECT 1))",
            NESTED_RECURSIVE,
        ),
        agrees(
            "CREATE TABLE FUNCTION sq_scratch.tf_pwr_q4() AS (WITH RECURSIVE q AS (SELECT 1 AS \
                x) SELECT nosuch FROM q)",
            NESTED_RECURSIVE,
        ),
    ]);
    for temporary in [
        "CREATE TEMP FUNCTION f() AS ((SELECT 1 |> WITH RECURSIVE t AS (SELECT 5)))",
        "CREATE TEMP FUNCTION f() AS ((SELECT * FROM (WITH RECURSIVE q AS (SELECT 1) SELECT 1)))",
        "CREATE TEMP TABLE FUNCTION tf() AS (SELECT 1 AS x |> WITH RECURSIVE t AS (SELECT 5))",
    ] {
        if let Err(error) = bigquerysql::analyze(temporary, &crate::catalog()) {
            assert!(
                !error.message().contains("WITH RECURSIVE"),
                "`{temporary}`: the service runs a temporary routine whose body holds either \
                 placement (`CREATE TEMP FUNCTION f() AS ((SELECT 1 |> WITH RECURSIVE t AS \
                 (SELECT 5))); SELECT f()` executes to 1, 2026-11-07), so neither refusal may \
                 reach its body; got {error}",
            );
        }
    }
}

#[test]
fn which_with_recursive_a_statement_places_at_its_top_level() {
    assert_ordering(&[
        agrees(
            "(WITH RECURSIVE q AS (SELECT 1 AS x) SELECT x FROM q) |> WHERE true",
            ACCEPTED_OUTRIGHT,
        ),
        agrees(
            "(WITH RECURSIVE q AS (SELECT 1 AS x) SELECT x FROM q) ORDER BY x",
            ACCEPTED_OUTRIGHT,
        ),
        agrees(
            "(WITH RECURSIVE q AS (SELECT 1 AS x) SELECT x FROM q) LIMIT 1",
            ACCEPTED_OUTRIGHT,
        ),
        agrees(
            "WITH a AS (SELECT 1) (WITH RECURSIVE q AS (SELECT 1 AS x) SELECT x FROM q)",
            ACCEPTED_OUTRIGHT,
        ),
        agrees(
            "CREATE MATERIALIZED VIEW sq_scratch.mv_pwr_q1 AS WITH RECURSIVE q AS (SELECT 1 AS \
                x) SELECT nosuch FROM q",
            NESTED_RECURSIVE,
        ),
        agrees(
            "ASSERT (WITH RECURSIVE q AS (SELECT 1 AS x) SELECT nosuch FROM q) = 1",
            NESTED_RECURSIVE,
        ),
        agrees(
            "INSERT INTO sq_scratch.gt_person SELECT * FROM (WITH RECURSIVE q AS (SELECT * FROM \
                sq_scratch.gt_person) SELECT * FROM q)",
            NESTED_RECURSIVE,
        ),
        agrees(
            "INSERT INTO sq_scratch.gt_person WITH RECURSIVE q AS (SELECT * FROM \
                sq_scratch.gt_person) SELECT * FROM q",
            ACCEPTED_OUTRIGHT,
        ),
        agrees(
            "INSERT INTO sq_scratch.gt_person (id) VALUES ((WITH RECURSIVE q AS (SELECT 1 AS x) \
                SELECT x FROM q))",
            NESTED_RECURSIVE,
        ),
        agrees(
            "DELETE FROM sq_scratch.gt_person WHERE EXISTS (WITH RECURSIVE q AS (SELECT 1) SELECT \
                1)",
            NESTED_RECURSIVE,
        ),
        agrees(
            "UPDATE sq_scratch.gt_person SET name = 'a' WHERE EXISTS (SELECT * FROM (WITH \
                RECURSIVE q AS (SELECT 1) SELECT 1))",
            NESTED_RECURSIVE,
        ),
        agrees(
            "UPDATE sq_scratch.gt_person SET name = 'a' WHERE EXISTS (SELECT 1 |> WITH RECURSIVE \
                t AS (SELECT 5))",
            PIPE_RECURSIVE,
        ),
        agrees(
            "MERGE sq_scratch.gt_person T USING (SELECT * FROM (WITH RECURSIVE q AS (SELECT 1 AS \
                id) SELECT id FROM q)) S ON T.id = S.id WHEN MATCHED THEN DELETE",
            NESTED_RECURSIVE,
        ),
        agrees(
            "SELECT * FROM (SELECT 1 AS y) JOIN (WITH RECURSIVE q AS (SELECT 1 AS x) SELECT x \
                FROM q) ON nosuch",
            NESTED_RECURSIVE,
        ),
    ]);
}

#[test]
fn an_accepted_integer_range_partition_stands_down_to_every_rule_behind_it() {
    const CLUSTER_REPEAT: &str = "Field can only appear once in clustering fields. \
        Invalid field: x.";
    const PORT_CLUSTER_REPEAT: &str =
        "Same column cannot be used multiple times as clustering column: 'x'";
    const ONE_REPEAT_SENTENCE: &str = "the service words a schema creation's repeated \
        clustering column apart from an AS SELECT one; the port words every repeat the AS \
        SELECT way";
    const SCHEMA_PARTITION: &str = "PARTITION BY expression must be _PARTITIONDATE, \
        DATE(_PARTITIONTIME), DATE(<timestamp_column>), DATE(<datetime_column>), \
        DATETIME_TRUNC(<datetime_column>, DAY/HOUR/MONTH/YEAR), a DATE column, \
        TIMESTAMP_TRUNC(<timestamp_column>, DAY/HOUR/MONTH/YEAR), \
        DATE_TRUNC(<date_column>, MONTH/YEAR), or RANGE_BUCKET(<int64_column>, \
        GENERATE_ARRAY(<int64_value>, <int64_value>[, <int64_value>]))";
    assert_ordering(&[
        agrees(
            "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
             RANGE_BUCKET(x, GENERATE_ARRAY(0, 100, 10)) CLUSTER BY x",
            ACCEPTED_OUTRIGHT,
        ),
        agrees(
            "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
             RANGE_BUCKET(x, GENERATE_ARRAY(0, 100, 10)) CLUSTER BY UPPER(CAST(x AS STRING))",
            "Entries in the CLUSTER BY clause must be column names",
        ),
        agrees(
            "CREATE TABLE sq_scratch.rb_probe (x INT64, f FLOAT64) PARTITION BY \
             RANGE_BUCKET(x, GENERATE_ARRAY(0, 100, 10)) CLUSTER BY f",
            "CLUSTER BY expression may not be a floating point type at [1:123]",
        ),
        agrees(
            "CREATE TABLE sq_scratch.rb_probe (x INT64, PRIMARY KEY (x)) PARTITION BY \
             RANGE_BUCKET(x, GENERATE_ARRAY(0, 100, 10))",
            "Enforcement of primary keys is not supported",
        ),
        agrees(
            "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
             RANGE_BUCKET(x, GENERATE_ARRAY(0, 100, 10)) OPTIONS(use_longest_match = true)",
            "Unsupported option 'use_longest_match' in table OPTIONS",
        ),
        agrees(
            "CREATE TABLE sq_scratch.rb_probe (x INT64, `bad!name` STRING) PARTITION BY \
             RANGE_BUCKET(x, GENERATE_ARRAY(0, 100, 10))",
            ILLEGAL_FIELD,
        ),
        agrees(
            "CREATE TABLE sq_scratch.rb_probe (x INT64, `_file_x` INT64) PARTITION BY \
             RANGE_BUCKET(x, GENERATE_ARRAY(0, 100, 10))",
            "Invalid field name \"_file_x\". Field names are not allowed to start with the \
             (case-insensitive) prefixes _PARTITION, _TABLE_, _FILE_, _ROW_TIMESTAMP, __ROOT__, \
             _COLIDENTIFIER, and __DREMEL_PK_MERGED_STRUCT_",
        ),
        agrees(
            "CREATE TABLE sq_scratch.rb_probe (x INT64, a ARRAY<INT64> NOT NULL) PARTITION BY \
             RANGE_BUCKET(x, GENERATE_ARRAY(0, 100, 10))",
            "NOT NULL cannot be applied to ARRAY field 'a'. NULL arrays are always stored as an \
             empty array.",
        ),
        diverges(
            "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
             RANGE_BUCKET(x, GENERATE_ARRAY(0, 100, 10)) CLUSTER BY x, x",
            PORT_CLUSTER_REPEAT,
            CLUSTER_REPEAT,
            ONE_REPEAT_SENTENCE,
        ),
        agrees(
            "CREATE TABLE sq_scratch.rb_probe PARTITION BY \
             RANGE_BUCKET(id, GENERATE_ARRAY(0, 100, 10)) AS SELECT id FROM \
             sq_scratch.gt_person TABLESAMPLE RESERVOIR (1 ROWS)",
            RESERVOIR,
        ),
        agrees(
            "CREATE TABLE sq_scratch.rb_probe (x INT64, y INT64) PARTITION BY \
             RANGE_BUCKET(x, GENERATE_ARRAY(0, y, 10)) CLUSTER BY x, x",
            SCHEMA_PARTITION,
        ),
        diverges(
            "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
             RANGE_BUCKET(x, GENERATE_ARRAY(0, 100, -10)) CLUSTER BY x, x",
            PORT_CLUSTER_REPEAT,
            CLUSTER_REPEAT,
            ONE_REPEAT_SENTENCE,
        ),
        diverges(
            "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
             RANGE_BUCKET(x, GENERATE_ARRAY(0, 1000000, 1)) CLUSTER BY x, x",
            PORT_CLUSTER_REPEAT,
            "The number of possible partitions for range partitioning is 1000000, exceeding \
             the limit of 10000.",
            RANGE_PARTITION_COUNT_IS_NOT_DECIDED_HERE,
        ),
    ]);
}

#[test]
fn the_nesting_refusal_follows_parsing_and_leads_every_positioned_gate() {
    const PARSE: &str = "Syntax error: Expected end of input but got \")\" at [1:114]";
    const NO_FROM: &str = "Query without FROM clause cannot have a WHERE clause at [1:15]";
    const LOWER_SIGNATURE: &str = "No matching signature for function LOWER\n  \
         Argument types: INT64\n  Signature: LOWER(STRING)\n    \
         Argument 1: Unable to coerce type INT64 to expected type STRING\n  \
         Signature: LOWER(BYTES)\n    \
         Argument 1: Unable to coerce type INT64 to expected type BYTES at [1:8]";
    assert_ordering(&[
        agrees(
            "SELECT (WITH RECURSIVE r AS (SELECT 1 AS n UNION ALL SELECT n FROM r WHERE false) \
                SELECT n FROM r LIMIT 1) AS x, )",
            PARSE,
        ),
        diverges(
            "SELECT (WITH RECURSIVE r AS (SELECT 1 AS n UNION ALL SELECT n FROM r WHERE false) \
                SELECT n FROM r LIMIT 1) AS x FROM sq_scratch.no_such_table_zz",
            "Table not found: sq_scratch.no_such_table_zz at [1:118]",
            "Not found: Table bigquerytest-503519:sq_scratch.no_such_table_zz was not found in \
             location US",
            TABLE_METADATA_ANSWERS_FIRST,
        ),
        agrees("SELECT 1 AS y WHERE true", NO_FROM),
        agrees(
            "SELECT 1 AS y WHERE EXISTS (WITH RECURSIVE r AS (SELECT 1 AS n UNION ALL SELECT n \
                FROM r WHERE false) SELECT n FROM r)",
            NESTED_RECURSIVE,
        ),
        agrees(
            "SELECT 1 AS y WHERE 1 IN (WITH RECURSIVE r AS (SELECT 1 AS n UNION ALL SELECT n FROM \
                r WHERE false) SELECT n FROM r)",
            NESTED_RECURSIVE,
        ),
        agrees(
            "SELECT nosuchcol, (WITH RECURSIVE r AS (SELECT 1 AS n UNION ALL SELECT n FROM r WHERE \
                false) SELECT n FROM r LIMIT 1) AS x",
            NESTED_RECURSIVE,
        ),
        agrees("SELECT LOWER(1) AS y", LOWER_SIGNATURE),
        agrees(
            "SELECT LOWER(1) AS y, (WITH RECURSIVE r AS (SELECT 1 AS n UNION ALL SELECT n FROM r \
                WHERE false) SELECT n FROM r LIMIT 1) AS x",
            NESTED_RECURSIVE,
        ),
        agrees(
            "SELECT (WITH RECURSIVE r AS (SELECT COLLATE('a','und:ci') AS x UNION ALL SELECT 'b' \
                FROM r WHERE false) SELECT x FROM r LIMIT 1)",
            NESTED_RECURSIVE,
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_wr_p2 OPTIONS(zzz_nope = 1, zzz_nope = 2) AS SELECT (WITH \
                RECURSIVE r AS (SELECT 1 AS n UNION ALL SELECT n FROM r WHERE false) SELECT n \
                FROM r LIMIT 1) AS x",
            NESTED_RECURSIVE,
        ),
        agrees(
            "SELECT (WITH RECURSIVE f() AS GROUP ROWS SELECT 1)",
            NESTED_RECURSIVE,
        ),
        agrees(
            "SELECT (WITH RECURSIVE r AS (SELECT COLLATE('a','nosuchcollation') AS x UNION ALL \
                SELECT x FROM r WHERE false) SELECT x FROM r LIMIT 1) AS y",
            NESTED_RECURSIVE,
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_wr_p1 AS SELECT (WITH RECURSIVE r AS (SELECT 1 AS n UNION \
                ALL SELECT n FROM r WHERE false) SELECT n FROM r LIMIT 1) AS x FROM \
                sq_scratch.gt_person TABLESAMPLE BERNOULLI (10 PERCENT)",
            NESTED_RECURSIVE,
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_wr_p3 OPTIONS(asynchronous = true) AS SELECT (WITH \
                RECURSIVE r AS (SELECT 1 AS n UNION ALL SELECT n FROM r WHERE false) SELECT n \
                FROM r LIMIT 1) AS x",
            NESTED_RECURSIVE,
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_wr_p4 AS SELECT (WITH RECURSIVE r AS (SELECT 1 AS n UNION \
                ALL SELECT n FROM r WHERE false) SELECT n FROM r LIMIT 1) AS `_PARTITIONTIME`",
            NESTED_RECURSIVE,
        ),
        agrees(
            "CREATE TEMP TABLE zz_wr_p5 AS SELECT (WITH RECURSIVE r AS (SELECT 1 AS n UNION ALL \
                SELECT n FROM r WHERE false) SELECT n FROM r LIMIT 1) AS x",
            A_LONE_TEMPORARY_TABLE_WANTS_A_SCRIPT,
        ),
        agrees(
            "SELECT nope, * FROM (WITH RECURSIVE r AS (SELECT 1 AS n UNION ALL SELECT n FROM r \
                WHERE false) SELECT n FROM r)",
            NESTED_RECURSIVE,
        ),
        agrees(
            "SELECT * FROM (SELECT nope), (WITH RECURSIVE r AS (SELECT 1 AS n UNION ALL SELECT n \
                FROM r WHERE false) SELECT n FROM r)",
            NESTED_RECURSIVE,
        ),
    ]);
}

#[test]
fn the_corpus_cases_this_rule_costs_are_four_sites_the_service_was_asked_about() {
    const ADJUDICATION: &str = "the fourteen analyzer-corpus cases this rule costs are all in \
        with_recursive.test and all one shape - a WITH RECURSIVE somewhere other than its \
        statement's own query - falling in four sites, which are the four rows below, each \
        refused by the live service. `cargo run -p bigquerysql-compliance -- --update` reported \
        `passing list +0 / -14` for exactly this.";
    let rows = [
        agrees(
            "SELECT (WITH RECURSIVE t1 AS (SELECT 1 AS n UNION ALL SELECT n + 1 FROM t1 WHERE n < \
                5) SELECT ARRAY_AGG(n) FROM t1) AS n_arr, x FROM (SELECT 1 AS x)",
            NESTED_RECURSIVE,
        ),
        agrees(
            "WITH t AS (WITH RECURSIVE t1 AS (SELECT 1 AS n UNION ALL SELECT n + 1 FROM t1 WHERE n \
                < 5) SELECT * FROM t1) SELECT * FROM t",
            NESTED_RECURSIVE,
        ),
        agrees(
            "WITH RECURSIVE t1 AS (SELECT * FROM t2), t2 AS (WITH RECURSIVE t2 AS (SELECT 1) \
                SELECT * FROM t2) SELECT * FROM t1",
            NESTED_RECURSIVE,
        ),
        agrees(
            "WITH RECURSIVE t1 AS (SELECT 1 AS n UNION ALL (WITH RECURSIVE t2 AS (SELECT 1 AS n \
                UNION ALL SELECT n + 1 FROM t2) SELECT t1.n FROM t1 CROSS JOIN t2)) SELECT * FROM \
                t1",
            NESTED_RECURSIVE,
        ),
    ];
    assert_eq!(rows.len(), 4, "{ADJUDICATION}");
    assert_ordering(&rows);
}

const RANGE_NULLS_LAST: &str =
    "NULLS LAST not supported with ascending sort order in RANGE clauses of analytic functions.";
const RANGE_NULLS_FIRST: &str =
    "NULLS FIRST not supported with descending sort order in RANGE clauses of analytic functions.";
const AGGREGATE_NULLS_LAST: &str =
    "NULLS LAST not supported with ascending sort order in aggregate functions.";
const AGGREGATE_NULLS_FIRST: &str =
    "NULLS FIRST not supported with descending sort order in aggregate functions.";

#[test]
fn an_aggregates_null_order_outranks_the_range_clause_rule_whichever_call_is_written_first() {
    const ONLY_UNION_ALL: &str = "Only UNION ALL is supported for WITH RECURSIVE.";
    assert_ordering(&[
        agrees(
            "SELECT SUM(x) OVER (ORDER BY x ASC NULLS LAST) FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_LAST,
        ),
        agrees(
            "SELECT SUM(x) OVER (ORDER BY x DESC NULLS FIRST) FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_FIRST,
        ),
        agrees(
            "SELECT SUM(x) OVER (ORDER BY x ASC NULLS LAST RANGE BETWEEN UNBOUNDED PRECEDING AND \
             CURRENT ROW) FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_LAST,
        ),
        agrees(
            "SELECT COUNT(*) AS a, SUM(COUNT(*)) OVER (ORDER BY COUNT(*) ASC NULLS LAST) AS b \
             FROM UNNEST([3, NULL, 1]) x GROUP BY x",
            RANGE_NULLS_LAST,
        ),
        agrees(
            "SELECT SUM(x) OVER (ORDER BY x ASC NULLS LAST ROWS BETWEEN UNBOUNDED PRECEDING AND \
             CURRENT ROW) FROM UNNEST([3, NULL, 1]) x",
            ACCEPTED_OUTRIGHT,
        ),
        agrees(
            "SELECT ROW_NUMBER() OVER (ORDER BY x ASC NULLS LAST) FROM UNNEST([3, NULL, 1]) x",
            ACCEPTED_OUTRIGHT,
        ),
        agrees(
            "SELECT LAG(x) OVER (ORDER BY x ASC NULLS LAST) FROM UNNEST([3, NULL, 1]) x",
            ACCEPTED_OUTRIGHT,
        ),
        agrees(
            "SELECT ARRAY_AGG(x ORDER BY x ASC NULLS LAST) AS a, SUM(COUNT(*)) OVER (ORDER BY \
             COUNT(*) ASC NULLS LAST) AS b FROM UNNEST([3, NULL, 1]) x GROUP BY x",
            AGGREGATE_NULLS_LAST,
        ),
        agrees(
            "SELECT SUM(COUNT(*)) OVER (ORDER BY COUNT(*) ASC NULLS LAST) AS b, ARRAY_AGG(x \
             ORDER BY x ASC NULLS LAST) AS a FROM UNNEST([3, NULL, 1]) x GROUP BY x",
            AGGREGATE_NULLS_LAST,
        ),
        agrees(
            "WITH RECURSIVE t AS (SELECT 1 AS n UNION DISTINCT SELECT n + 1 FROM t WHERE n < 3) \
             SELECT SUM(n) OVER (ORDER BY n ASC NULLS LAST) FROM t",
            ONLY_UNION_ALL,
        ),
    ]);
}

#[test]
fn the_range_clause_sentence_trails_twenty_rules_measured_one_at_a_time() {
    assert_ordering(&[
        agrees(
            "SELECT SAFE.SUM(x) OVER (ORDER BY x ASC NULLS LAST) FROM UNNEST([3, NULL, 1]) x",
            "SAFE is unsupported with analytic function sum",
        ),
        agrees(
            "SELECT ARRAY_AGG(x HAVING MAX x) AS h, SUM(COUNT(*)) OVER (ORDER BY COUNT(*) ASC \
             NULLS LAST) AS b FROM UNNEST([3, NULL, 1]) x GROUP BY x",
            "Unsupported having modifier in the aggregate function array_agg.",
        ),
        agrees(
            "SELECT SUM(x) OVER (ORDER BY x ASC NULLS LAST) AS a, \
             ARRAY_IS_DISTINCT([STRUCT(1 AS b)]) AS d FROM UNNEST([3, NULL, 1]) x",
            "Type ARRAY<STRUCT<b INT64>> is not supported by ARRAY_IS_DISTINCT function.",
        ),
        agrees(
            "SELECT SUM(x) OVER (ORDER BY x ASC NULLS LAST) AS a, COLLATE('a', 'binary') AS c \
             FROM UNNEST([3, NULL, 1]) x",
            CALL_COLLATION,
        ),
        agrees(
            "SELECT SUM(x) OVER (PARTITION BY s ORDER BY x ASC NULLS LAST) AS a \
             FROM (SELECT 1 AS x, STRUCT(1 AS a) AS s)",
            "Partitioning by expressions of type STRUCT is unsupported",
        ),
        agrees(
            "SELECT SUM(x) OVER (ORDER BY x ASC NULLS LAST) AS a, ([1] IS DISTINCT FROM [2]) AS b \
             FROM UNNEST([3, NULL, 1]) x",
            "IS DISTINCT FROM can't be used with arguments of type ARRAY",
        ),
        agrees(
            "SELECT SUM(id) OVER (ORDER BY id ASC NULLS LAST) AS a FROM sq_scratch.gt_person \
             TABLESAMPLE RESERVOIR (1 ROWS)",
            RESERVOIR,
        ),
        agrees(
            "SELECT SUM(id) OVER (ORDER BY id ASC NULLS LAST) AS a FROM sq_scratch.gt_person \
             TABLESAMPLE SYSTEM (10 ROWS)",
            "Units for SYSTEM sampling must be PERCENT.",
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_anz_ctas AS SELECT AS VALUE \
             STRUCT(SUM(x) OVER (ORDER BY x ASC NULLS LAST) AS a) FROM UNNEST([3, NULL, 1]) x",
            CTAS_VALUE_TABLE,
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_anz_ctas OPTIONS(use_longest_match = true) AS SELECT \
             SUM(x) OVER (ORDER BY x ASC NULLS LAST) AS a FROM UNNEST([3, NULL, 1]) x",
            "Unsupported option 'use_longest_match' in table OPTIONS",
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_anz_ctas OPTIONS(require_partition_filter = true) AS \
             SELECT SUM(x) OVER (ORDER BY x ASC NULLS LAST) AS a FROM UNNEST([3, NULL, 1]) x",
            "require_partition_filter value in table OPTIONS is only supported for a CREATE \
             TABLE statement with a PARTITION BY clause",
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_anz_ctas CLUSTER BY UPPER(CAST(a AS STRING)) AS SELECT \
             SUM(x) OVER (ORDER BY x ASC NULLS LAST) AS a FROM UNNEST([3, NULL, 1]) x",
            "Entries in the CLUSTER BY clause must be column names",
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_anz_ctas PARTITION BY UPPER(CAST(a AS STRING)) AS SELECT \
             SUM(x) OVER (ORDER BY x ASC NULLS LAST) AS a FROM UNNEST([3, NULL, 1]) x",
            "PARTITION BY expression must be DATE(<timestamp_column>), DATE(<datetime_column>), \
             DATETIME_TRUNC(<datetime_column>, DAY/HOUR/MONTH/YEAR), a DATE column, \
             TIMESTAMP_TRUNC(<timestamp_column>, DAY/HOUR/MONTH/YEAR), \
             DATE_TRUNC(<date_column>, MONTH/YEAR), or RANGE_BUCKET(<int64_column>, \
             GENERATE_ARRAY(<int64_value>, <int64_value>[, <int64_value>]))",
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_anz_ctas (a INT64, b ARRAY<INT64> NOT NULL) AS SELECT \
             SUM(x) OVER (ORDER BY x ASC NULLS LAST) AS a, [1] AS b FROM UNNEST([3, NULL, 1]) x",
            "NOT NULL cannot be applied to ARRAY field 'b'. NULL arrays are always stored as an \
             empty array.",
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_anz_ctas (a INT64, `bad!name` STRING) AS SELECT SUM(x) \
             OVER (ORDER BY x ASC NULLS LAST) AS a, 'z' AS `bad!name` FROM UNNEST([3, NULL, 1]) x",
            ILLEGAL_FIELD,
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_anz_ctas (a INT64, s STRING COLLATE 'binary') AS SELECT \
             SUM(x) OVER (ORDER BY x ASC NULLS LAST) AS a, 'z' AS s FROM UNNEST([3, NULL, 1]) x",
            DDL_COLLATION,
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_anz_ctas (a INT64, b STRUCT<c INT64>) CLUSTER BY b AS \
             SELECT SUM(x) OVER (ORDER BY x ASC NULLS LAST) AS a, STRUCT(1 AS c) AS b \
             FROM UNNEST([3, NULL, 1]) x",
            "CLUSTER BY columns may only have simple types, but column b has type STRUCT<c INT64>",
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_anz_ctas (a INT64, PRIMARY KEY (a)) AS SELECT SUM(x) \
             OVER (ORDER BY x ASC NULLS LAST) AS a FROM UNNEST([3, NULL, 1]) x",
            "Enforcement of primary keys is not supported",
        ),
        agrees(
            "CREATE MATERIALIZED VIEW sq_scratch.anz_mv5 (k, a) AS SELECT id AS k, SUM(id) OVER \
             (ORDER BY id ASC NULLS LAST) AS a FROM sq_scratch.gt_person",
            "Explicit column lists not supported for MATERIALIZED VIEW",
        ),
        agrees(
            "@{made_up_hint=5} CREATE MATERIALIZED VIEW sq_scratch.anz_mv5 AS SELECT id AS k, \
             SUM(id) OVER (ORDER BY id ASC NULLS LAST) AS a FROM sq_scratch.gt_person",
            "Hints (@{...}) are unsupported.",
        ),
    ]);
}

#[test]
fn the_range_clause_sentence_leads_nine_rules_measured_one_at_a_time() {
    assert_ordering(&[
        agrees(
            "SELECT SUM(x) OVER (ORDER BY x ASC NULLS LAST) AS `bad!name` \
             FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_LAST,
        ),
        agrees(
            "SELECT AS VALUE SUM(x) OVER (ORDER BY x ASC NULLS LAST) FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_LAST,
        ),
        agrees(
            "SELECT AS VALUE STRUCT(SUM(x) OVER (ORDER BY x ASC NULLS LAST) AS `bad!name`) \
             FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_LAST,
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_anz_ctas (a INT64, _partition_zz STRING) AS SELECT SUM(x) \
             OVER (ORDER BY x ASC NULLS LAST) AS a, 'z' AS _partition_zz \
             FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_LAST,
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_anz_ctas CLUSTER BY a, a AS SELECT SUM(x) OVER (ORDER BY \
             x ASC NULLS LAST) AS a FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_LAST,
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_anz_ctas CLUSTER BY a, b, c, d, e AS SELECT SUM(x) OVER \
             (ORDER BY x ASC NULLS LAST) AS a, 1 AS b, 2 AS c, 3 AS d, 4 AS e \
             FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_LAST,
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_anz_ctas CLUSTER BY b AS SELECT SUM(x) OVER (ORDER BY x \
             ASC NULLS LAST) AS a, CAST('z' AS BYTES) AS b FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_LAST,
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_anz_ctas (a INT64, PRIMARY KEY () NOT ENFORCED) AS \
             SELECT SUM(x) OVER (ORDER BY x ASC NULLS LAST) AS a FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_LAST,
        ),
        agrees(
            "SELECT @{made_up_hint=5} SUM(x) OVER (ORDER BY x ASC NULLS LAST) AS a \
             FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_LAST,
        ),
        agrees(
            "CREATE MATERIALIZED VIEW sq_scratch.anz_mv5 CLUSTER BY k, k AS SELECT id AS k, \
             SUM(id) OVER (ORDER BY id ASC NULLS LAST) AS a FROM sq_scratch.gt_person",
            RANGE_NULLS_LAST,
        ),
    ]);
}

#[test]
fn the_range_clause_rule_takes_each_checking_kind_from_its_own_measurement() {
    const NO_PRIMARY_KEY_ON_THE_REFERENCED_TABLE: &str = "an unenforced foreign key the port \
        answers nothing about outranks this rule at the service -- \
        `Checking::UnansweredForeignKey`.";
    assert_ordering(&[
        agrees(
            "CREATE OR REPLACE VIEW sq_scratch.anz_v AS SELECT SUM(x) OVER (ORDER BY x ASC NULLS \
             LAST) AS a FROM UNNEST([3, NULL, 1]) x",
            ACCEPTED_OUTRIGHT,
        ),
        agrees(
            "CREATE OR REPLACE TABLE FUNCTION sq_scratch.zz_anz_tf() AS SELECT SUM(x) OVER \
             (ORDER BY x ASC NULLS LAST) AS a FROM UNNEST([3, NULL, 1]) x",
            ACCEPTED_OUTRIGHT,
        ),
        agrees(
            "CREATE MATERIALIZED VIEW sq_scratch.anz_mv5 AS SELECT id AS k, SUM(id) OVER \
             (ORDER BY id ASC NULLS LAST) AS a FROM sq_scratch.gt_person",
            RANGE_NULLS_LAST,
        ),
        agrees(
            "CREATE TABLE sq_scratch.zz_anz_ctas AS SELECT SUM(x) OVER (ORDER BY x ASC NULLS \
             LAST) AS a FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_LAST,
        ),
        agrees(
            "ASSERT (SELECT COUNT(*) FROM (SELECT SUM(x) OVER (ORDER BY x ASC NULLS LAST) AS a \
             FROM UNNEST([3, NULL, 1]) x)) > 0",
            RANGE_NULLS_LAST,
        ),
        agrees(
            "CREATE TEMP TABLE zz_anz_tt AS SELECT SUM(x) OVER (ORDER BY x ASC NULLS LAST) AS a \
             FROM UNNEST([3, NULL, 1]) x",
            A_LONE_TEMPORARY_TABLE_WANTS_A_SCRIPT,
        ),
        diverges(
            "CREATE TABLE sq_scratch.zz_anz_ctas (a INT64, b INT64, FOREIGN KEY (b) REFERENCES \
             sq_scratch.gt_person(id) NOT ENFORCED) AS SELECT SUM(x) OVER (ORDER BY x ASC NULLS \
             LAST) AS a, 1 AS b FROM UNNEST([3, NULL, 1]) x",
            ACCEPTED_OUTRIGHT,
            "Table sq_scratch.gt_person does not have Primary Key constraints",
            NO_PRIMARY_KEY_ON_THE_REFERENCED_TABLE,
        ),
    ]);
}

#[test]
fn the_range_clause_rule_reads_the_frame_of_every_call_sharing_one_window() {
    assert_ordering(&[
        agrees(
            "SELECT SUM(x) OVER (ORDER BY x ASC NULLS LAST) AS a, SUM(x) OVER (ORDER BY x DESC \
             NULLS FIRST) AS b FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_LAST,
        ),
        agrees(
            "SELECT SUM(x) OVER (ORDER BY x DESC NULLS FIRST) AS a, SUM(x) OVER (ORDER BY x ASC \
             NULLS LAST) AS b FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_FIRST,
        ),
        agrees(
            "SELECT ROW_NUMBER() OVER (ORDER BY x ASC NULLS LAST) AS a, SUM(x) OVER (ORDER BY x \
             ASC NULLS LAST) AS b FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_LAST,
        ),
        agrees(
            "SELECT SUM(x) OVER (ORDER BY x ASC NULLS LAST ROWS BETWEEN UNBOUNDED PRECEDING AND \
             CURRENT ROW) AS a, ROW_NUMBER() OVER (ORDER BY x ASC NULLS LAST) AS b \
             FROM UNNEST([3, NULL, 1]) x",
            ACCEPTED_OUTRIGHT,
        ),
        agrees(
            "SELECT SUM(x) OVER (ORDER BY x ASC NULLS LAST ROWS BETWEEN UNBOUNDED PRECEDING AND \
             CURRENT ROW) AS a, AVG(x) OVER (ORDER BY x ASC NULLS LAST) AS b \
             FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_LAST,
        ),
        agrees(
            "SELECT SUM(x) OVER (PARTITION BY x ORDER BY x ASC NULLS LAST ROWS BETWEEN UNBOUNDED \
             PRECEDING AND CURRENT ROW) AS a, SUM(x) OVER (PARTITION BY x ORDER BY x DESC NULLS \
             FIRST) AS b FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_FIRST,
        ),
        agrees(
            "SELECT SUM(x) OVER w FROM UNNEST([3, NULL, 1]) x WINDOW w AS (ORDER BY x ASC NULLS \
             LAST)",
            RANGE_NULLS_LAST,
        ),
        agrees(
            "SELECT SUM(x) OVER (w ROWS BETWEEN UNBOUNDED PRECEDING AND CURRENT ROW) \
             FROM UNNEST([3, NULL, 1]) x WINDOW w AS (ORDER BY x ASC NULLS LAST)",
            ACCEPTED_OUTRIGHT,
        ),
        agrees(
            "SELECT x FROM UNNEST([3, NULL, 1]) x QUALIFY SUM(x) OVER (ORDER BY x ASC NULLS \
             LAST) > 0",
            RANGE_NULLS_LAST,
        ),
        agrees(
            "SELECT 1 AS n |> EXTEND SUM(n) OVER (ORDER BY n ASC NULLS LAST) AS a",
            RANGE_NULLS_LAST,
        ),
    ]);
}

#[test]
fn the_range_clause_rule_answers_across_depths_the_way_its_neighbours_do() {
    const THE_SET_OPERATION_IS_THE_OUTER_BLOCKS: &str = "the service answers the *innermost* \
        query block's violation - here the analytic call in the first set-operation arm - while \
        `validate` reaches set_operation_composite_column first. The row below swaps the depths \
        and the two agree.";
    const THE_AGGREGATE_IS_THE_OUTER_BLOCKS: &str = "the service answers the innermost block's \
        violation -- the analytic call in the subquery -- and this pass answers the aggregate, \
        which leads it. The row above swaps the depths and the two agree.";
    assert_ordering(&[
        diverges(
            "SELECT SUM(x) OVER (ORDER BY x ASC NULLS LAST) AS a, [STRUCT(1 AS b)] AS c \
             FROM UNNEST([3, NULL, 1]) x UNION DISTINCT SELECT 1, [STRUCT(2 AS b)]",
            "Type ARRAY is not supported in UNION DISTINCT operation",
            RANGE_NULLS_LAST,
            THE_SET_OPERATION_IS_THE_OUTER_BLOCKS,
        ),
        agrees(
            "SELECT SUM(x) OVER (ORDER BY x ASC NULLS LAST) AS a FROM (SELECT [STRUCT(1 AS b)] AS \
             c UNION DISTINCT SELECT [STRUCT(2 AS b)]) CROSS JOIN UNNEST([3, NULL, 1]) x",
            "Type ARRAY is not supported in UNION DISTINCT operation",
        ),
        agrees(
            "SELECT (SELECT SUM(y) OVER (ORDER BY y ASC NULLS LAST) FROM UNNEST([1]) y LIMIT 1) \
             AS a, ARRAY_AGG(z ORDER BY z DESC NULLS FIRST) AS b FROM UNNEST([1]) z",
            AGGREGATE_NULLS_FIRST,
        ),
        agrees(
            "SELECT SUM(y) OVER (ORDER BY y ASC NULLS LAST) AS a FROM (SELECT ARRAY_AGG(x ORDER \
             BY x DESC NULLS FIRST)[OFFSET(0)] AS y FROM UNNEST([3, NULL, 1]) x)",
            AGGREGATE_NULLS_FIRST,
        ),
        diverges(
            "SELECT ARRAY_AGG(z ORDER BY z DESC NULLS FIRST) AS b FROM (SELECT SUM(x) OVER \
             (ORDER BY x ASC NULLS LAST) AS z FROM UNNEST([3, NULL, 1]) x)",
            AGGREGATE_NULLS_FIRST,
            RANGE_NULLS_LAST,
            THE_AGGREGATE_IS_THE_OUTER_BLOCKS,
        ),
    ]);
}

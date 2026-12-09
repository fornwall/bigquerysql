use super::{
    ACCEPTED, analyzed, assert_outcomes, assert_resolves, assert_unsupported, rejected, resolved,
};
use bigquerysql::ErrorKind;
use bigquerysql::resolved as r;

#[test]
fn match_recognize_resolves_pattern_definitions_and_measures() {
    let sql = "SELECT m FROM t MATCH_RECOGNIZE(
        ORDER BY x
        MEASURES max(A.x) AS m
        AFTER MATCH SKIP TO NEXT ROW
        PATTERN (^ A+? $)
        DEFINE A AS x > 0)";
    let dump = resolved(sql);
    assert!(dump.contains("MatchRecognizeScan"), "{dump}");
    assert!(dump.contains("pattern: (^ A{"), "{dump}");
    assert!(dump.contains("define A:"), "{dump}");
    assert!(dump.contains("after_match_skip: NEXT ROW"), "{dump}");
    assert!(dump.contains("measure: $agg1#"), "{dump}");

    let pipe = resolved(
        "FROM t
         |> MATCH_RECOGNIZE(
              ORDER BY x MEASURES max(A.x) AS m PATTERN (A) DEFINE A AS true)",
    );
    assert!(pipe.contains("MatchRecognizeScan"), "{pipe}");
    assert!(pipe.contains("m := $match_recognize.m#"), "{pipe}");
}

#[test]
fn a_match_recognize_partition_groups_its_written_field_path() {
    assert_resolves(&[
        "SELECT m FROM (SELECT 1 AS x, STRUCT(2 AS f) AS y) MATCH_RECOGNIZE(PARTITION BY y.f \
         ORDER BY x MEASURES y.f AS m PATTERN (a) DEFINE a AS TRUE)",
        "SELECT m FROM (SELECT 1 AS x, STRUCT(2 AS f) AS y) MATCH_RECOGNIZE(PARTITION BY y.f \
         ORDER BY x MEASURES y.f + 1 AS m PATTERN (a) DEFINE a AS TRUE)",
        "SELECT m FROM (SELECT 1 AS x, STRUCT(2 AS f) AS y) MATCH_RECOGNIZE(PARTITION BY y.f \
         ORDER BY x MEASURES MAX(y.f) AS m PATTERN (a) DEFINE a AS TRUE)",
        "SELECT m, x FROM (SELECT 1 AS x, STRUCT(2 AS f) AS y) MATCH_RECOGNIZE(PARTITION BY \
         y.f, x ORDER BY x MEASURES y.f AS m PATTERN (a) DEFINE a AS TRUE)",
        "SELECT m FROM (SELECT 1 AS x, STRUCT(STRUCT(2 AS g) AS f) AS y) \
         MATCH_RECOGNIZE(PARTITION BY y.f.g ORDER BY x MEASURES y.f.g AS m PATTERN (a) \
         DEFINE a AS TRUE)",
        "SELECT m FROM (SELECT 1 AS x, 2 AS z) MATCH_RECOGNIZE(PARTITION BY z ORDER BY x \
         MEASURES z AS m PATTERN (a) DEFINE a AS TRUE)",
    ]);
    // a shorter path, a sibling field and a non-path partition stay ungrouped
    assert_outcomes(&[
        (
            "SELECT m FROM (SELECT 1 AS x, STRUCT(2 AS f) AS y) MATCH_RECOGNIZE(PARTITION BY y.f \
                 ORDER BY x MEASURES y AS m PATTERN (a) DEFINE a AS TRUE)",
            "MATCH_RECOGNIZE MEASURES clause expression references column y which is neither \
                 grouped nor aggregated at [1:105]",
        ),
        (
            "SELECT m FROM (SELECT 1 AS x, STRUCT(2 AS f, 3 AS g) AS y) \
                 MATCH_RECOGNIZE(PARTITION BY y.f ORDER BY x MEASURES y.g AS m PATTERN (a) \
                 DEFINE a AS TRUE)",
            "MATCH_RECOGNIZE MEASURES clause expression references y.g which is neither grouped \
                 nor aggregated at [1:113]",
        ),
        (
            "SELECT m FROM (SELECT 1 AS x, STRUCT(STRUCT(2 AS g) AS f) AS y) \
                 MATCH_RECOGNIZE(PARTITION BY y.f.g ORDER BY x MEASURES y.f AS m PATTERN (a) \
                 DEFINE a AS TRUE)",
            "MATCH_RECOGNIZE MEASURES clause expression references y.f which is neither grouped \
                 nor aggregated at [1:120]",
        ),
        (
            "SELECT m FROM (SELECT 1 AS x, 2 AS z) MATCH_RECOGNIZE(PARTITION BY z + 1 ORDER BY x \
                 MEASURES z + 1 AS m PATTERN (a) DEFINE a AS TRUE)",
            "MATCH_RECOGNIZE MEASURES clause expression references column z which is neither \
                 grouped nor aggregated at [1:94]",
        ),
    ]);
}

#[test]
fn match_recognize_refuses_array_scans_and_bad_options() {
    assert_outcomes(&[
        (
            "SELECT m FROM UNNEST([1]) x MATCH_RECOGNIZE(
             ORDER BY x MEASURES max(x) AS m PATTERN (A) DEFINE A AS true)",
            "MATCH_RECOGNIZE is not allowed with array scans at [1:29]",
        ),
        (
            "SELECT * FROM t MATCH_RECOGNIZE(
          ORDER BY x MEASURES max(x) AS m PATTERN (A) DEFINE A AS true
          OPTIONS(use_longest_match = true, use_longest_match = false))",
            "MATCH_RECOGNIZE option `use_longest_match` cannot be specified multiple times at [3:45]",
        ),
        (
            "SELECT * FROM t MATCH_RECOGNIZE(
          ORDER BY x MEASURES max(x) AS m PATTERN (A) DEFINE A AS true
          OPTIONS(use_longest_match = true IS NOT NULL))",
            "MATCH_RECOGNIZE option `use_longest_match` requires a boolean literal or parameter at [3:19]",
        ),
    ]);
    // BigQuery answered these over a table and column with longer names, 16 columns later
    assert_outcomes(&[
        (
            "SELECT * FROM t MATCH_RECOGNIZE(ORDER BY x MEASURES max(x) AS m PATTERN (A) \
             DEFINE A AS true OPTIONS(use_longest_match += true))",
            "Operators '+=' and '-=' are not allowed for option use_longest_match at [1:102]",
        ),
        (
            "SELECT * FROM t MATCH_RECOGNIZE(ORDER BY x MEASURES max(x) AS m PATTERN (A) \
             DEFINE A AS true OPTIONS(use_longest_match = CAST(COUNT(*) AS BOOL)))",
            "Aggregate function COUNT(*) not allowed in option at [1:127]",
        ),
    ]);
}

#[test]
fn a_match_recognize_function_is_an_ordinary_scalar_call() {
    let inside =
        |body: &str| format!("SELECT * FROM (SELECT 1 AS x) MATCH_RECOGNIZE (ORDER BY x {body})");
    assert_outcomes(&[
        (
            inside("MEASURES MATCH_NUMBER(DISTINCT) AS m PATTERN (a) DEFINE a AS TRUE"),
            "Non-aggregate function MATCH_NUMBER cannot be called with DISTINCT at [1:68]",
        ),
        (
            inside("MEASURES COUNT(*) AS c PATTERN (a) DEFINE a AS PREV(DISTINCT x) IS NULL"),
            "Non-aggregate function PREV cannot be called with DISTINCT at [1:106]",
        ),
        (
            inside("MEASURES COUNT(*) AS c PATTERN (a) DEFINE a AS PREV(x ORDER BY x) IS NULL"),
            "ORDER BY in arguments is not supported on scalar functions at [1:113]",
        ),
        (
            inside("MEASURES SAFE.MATCH_NUMBER() AS m PATTERN (a) DEFINE a AS TRUE"),
            "Function MATCH_NUMBER does not support SAFE error mode at [1:68]",
        ),
    ]);
    assert_unsupported(&[
        &inside("MEASURES (1).MATCH_NUMBER() AS m PATTERN (a) DEFINE a AS TRUE"),
        &inside("MEASURES COUNT(*) AS c PATTERN (a) DEFINE a AS (x).PREV() IS NULL"),
        &inside("MEASURES COUNT(*) AS c PATTERN (a) DEFINE a AS NEXT(x IGNORE NULLS) IS NULL"),
    ]);
}

#[test]
fn a_match_recognize_function_is_refused_outside_its_clause() {
    // PREV and NEXT need DEFINE, the others MEASURES; only `SAFE.` outranks that gate
    assert_outcomes(&[
        (
            "SELECT PREV(1)",
            "function PREV must be directly inside a MATCH_RECOGNIZE's DEFINE clause, without \
             any enclosing subquery at [1:8]",
        ),
        (
            "SELECT NEXT(1)",
            "function NEXT must be directly inside a MATCH_RECOGNIZE's DEFINE clause, without \
             any enclosing subquery at [1:8]",
        ),
        (
            "SELECT PREV(1, 2)",
            "function PREV must be directly inside a MATCH_RECOGNIZE's DEFINE clause, without \
             any enclosing subquery at [1:8]",
        ),
        (
            "SELECT PREV(DISTINCT 1)",
            "function PREV must be directly inside a MATCH_RECOGNIZE's DEFINE clause, without \
             any enclosing subquery at [1:8]",
        ),
        (
            "SELECT (1).PREV()",
            "function PREV must be directly inside a MATCH_RECOGNIZE's DEFINE clause, without \
             any enclosing subquery at [1:12]",
        ),
        (
            "SELECT SAFE.PREV(1)",
            "Function PREV does not support SAFE error mode at [1:8]",
        ),
        (
            "SELECT 1 FROM (SELECT 1 AS x) WHERE PREV(x) > 0",
            "function PREV must be directly inside a MATCH_RECOGNIZE's DEFINE clause, without \
             any enclosing subquery at [1:37]",
        ),
        (
            "SELECT m FROM (SELECT 1 AS x) MATCH_RECOGNIZE(ORDER BY x MEASURES PREV(x) AS m \
             PATTERN (a) DEFINE a AS TRUE)",
            "function PREV must be directly inside a MATCH_RECOGNIZE's DEFINE clause, without \
             any enclosing subquery at [1:67]",
        ),
        (
            "SELECT m FROM (SELECT 1 AS x) MATCH_RECOGNIZE(ORDER BY PREV(x) MEASURES 1 AS m \
             PATTERN (a) DEFINE a AS TRUE)",
            "function PREV must be directly inside a MATCH_RECOGNIZE's DEFINE clause, without \
             any enclosing subquery at [1:56]",
        ),
        (
            "SELECT m FROM (SELECT 1 AS x) MATCH_RECOGNIZE(ORDER BY x MEASURES 1 AS m PATTERN \
             (a) DEFINE a AS (SELECT PREV(1)) > 0)",
            "function PREV must be directly inside a MATCH_RECOGNIZE's DEFINE clause, without \
             any enclosing subquery at [1:106]",
        ),
        (
            "SELECT MATCH_NUMBER()",
            "function MATCH_NUMBER can only be used inside a MATCH_RECOGNIZE's MEASURES clause \
             at [1:8]",
        ),
        (
            "SELECT MATCH_ROW_NUMBER()",
            "function MATCH_ROW_NUMBER can only be used inside a MATCH_RECOGNIZE's MEASURES \
             clause at [1:8]",
        ),
        (
            "SELECT CLASSIFIER()",
            "function CLASSIFIER can only be used inside a MATCH_RECOGNIZE's MEASURES clause \
             at [1:8]",
        ),
        (
            "SELECT MATCH_NUMBER(1)",
            "function MATCH_NUMBER can only be used inside a MATCH_RECOGNIZE's MEASURES clause \
             at [1:8]",
        ),
        (
            "SELECT MATCH_NUMBER(DISTINCT 1)",
            "function MATCH_NUMBER can only be used inside a MATCH_RECOGNIZE's MEASURES clause \
             at [1:8]",
        ),
        (
            "SELECT (1).MATCH_NUMBER()",
            "function MATCH_NUMBER can only be used inside a MATCH_RECOGNIZE's MEASURES clause \
             at [1:12]",
        ),
        (
            "SELECT SAFE.MATCH_NUMBER()",
            "Function MATCH_NUMBER does not support SAFE error mode at [1:8]",
        ),
        (
            "SELECT 1 FROM (SELECT 1 AS x) GROUP BY x HAVING MATCH_NUMBER() > 0",
            "function MATCH_NUMBER can only be used inside a MATCH_RECOGNIZE's MEASURES clause \
             at [1:49]",
        ),
        (
            "SELECT m FROM (SELECT 1 AS x) MATCH_RECOGNIZE(ORDER BY MATCH_NUMBER() MEASURES 1 \
             AS m PATTERN (a) DEFINE a AS TRUE)",
            "function MATCH_NUMBER can only be used inside a MATCH_RECOGNIZE's MEASURES clause \
             at [1:56]",
        ),
        (
            "SELECT m FROM (SELECT 1 AS x, 2 AS y) MATCH_RECOGNIZE(PARTITION BY MATCH_NUMBER() \
             ORDER BY x MEASURES 1 AS m PATTERN (a) DEFINE a AS TRUE)",
            "function MATCH_NUMBER can only be used inside a MATCH_RECOGNIZE's MEASURES clause \
             at [1:68]",
        ),
        (
            "SELECT m FROM (SELECT 1 AS x) MATCH_RECOGNIZE(ORDER BY x MEASURES 1 AS m PATTERN \
             (a) DEFINE a AS MATCH_NUMBER() > 0)",
            "function MATCH_NUMBER can only be used inside a MATCH_RECOGNIZE's MEASURES clause \
             at [1:98]",
        ),
        (
            "SELECT m FROM (SELECT 1 AS x) MATCH_RECOGNIZE(ORDER BY x MEASURES 1 AS m PATTERN \
             (a) DEFINE a AS CLASSIFIER() = 'a')",
            "function CLASSIFIER can only be used inside a MATCH_RECOGNIZE's MEASURES clause \
             at [1:98]",
        ),
        (
            "SELECT m FROM (SELECT 1 AS x) MATCH_RECOGNIZE(ORDER BY x MEASURES 1 AS m PATTERN \
             (a) DEFINE a AS (SELECT MATCH_NUMBER()) IS NOT NULL)",
            "function MATCH_NUMBER can only be used inside a MATCH_RECOGNIZE's MEASURES clause \
             at [1:106]",
        ),
    ]);
}

#[test]
fn a_state_function_in_a_measures_subquery_is_refused() {
    let inside = |body: &str| {
        format!(
            "SELECT m FROM (SELECT 1 AS x) MATCH_RECOGNIZE(ORDER BY x MEASURES {body} AS m \
             PATTERN (a) DEFINE a AS TRUE)"
        )
    };
    assert_outcomes(&[
        (
            inside("(SELECT MATCH_NUMBER())"),
            "MATCH_NUMBER must be called directly from the MEASURES clause, not from a subquery \
             at [1:75]",
        ),
        (
            inside("(SELECT MATCH_ROW_NUMBER())"),
            "MATCH_ROW_NUMBER must be called directly from the MEASURES clause, not from a \
             subquery at [1:75]",
        ),
        (
            inside("(SELECT CLASSIFIER())"),
            "CLASSIFIER must be called directly from the MEASURES clause, not from a subquery \
             at [1:75]",
        ),
        (
            inside("MAX((SELECT MATCH_NUMBER()))"),
            "MATCH_NUMBER must be called directly from the MEASURES clause, not from a subquery \
             at [1:79]",
        ),
    ]);
}

#[test]
fn measures_read_only_partitioning_or_aggregated_columns() {
    // MEASURES resolves against the scope its partitioning columns group, so a subquery inside
    // it names its own clause and a bare range variable is a `table alias`
    assert_outcomes(&[
        (
            "SELECT * FROM (SELECT 1 AS x, 2 AS y) MATCH_RECOGNIZE(ORDER BY x MEASURES y AS m \
             PATTERN (a) DEFINE a AS TRUE)",
            "MATCH_RECOGNIZE MEASURES clause expression references column y which is neither \
             grouped nor aggregated at [1:75]",
        ),
        (
            "SELECT * FROM (SELECT 1 AS x) MATCH_RECOGNIZE(ORDER BY x MEASURES x AS m PATTERN \
             (a) DEFINE a AS TRUE)",
            "MATCH_RECOGNIZE MEASURES clause expression references column x which is neither \
             grouped nor aggregated at [1:67]",
        ),
        (
            "SELECT * FROM (SELECT 1 AS x, STRUCT(2 AS f) AS y) MATCH_RECOGNIZE(ORDER BY x \
             MEASURES y.f AS m PATTERN (a) DEFINE a AS TRUE)",
            "MATCH_RECOGNIZE MEASURES clause expression references y.f which is neither grouped \
             nor aggregated at [1:88]",
        ),
        (
            "SELECT * FROM (SELECT 1 AS x, 2 AS y) tt MATCH_RECOGNIZE(ORDER BY x MEASURES tt.y \
             AS m PATTERN (a) DEFINE a AS TRUE)",
            "MATCH_RECOGNIZE MEASURES clause expression references tt.y which is neither \
             grouped nor aggregated at [1:78]",
        ),
        (
            "SELECT * FROM (SELECT 1 AS x, 2 AS y) tt MATCH_RECOGNIZE(ORDER BY x MEASURES tt AS \
             m PATTERN (a) DEFINE a AS TRUE)",
            "MATCH_RECOGNIZE MEASURES clause expression references table alias tt which is \
             neither grouped nor aggregated at [1:78]",
        ),
        (
            "SELECT * FROM (SELECT 1 AS x, 2 AS y) tt MATCH_RECOGNIZE(PARTITION BY y ORDER BY x \
             MEASURES tt AS m PATTERN (a) DEFINE a AS TRUE)",
            "MATCH_RECOGNIZE MEASURES clause expression references table alias tt which is \
             neither grouped nor aggregated at [1:93]",
        ),
        (
            "SELECT * FROM (SELECT 1 AS x, 2 AS y) MATCH_RECOGNIZE(ORDER BY x MEASURES COUNT(*) \
             AS c, y AS m PATTERN (a) DEFINE a AS TRUE)",
            "MATCH_RECOGNIZE MEASURES clause expression references column y which is neither \
             grouped nor aggregated at [1:90]",
        ),
        (
            "SELECT m FROM (SELECT 1 AS x, 2 AS y) MATCH_RECOGNIZE(PARTITION BY y+1 ORDER BY x \
             MEASURES y+1 AS m PATTERN (a) DEFINE a AS TRUE)",
            "MATCH_RECOGNIZE MEASURES clause expression references column y which is neither \
             grouped nor aggregated at [1:92]",
        ),
        (
            "SELECT * FROM (SELECT 1 AS x, 2 AS y) MATCH_RECOGNIZE(ORDER BY x MEASURES (SELECT \
             y) AS m PATTERN (a) DEFINE a AS TRUE)",
            "SELECT without FROM clause expression references column y which is neither grouped \
             nor aggregated at [1:83]",
        ),
        (
            "SELECT * FROM (SELECT 1 AS x, 2 AS y) MATCH_RECOGNIZE(PARTITION BY y ORDER BY x \
             MEASURES y AS m PATTERN (a) DEFINE a AS TRUE)",
            ACCEPTED,
        ),
        (
            "SELECT m FROM (SELECT 1 AS x, 2 AS y) MATCH_RECOGNIZE(PARTITION BY y ORDER BY x \
             MEASURES y+1 AS m PATTERN (a) DEFINE a AS TRUE)",
            ACCEPTED,
        ),
        (
            "SELECT m FROM (SELECT 1 AS x, 2 AS y) MATCH_RECOGNIZE(PARTITION BY y ORDER BY x \
             MEASURES (SELECT y) AS m PATTERN (a) DEFINE a AS TRUE)",
            ACCEPTED,
        ),
        (
            "SELECT m FROM (SELECT 1 AS x, 2 AS y) MATCH_RECOGNIZE(PARTITION BY y ORDER BY x \
             MEASURES y + MATCH_NUMBER() AS m PATTERN (a) DEFINE a AS TRUE)",
            ACCEPTED,
        ),
        (
            "SELECT * FROM (SELECT 1 AS x, 2 AS y) MATCH_RECOGNIZE(ORDER BY x MEASURES MAX(y) AS m \
             PATTERN (a) DEFINE a AS TRUE)",
            ACCEPTED,
        ),
    ]);
}

fn over_rows(measures: &str) -> String {
    format!(
        "SELECT * FROM (SELECT 1 AS x, 2 AS y, 'a' AS s) MATCH_RECOGNIZE(ORDER BY s MEASURES \
         {measures} PATTERN (A B) DEFINE A AS x < 10, B AS y >= 10)"
    )
}

#[test]
fn a_measures_aggregate_ranges_over_its_pattern_variable() {
    // every column an aggregate reads, its ORDER BY and GROUP BY included, picks the range
    for (measures, groups) in [
        ("ARRAY_AGG(1 ORDER BY A.x) AS m", vec![Some("A")]),
        ("MAX(A.x) + MIN(B.y) AS m", vec![Some("A"), Some("B")]),
        ("MAX(x) + MAX(MIN(x) GROUP BY y) AS m", vec![None]),
        ("COUNT(*) + MAX(b.x) AS m", vec![None, Some("B")]),
    ] {
        let sql = over_rows(measures);
        let statement = analyzed(&sql);
        let pinned: Vec<Option<&str>> = r::visit::Node::Statement(&statement)
            .descendants()
            .find_map(|node| match node.as_scan() {
                Some(r::Scan::MatchRecognize(scan)) => Some(
                    scan.measure_group_list
                        .iter()
                        .map(|group| group.pattern_variable_ref.as_deref())
                        .collect(),
                ),
                _ => None,
            })
            .expect("the statement holds a MATCH_RECOGNIZE");
        assert_eq!(pinned, groups, "for `{sql}`");
    }
}

#[test]
fn multi_level_aggregation_over_a_pattern_variable_is_unsupported() {
    // BigQuery fails internally on these (error 80038528), and no nesting refusal answers first
    for measures in [
        "MAX(MIN(A.x) GROUP BY A.y) AS m",
        "MAX(MIN(1) GROUP BY A.y) AS m",
        "ARRAY_AGG(MIN(A.x) IGNORE NULLS GROUP BY A.y) AS m",
        "MAX(SUM(A.x) WHERE A.x > 0 GROUP BY A.y) AS m",
        "MAX(A.y + SUM(A.y + MIN(A.x) GROUP BY A.x) GROUP BY A.y) AS m",
        "MAX(y + SUM(y + MIN(x) GROUP BY x) GROUP BY y) + \
         MAX(B.y + SUM(B.y + MIN(B.x) GROUP BY B.x) GROUP BY B.y) AS m",
    ] {
        let sql = over_rows(measures);
        let error = rejected(&sql);
        assert!(
            error.kind() == ErrorKind::Unsupported
                && error.message().contains("ranges over a pattern variable"),
            "for `{sql}`: {error:?}"
        );
    }
    // BigQuery answers these refusals ahead of its internal failure
    assert_outcomes(&[
        (
            over_rows("ANY_VALUE(ARRAY_AGG(A.x ORDER BY A.x) GROUP BY A.y) AS m"),
            "Multi-level aggregation not supported in ARRAY_AGG without IGNORE NULLS behavior",
        ),
        (
            over_rows("MAX(A.y GROUP BY A.y) AS m"),
            "Function max has empty aggregate function list. This is not supported in \
                 multi-level aggregation.",
        ),
        (
            over_rows("MAX(SUM(A.x WHERE A.x > 0) GROUP BY A.y) AS m"),
            "inner aggregate function sum does not support WHERE clause.",
        ),
        (
            over_rows("MAX(MIN(A.x) GROUP BY A.y, (SELECT 1)) AS m"),
            "Subquery in unsupported location: GroupRowsScan.",
        ),
        (
            over_rows("MAX(y + SUM(y + MIN(x) GROUP BY x) GROUP BY y) AS m"),
            "In multi-level aggregation, we only support at most two levels of aggregation \
                 and the input to the inner aggregate function call should only contain scalar \
                 expressions. Aggregate function max violates this requirement.",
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
fn a_match_recognize_option_value_is_checked_before_its_own_rules() {
    assert_outcomes(&[
        (
            mr!("use_longest_match += 1"),
            "Option use_longest_match value has type INT64 which cannot be coerced to \
                   expected type BOOL at [1:140]",
        ),
        (
            mr!("use_longest_match = foo"),
            "Option use_longest_match value has type STRING which cannot be coerced to \
                   expected type BOOL at [1:139]",
        ),
        (
            mr!("nosuchopt = 1 + 'a'"),
            "Unknown option: nosuchopt at [1:119]",
        ),
        (
            mr!("nosuchopt += 1"),
            "Unknown option: nosuchopt at [1:119]",
        ),
        (
            mr!("description += ['a']"),
            "Unknown option: description at [1:119]",
        ),
        (
            mr!("use_longest_match += true"),
            "Operators '+=' and '-=' are not allowed for option use_longest_match at [1:119]",
        ),
        (
            mr!("use_longest_match = true, use_longest_match = false"),
            "MATCH_RECOGNIZE option `use_longest_match` cannot be specified multiple times \
                   at [1:145]",
        ),
        (
            mr!("use_longest_match = true, use_longest_match = 1"),
            "Option use_longest_match value has type INT64 which cannot be coerced to \
                   expected type BOOL at [1:165]",
        ),
        (
            mr!("use_longest_match = 1, use_longest_match = true"),
            "Option use_longest_match value has type INT64 which cannot be coerced to \
                   expected type BOOL at [1:139]",
        ),
        (
            mr!("use_longest_match = true, nosuchopt = 1"),
            "Unknown option: nosuchopt at [1:145]",
        ),
        (
            mr!("nosuchopt = 1, use_longest_match = true"),
            "Unknown option: nosuchopt at [1:119]",
        ),
        (
            mr!("use_longest_match = true, use_longest_match += true"),
            "Operators '+=' and '-=' are not allowed for option use_longest_match at [1:145]",
        ),
        (
            mr!("use_longest_match = NULL"),
            "MATCH_RECOGNIZE option `use_longest_match` cannot be NULL at [1:119]",
        ),
        (
            mr!("use_longest_match = NULL, use_longest_match = false"),
            "MATCH_RECOGNIZE option `use_longest_match` cannot be NULL at [1:119]",
        ),
        (
            mr!("use_longest_match = false, use_longest_match = NULL"),
            "MATCH_RECOGNIZE option `use_longest_match` cannot be specified multiple times \
                   at [1:146]",
        ),
        (
            mr!("use_longest_match = true IS NOT NULL"),
            "MATCH_RECOGNIZE option `use_longest_match` requires a boolean literal or \
                   parameter at [1:119]",
        ),
        (
            mr!("use_longest_match = (SELECT true)"),
            "MATCH_RECOGNIZE option `use_longest_match` requires a boolean literal or \
                   parameter at [1:119]",
        ),
        (
            mr!("use_longest_match = COUNT(*)"),
            "Aggregate function COUNT(*) not allowed in option at [1:139]",
        ),
        (
            mr!("use_longest_match = nosuchcolumn.field"),
            "Unrecognized name: nosuchcolumn at [1:139]",
        ),
        (
            mr!("use_longest_match = CAST(1 AS BOOL), use_longest_match = true"),
            "MATCH_RECOGNIZE option `use_longest_match` cannot be specified multiple times \
                   at [1:156]",
        ),
        (
            mr!("use_longest_match += nosuchcolumn.field"),
            "Unrecognized name: nosuchcolumn at [1:140]",
        ),
        (
            mr!("use_longest_match = true, use_longest_match = (SELECT true)"),
            "MATCH_RECOGNIZE option `use_longest_match` cannot be specified multiple times \
                   at [1:145]",
        ),
        (
            mr!("use_longest_match = (SELECT true), use_longest_match = true"),
            "MATCH_RECOGNIZE option `use_longest_match` requires a boolean literal or \
                   parameter at [1:119]",
        ),
    ]);
}

// BigQuery declares one MATCH_RECOGNIZE option, typed BOOL, ahead of upstream's checks: an
// unknown name answers `Unknown option:` and a non-BOOL value the coercion sentence, so
// upstream's `Unrecognized MATCH_RECOGNIZE option` and `requires a boolean value` never answer.
#[test]
fn use_longest_match_is_the_only_match_recognize_option() {
    assert_outcomes(&[
        (mr!("nosuchopt = 1"), "Unknown option: nosuchopt at [1:119]"),
        (
            mr!("description = 'a'"),
            "Unknown option: description at [1:119]",
        ),
        (
            mr!("`use longest match` = 1"),
            "Unknown option: `use longest match` at [1:119]",
        ),
        (
            mr!("USE_LONGEST_MATCH = 1"),
            "Option USE_LONGEST_MATCH value has type INT64 which cannot be coerced to expected \
               type BOOL at [1:139]",
        ),
        (
            mr!("use_longest_match = 1"),
            "Option use_longest_match value has type INT64 which cannot be coerced to expected \
               type BOOL at [1:139]",
        ),
        (
            mr!("use_longest_match = 'a'"),
            "Option use_longest_match value has type STRING which cannot be coerced to expected \
               type BOOL at [1:139]",
        ),
        (
            mr!("use_longest_match = ['a']"),
            "Option use_longest_match value has type ARRAY<STRING> which cannot be coerced to \
               expected type BOOL at [1:139]",
        ),
        (
            mr!("use_longest_match = STRUCT(1 AS a)"),
            "Option use_longest_match value has type STRUCT<a INT64> which cannot be coerced to \
               expected type BOOL at [1:139]",
        ),
    ]);
}

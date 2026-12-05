use super::{analyzed, assert_messages_with_evidence, assert_unsupported, catalog, err, resolved};
use bigquerysql::Error;
use bigquerysql::analyze;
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
}

#[test]
fn a_match_recognize_partition_registers_the_field_path_it_was_written_as() {
    const EVIDENCE: &str = "a MATCH_RECOGNIZE PARTITION BY entry is a grouping key of the \
        MEASURES clause under the path it was written as, not only as the column the analytic \
        pass minted for it. Every row below matches BigQuery";
    for sql in [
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
    ] {
        analyze(sql, &catalog()).unwrap_or_else(|e| {
            panic!("{EVIDENCE}, and it accepts this one outright.\n{sql}\n{e}")
        });
    }

    assert_messages_with_evidence(
        &[
            (
                "SELECT m FROM (SELECT 1 AS x, STRUCT(2 AS f) AS y) MATCH_RECOGNIZE(PARTITION BY y.f \
                 ORDER BY x MEASURES y AS m PATTERN (a) DEFINE a AS TRUE)",
                "MATCH_RECOGNIZE MEASURES clause expression references column y which is neither \
                 grouped nor aggregated",
            ),
            (
                "SELECT m FROM (SELECT 1 AS x, STRUCT(2 AS f, 3 AS g) AS y) \
                 MATCH_RECOGNIZE(PARTITION BY y.f ORDER BY x MEASURES y.g AS m PATTERN (a) \
                 DEFINE a AS TRUE)",
                "MATCH_RECOGNIZE MEASURES clause expression references y.g which is neither grouped \
                 nor aggregated",
            ),
            (
                "SELECT m FROM (SELECT 1 AS x, STRUCT(STRUCT(2 AS g) AS f) AS y) \
                 MATCH_RECOGNIZE(PARTITION BY y.f.g ORDER BY x MEASURES y.f AS m PATTERN (a) \
                 DEFINE a AS TRUE)",
                "MATCH_RECOGNIZE MEASURES clause expression references y.f which is neither grouped \
                 nor aggregated",
            ),
            (
                "SELECT m FROM (SELECT 1 AS x, 2 AS z) MATCH_RECOGNIZE(PARTITION BY z + 1 ORDER BY x \
                 MEASURES z + 1 AS m PATTERN (a) DEFINE a AS TRUE)",
                "MATCH_RECOGNIZE MEASURES clause expression references column z which is neither \
                 grouped nor aggregated",
            ),
        ],
        &format!(
            "{EVIDENCE}, and it refuses this one with exactly this sentence: the registration \
             is not a blanket permission — a shorter path, a sibling field and a partition that \
             is not a field path at all are all ungrouped"
        ),
    );
}

#[test]
fn match_recognize_pipe_and_frontier_errors_are_explicit() {
    let pipe = resolved(
        "FROM t
         |> MATCH_RECOGNIZE(
              ORDER BY x MEASURES max(A.x) AS m PATTERN (A) DEFINE A AS true)",
    );
    assert!(pipe.contains("MatchRecognizeScan"), "{pipe}");
    assert!(pipe.contains("m := $match_recognize.m#"), "{pipe}");

    let array = err("SELECT m FROM UNNEST([1]) x MATCH_RECOGNIZE(
             ORDER BY x MEASURES max(x) AS m PATTERN (A) DEFINE A AS true)");
    assert!(matches!(
        array,
        Error::Analysis { message, .. }
            if message == "MATCH_RECOGNIZE is not allowed with array scans"
    ));
}

#[test]
fn match_recognize_options_are_refused_the_way_every_option_list_is() {
    assert_eq!(
        err("SELECT * FROM t MATCH_RECOGNIZE(
          ORDER BY x MEASURES max(x) AS m PATTERN (A) DEFINE A AS true
          OPTIONS(use_longest_match = true, use_longest_match = false))")
        .message(),
        "MATCH_RECOGNIZE option `use_longest_match` cannot be specified multiple times"
    );
    assert_eq!(
        err("SELECT * FROM t MATCH_RECOGNIZE(
          ORDER BY x MEASURES max(x) AS m PATTERN (A) DEFINE A AS true
          OPTIONS(use_longest_match = true IS NOT NULL))")
        .message(),
        "MATCH_RECOGNIZE option `use_longest_match` requires a boolean literal or parameter"
    );
    assert_eq!(
        err(
            "SELECT * FROM t MATCH_RECOGNIZE(ORDER BY x MEASURES max(x) AS m PATTERN (A) \
             DEFINE A AS true OPTIONS(use_longest_match += true))"
        )
        .bigquery_string(),
        "Operators '+=' and '-=' are not allowed for option use_longest_match at [1:102]",
        "every options list reaches this sentence through one funnel, MATCH_RECOGNIZE's \
         included, and it anchors on the option *name*. Both callers are measured (dry runs \
         2026-07-31): the service answered `SELECT * FROM sq_scratch.pk_t MATCH_RECOGNIZE(... \
         OPTIONS(use_longest_match += true))` with `Operators '+=' and '-=' are not allowed for \
         option use_longest_match at [1:118]`, and `ALTER TABLE sq_scratch.pk_t SET OPTIONS \
         (description += 'x')` with `... for option description at [1:42]`. The column differs \
         from 118 only because this catalog spells the table `t` and the column `x`.",
    );
    assert_eq!(
        err(
            "SELECT * FROM t MATCH_RECOGNIZE(ORDER BY x MEASURES max(x) AS m PATTERN (A) \
             DEFINE A AS true OPTIONS(use_longest_match = CAST(COUNT(*) AS BOOL)))"
        )
        .message(),
        "Aggregate function COUNT(*) not allowed in option",
        "a MATCH_RECOGNIZE option value resolves under the same clause word every other option \
         list uses. Measured: `SELECT * FROM sq_scratch.pk_t MATCH_RECOGNIZE(... \
         OPTIONS(use_longest_match = CAST(COUNT(*) AS BOOL)))` answered `Aggregate function \
         COUNT(*) not allowed in option at [1:143]` (dry run 2026-07-31).",
    );
}

#[test]
fn a_match_recognize_navigation_or_state_call_is_the_scalar_function_upstream_resolves() {
    let inside =
        |body: &str| format!("SELECT * FROM (SELECT 1 AS x) MATCH_RECOGNIZE (ORDER BY x {body})");
    for (body, expected) in [
        (
            "MEASURES MATCH_NUMBER(DISTINCT) AS m PATTERN (a) DEFINE a AS TRUE",
            "ERROR: Non-aggregate function MATCH_NUMBER cannot be called with DISTINCT [at 1:68]",
        ),
        (
            "MEASURES COUNT(*) AS c PATTERN (a) DEFINE a AS PREV(DISTINCT x) IS NULL",
            "ERROR: Non-aggregate function PREV cannot be called with DISTINCT [at 1:106]",
        ),
        (
            "MEASURES COUNT(*) AS c PATTERN (a) DEFINE a AS PREV(x ORDER BY x) IS NULL",
            "ERROR: ORDER BY in arguments is not supported on scalar functions [at 1:113]",
        ),
        (
            "MEASURES SAFE.MATCH_NUMBER() AS m PATTERN (a) DEFINE a AS TRUE",
            "ERROR: Function MATCH_NUMBER does not support SAFE error mode [at 1:68]",
        ),
    ] {
        assert_eq!(
            err(&inside(body)).upstream_string(),
            expected,
            "PREV, NEXT, MATCH_NUMBER and CLASSIFIER are ordinary non-aggregate functions to \
             the resolver, so a modifier on one answers with the sentence every other scalar \
             call answers with — each of these dry-runs to exactly this against \
             bigquerytest-503519 (2026-08-02)",
        );
    }
    assert_unsupported(&[
        &inside("MEASURES (1).MATCH_NUMBER() AS m PATTERN (a) DEFINE a AS TRUE"),
        &inside("MEASURES COUNT(*) AS c PATTERN (a) DEFINE a AS (x).PREV() IS NULL"),
        &inside("MEASURES COUNT(*) AS c PATTERN (a) DEFINE a AS NEXT(x IGNORE NULLS) IS NULL"),
    ]);
}

#[test]
fn the_five_match_recognize_special_functions_are_refused_outside_the_clause_each_belongs_to() {
    for (sql, reply) in [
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
    ] {
        let ours = err(sql).upstream_string();
        assert_eq!(
            ours,
            format!("ERROR: {}", reply.replace(" at [", " [at ")),
            "`{sql}`\n  real BigQuery, dry run against bigquerytest-503519 on 2026-08-04:\n    \
             {reply}\n  this port:\n    {ours}\n  PREV and NEXT need the DEFINE phase, the \
             other three the MEASURES phase, and every refusal in this table comes second to \
             that phase gate — DISTINCT, the argument modifiers and the arity included. Only \
             `SAFE.` outranks it.",
        );
    }
}

#[test]
fn a_match_recognize_state_function_called_from_a_measures_subquery_says_so() {
    let inside = |body: &str| {
        format!(
            "SELECT m FROM (SELECT 1 AS x) MATCH_RECOGNIZE(ORDER BY x MEASURES {body} AS m PATTERN (a) DEFINE a AS TRUE)"
        )
    };
    for (body, reply) in [
        (
            "(SELECT MATCH_NUMBER())",
            "MATCH_NUMBER must be called directly from the MEASURES clause, not from a subquery \
             at [1:75]",
        ),
        (
            "(SELECT MATCH_ROW_NUMBER())",
            "MATCH_ROW_NUMBER must be called directly from the MEASURES clause, not from a \
             subquery at [1:75]",
        ),
        (
            "(SELECT CLASSIFIER())",
            "CLASSIFIER must be called directly from the MEASURES clause, not from a subquery \
             at [1:75]",
        ),
        (
            "MAX((SELECT MATCH_NUMBER()))",
            "MATCH_NUMBER must be called directly from the MEASURES clause, not from a subquery \
             at [1:79]",
        ),
    ] {
        let sql = inside(body);
        let ours = err(&sql).upstream_string();
        assert_eq!(
            ours,
            format!("ERROR: {}", reply.replace(" at [", " [at ")),
            "`{sql}`\n  real BigQuery, dry run against bigquerytest-503519 on 2026-08-04:\n    \
             {reply}\n  this port:\n    {ours}\n  a MEASURES subquery keeps the clause but \
             loses the state, which is what \
             `Analyzer::inside_a_subquery_of_match_recognize_measures` remembers.",
        );
    }
}

#[test]
fn a_measures_expression_reads_only_what_the_partitioning_grouped_or_an_aggregate_produced() {
    for (sql, reply) in [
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
    ] {
        let ours = err(sql).upstream_string();
        assert_eq!(
            ours,
            format!("ERROR: {}", reply.replace(" at [", " [at ")),
            "`{sql}`\n  real BigQuery, dry run against bigquerytest-503519 on 2026-08-04:\n    \
             {reply}\n  this port:\n    {ours}\n  MEASURES resolves against the post-group-by \
             name scope its partitioning columns build, so this is the ordinary ungrouped \
             refusal under the clause name `MATCH_RECOGNIZE MEASURES clause` — which is why a \
             subquery inside MEASURES names *its own* clause, a field path is written as \
             written, and a bare range variable gets the `table alias` wording.",
        );
    }
    for sql in [
        "SELECT * FROM (SELECT 1 AS x, 2 AS y) MATCH_RECOGNIZE(PARTITION BY y ORDER BY x \
         MEASURES y AS m PATTERN (a) DEFINE a AS TRUE)",
        "SELECT m FROM (SELECT 1 AS x, 2 AS y) MATCH_RECOGNIZE(PARTITION BY y ORDER BY x \
         MEASURES y+1 AS m PATTERN (a) DEFINE a AS TRUE)",
        "SELECT m FROM (SELECT 1 AS x, 2 AS y) MATCH_RECOGNIZE(PARTITION BY y ORDER BY x \
         MEASURES (SELECT y) AS m PATTERN (a) DEFINE a AS TRUE)",
        "SELECT m FROM (SELECT 1 AS x, 2 AS y) MATCH_RECOGNIZE(PARTITION BY y ORDER BY x \
         MEASURES y + MATCH_NUMBER() AS m PATTERN (a) DEFINE a AS TRUE)",
        "SELECT * FROM (SELECT 1 AS x, 2 AS y) MATCH_RECOGNIZE(ORDER BY x MEASURES MAX(y) AS m \
         PATTERN (a) DEFINE a AS TRUE)",
    ] {
        analyze(sql, &catalog()).expect(
            "the service accepts each of these, dry-run against bigquerytest-503519 on \
             2026-08-04: a partitioning column is grouped in MEASURES, an aggregate produces \
             its own, and MATCH_NUMBER() is neither",
        );
    }
}

fn over_rows(measures: &str) -> String {
    format!(
        "SELECT * FROM (SELECT 1 AS x, 2 AS y, 'a' AS s) MATCH_RECOGNIZE(ORDER BY s MEASURES \
         {measures} PATTERN (A B) DEFINE A AS x < 10, B AS y >= 10)"
    )
}

#[test]
fn a_measures_aggregate_ranges_over_the_rows_its_resolution_pinned() {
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
        assert_eq!(
            pinned, groups,
            "`{sql}`: a measure group is the set of rows every column its aggregates read ranges \
             over, the ORDER BY and GROUP BY modifiers included, named by the DEFINE spelling; \
             googlesql_frontend groups these trees the same way"
        );
    }
}

#[test]
fn a_multi_level_measures_aggregate_over_a_pattern_variable_is_refused_as_bigquery_fails_on_it() {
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
        let error = err(&sql);
        assert!(
            matches!(error, Error::Unsupported { .. })
                && error.message().contains("ranges over a pattern variable"),
            "`{sql}`: real BigQuery answers a dry run of a multi-level aggregate ranging over a \
             pattern variable with internal error 80038528 and its execution with \
             jobInternalError (bigquerytest-503519, 2026-11-08), and a nesting refusal in the \
             statement never answers first; got {error:?}"
        );
    }
    assert_messages_with_evidence(
        &[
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
        ],
        "each dry-runs to exactly this against bigquerytest-503519 on 2026-11-08: the \
         multi-level shape, inner WHERE, ARRAY_AGG and GroupRowsScan refusals answer ahead of \
         the service's internal failure on a pattern variable's rows, and over all input rows \
         the nesting refusal answers",
    );
}

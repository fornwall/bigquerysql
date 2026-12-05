use super::{
    ACCEPTED_OUTRIGHT, assert_service_replies, assert_service_replies_with_evidence, err, resolved,
};

#[test]
fn unpivot_resolves_multi_column_groups_integer_labels_and_null_policy() {
    assert_eq!(
        resolved(
            "SELECT * FROM (SELECT 1 a, 2 b, 3 c, 4 d, 'x' keep) \
             UNPIVOT INCLUDE NULLS ((v1, v2) FOR k IN ((a, b) AS 1, (c, d) AS 2)) AS u",
        )
        .trim_end(),
        "\
QueryStmt
  output_columns:
    keep := $unpivot.keep#9 [STRING]
    v1 := $unpivot.v1#6 [INT64]
    v2 := $unpivot.v2#7 [INT64]
    k := $unpivot.k#8 [INT64]
  ProjectScan [$unpivot.keep#9, $unpivot.v1#6, $unpivot.v2#7, $unpivot.k#8]
    UnpivotScan [$unpivot.keep#9, $unpivot.v1#6, $unpivot.v2#7, $unpivot.k#8]
      value_column: $unpivot.v1#6
      value_column: $unpivot.v2#7
      label_column: $unpivot.k#8
      label: Literal(Int64(1)) [INT64]
      label: Literal(Int64(2)) [INT64]
      arg: ColumnRef($subquery1.a#1) [INT64], ColumnRef($subquery1.b#2) [INT64]
      arg: ColumnRef($subquery1.c#3) [INT64], ColumnRef($subquery1.d#4) [INT64]
      projected_input: keep#9 := ColumnRef($subquery1.keep#5) [STRING]
      include_nulls: true
      ProjectScan [$subquery1.a#1, $subquery1.b#2, $subquery1.c#3, $subquery1.d#4, \
$subquery1.keep#5]
        a#1 := Literal(Int64(1)) [INT64]
        b#2 := Literal(Int64(2)) [INT64]
        c#3 := Literal(Int64(3)) [INT64]
        d#4 := Literal(Int64(4)) [INT64]
        keep#5 := Literal(String(\"x\")) [STRING]
        SingleRowScan",
    );
}

#[test]
fn unpivot_enforces_column_group_and_label_rules() {
    for (sql, want) in [
        (
            "SELECT * FROM (SELECT 1 a, 'x' b) UNPIVOT(v FOR k IN (a, b))",
            "The datatype of column does not match other datatypes in the IN clause. Expected INT64, Found STRING [at 1:58]",
        ),
        (
            "SELECT * FROM (SELECT 1 a, 2 b) UNPIVOT(v FOR k IN (a, a))",
            "Column names in UNPIVOT IN clause cannot be repeated [at 1:56]",
        ),
        (
            "SELECT * FROM (SELECT 1 a, 2 b) UNPIVOT(v FOR k IN (a AS 1, b))",
            "All UNPIVOT labels must be the same type; when non-string labels are present then all labels must be explicitly provided [at 1:61]",
        ),
        (
            "SELECT * FROM (SELECT 1 a, 2 b) UNPIVOT((v1, v2) FOR k IN (a, b))",
            "The number of output value columns does not match the number of columns in each column group of the UNPIVOT IN clause [at 1:42]",
        ),
    ] {
        assert_eq!(
            err(sql).upstream_string(),
            format!("ERROR: {want}"),
            "{sql}"
        );
    }
}

#[test]
fn unpivot_spells_scalar_and_nested_collations_like_the_service() {
    assert_service_replies(&[
        (
            "SELECT * FROM (SELECT COLLATE('a', 'und:ci') AS x) UNPIVOT(v FOR k IN (x))",
            "Collation \"und:ci\" in UNPIVOT IN clause is not supported at [1:72]",
        ),
        (
            "SELECT * FROM (SELECT [COLLATE('a', 'und:ci')] AS x) UNPIVOT(v FOR k IN (x))",
            "Collation <\"und:ci\"> in UNPIVOT IN clause is not supported at [1:74]",
        ),
        (
            "SELECT * FROM (SELECT STRUCT(COLLATE('a', 'und:ci') AS a, 'b' AS b) AS x) UNPIVOT(v FOR k IN (x))",
            "Collation <\"und:ci\",_> in UNPIVOT IN clause is not supported at [1:95]",
        ),
    ]);
}

#[test]
fn pivot_enforces_aggregate_alias_and_constant_value_rules() {
    assert_service_replies(&[
        (
            "SELECT * FROM t PIVOT(x FOR label IN ('a'))",
            "PIVOT expression must be an aggregate function call at [1:23]",
        ),
        (
            "SELECT * FROM t PIVOT(SUM(x), COUNT(x) FOR label IN ('a'))",
            "PIVOT expression must specify an alias unless it is the only pivot expression in the PIVOT clause at [1:23]",
        ),
        (
            "SELECT * FROM t PIVOT(SUM(x) FOR label IN (label))",
            "IN expression in PIVOT clause must be constant at [1:44]",
        ),
    ]);
}

#[test]
fn a_pivot_in_list_item_reaches_its_type_check_through_the_fold() {
    assert_service_replies(&[
        (
            "SELECT * FROM t PIVOT(SUM(x) FOR label IN (CAST(DATE '2020-01-01' AS TIMESTAMP)))",
            "PIVOT IN list item must be type STRING to match the PIVOT FOR expression; \
             found TIMESTAMP at [1:44]",
        ),
        (
            "SELECT * FROM t PIVOT(SUM(x) FOR label IN (CAST(DATE '2020-01-01' AS TIMESTAMP) AS a))",
            "PIVOT IN list item must be type STRING to match the PIVOT FOR expression; \
             found TIMESTAMP at [1:44]",
        ),
        (
            "SELECT * FROM t PIVOT(SUM(x) FOR label IN (CAST(DATE '2020-01-01' AS DATETIME) AS a))",
            "PIVOT IN list item must be type STRING to match the PIVOT FOR expression; \
             found DATETIME at [1:44]",
        ),
        (
            "SELECT * FROM t PIVOT(SUM(x) FOR label IN (CAST(DATETIME '2006-01-02 03:04:05' AS \
             DATE) AS a))",
            "PIVOT IN list item must be type STRING to match the PIVOT FOR expression; \
             found DATE at [1:44]",
        ),
    ]);
}

#[test]
fn a_non_literal_pivot_in_list_item_is_type_checked() {
    assert_service_replies(&[
        (
            "SELECT * FROM (SELECT 1 AS x, 1 AS y) PIVOT(SUM(x) FOR y IN (CONCAT('a','b') AS a))",
            "PIVOT IN list item must be type INT64 to match the PIVOT FOR expression; \
             found STRING at [1:62]",
        ),
        (
            "SELECT * FROM (SELECT 1 AS x, 1 AS y) PIVOT(SUM(x) FOR y IN (CONCAT('a','b')))",
            "PIVOT IN list item must be type INT64 to match the PIVOT FOR expression; \
             found STRING at [1:62]",
        ),
        (
            "SELECT * FROM (SELECT 1 AS x, 1 AS y) PIVOT(SUM(x) FOR y IN (CAST(NULL AS STRING) \
             AS a))",
            "PIVOT IN list item must be type INT64 to match the PIVOT FOR expression; \
             found STRING at [1:62]",
        ),
        (
            "SELECT * FROM (SELECT 1 AS x, [1] AS y) PIVOT(SUM(x) FOR y IN (CONCAT('a','b') AS a))",
            "PIVOT IN list item must be type ARRAY<INT64> to match the PIVOT FOR expression; \
             found STRING at [1:64]",
        ),
        (
            "SELECT * FROM (SELECT 1 AS x, CAST(1 AS NUMERIC) AS y) \
             PIVOT(SUM(x) FOR y IN (IEEE_DIVIDE(1,0) AS a))",
            "PIVOT IN list item must be type NUMERIC to match the PIVOT FOR expression; \
             found FLOAT64 at [1:79]",
        ),
        (
            "SELECT * FROM (SELECT 1 AS x, [1.5] AS y) PIVOT(SUM(x) FOR y IN ([LENGTH('ab')] \
             AS z))",
            "PIVOT IN list item must be type ARRAY<FLOAT64> to match the PIVOT FOR expression; \
             found ARRAY<INT64> at [1:66]",
        ),
    ]);
}

#[test]
fn the_pivot_for_and_pivot_in_expression_contexts_each_refuse_aggregates_and_analytics() {
    assert_service_replies(&[
        (
            "SELECT * FROM (SELECT 1 AS x, 'a' AS label) PIVOT(SUM(x) FOR label IN ('a'))",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT * FROM (SELECT 1 AS x, 'a' AS label) \
             PIVOT(SUM(x) FOR CONCAT(label, 'z') IN ('az'))",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT * FROM (SELECT 1 AS x, 'a' AS label) PIVOT(SUM(x) FOR MAX(label) IN ('a'))",
            "Aggregate function MAX not allowed in PIVOT at [1:62]",
        ),
        (
            "SELECT * FROM (SELECT 1 AS x, 'a' AS label) PIVOT(SUM(x) FOR COUNT(*) IN (1))",
            "Aggregate function COUNT(*) not allowed in PIVOT at [1:62]",
        ),
        (
            "SELECT * FROM (SELECT 1 AS x, 'a' AS label) \
             PIVOT(SUM(x) FOR MAX(label) OVER () IN ('a'))",
            "Analytic function not allowed in PIVOT at [1:62]",
        ),
        (
            "SELECT * FROM (SELECT 1 AS x, 'a' AS label) \
             PIVOT(SUM(x) FOR ROW_NUMBER() OVER () IN (1))",
            "Analytic function not allowed in PIVOT at [1:62]",
        ),
        (
            "SELECT * FROM (SELECT 1 AS x, 'a' AS label) PIVOT(SUM(x) FOR label IN (MAX(label)))",
            "Aggregate function MAX not allowed in IN clause at [1:72]",
        ),
        (
            "SELECT * FROM (SELECT 1 AS x, 'a' AS label) PIVOT(SUM(x) FOR label IN (COUNT(*)))",
            "Aggregate function COUNT(*) not allowed in IN clause at [1:72]",
        ),
        (
            "SELECT * FROM (SELECT 1 AS x, 'a' AS label) \
             PIVOT(SUM(x) FOR label IN (MAX(label) OVER ()))",
            "Analytic function not allowed in IN clause at [1:72]",
        ),
        (
            "SELECT * FROM (SELECT 1 AS x, 'a' AS label) \
             PIVOT(SUM(x) FOR label IN (ROW_NUMBER() OVER ()))",
            "Analytic function not allowed in IN clause at [1:72]",
        ),
    ]);
}

#[test]
fn the_unpivot_in_list_is_gated_by_the_parser_before_any_expression_context_is_reached() {
    assert_service_replies(&[
        (
            "SELECT * FROM (SELECT 1 AS a, 2 AS b) UNPIVOT(v FOR k IN (a, b))",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT * FROM (SELECT 1 AS a, 2 AS b) UNPIVOT(v FOR k IN (MAX(a)))",
            "Syntax error: Expected \")\" or \",\" but got \"(\" at [1:62]",
        ),
        (
            "SELECT * FROM (SELECT 1 AS a, 2 AS b) UNPIVOT(v FOR k IN (MAX(a) OVER ()))",
            "Syntax error: Expected \")\" or \",\" but got \"(\" at [1:62]",
        ),
        (
            "SELECT * FROM (SELECT 1 AS a, 2 AS b) UNPIVOT(v FOR k IN (COUNT(*)))",
            "Syntax error: Expected \")\" or \",\" but got \"(\" at [1:64]",
        ),
        (
            "SELECT * FROM (SELECT 1 AS a, 2 AS b) UNPIVOT(v FOR k IN (ROW_NUMBER() OVER ()))",
            "Syntax error: Expected \")\" or \",\" but got \"(\" at [1:69]",
        ),
        (
            "SELECT * FROM (SELECT 1 AS a, 2 AS b) UNPIVOT(v FOR k IN (a + 0))",
            "Syntax error: Expected \")\" or \",\" but got \"+\" at [1:61]",
        ),
    ]);
    assert_eq!(
        err("SELECT * FROM (SELECT 1 AS a, 2 AS b) UNPIVOT(v FOR k IN (**a))").bigquery_string(),
        "UNPIVOT IN clause cannot have expressions, only column names are allowed at [1:59]",
        "the port's own answer, not a measured one: the service replies `An internal error \
         occurred and the request could not be completed ... Error: 80038528`. The parser \
         admits only a path and this `**` unpacking into an UNPIVOT IN item, and the second is \
         refused before it is resolved",
    );
}

#[test]
fn a_coercible_non_literal_pivot_in_list_item_still_resolves() {
    let dump = resolved("SELECT * FROM measured PIVOT(COUNT(v) FOR v IN (LENGTH('ab') AS a))");
    assert!(
        dump.contains(
            "pivot_value: Cast(length(Literal(String(\"ab\")) [STRING]) [INT64]) [FLOAT64]"
        ),
        "the INT64 -> FLOAT64 widening must survive:\n{dump}"
    );

    let dump = resolved("SELECT * FROM t PIVOT(SUM(x) FOR label IN (NULL AS a))");
    assert!(
        dump.contains("pivot_value: Literal(Null) [STRING]"),
        "an untyped NULL retypes in place:\n{dump}"
    );
}

#[test]
fn the_pivot_rewriters_aggregate_restrictions_are_the_services_own() {
    const EVIDENCE: &str = "the PIVOT rewrite substitutes NULL for the aggregate's argument on \
        the rows a pivot value does not match, so an aggregate that respects a NULL argument \
        is refused rather than answered, as is a HAVING MAX/MIN modifier. Which names are \
        refused is this sweep's answer and not the reference's kFunctionsNotIgnoreNullSet, \
        which disagrees in both directions: ANY_VALUE is in it and BigQuery accepts it, while \
        MAX_BY and MIN_BY are not in it and BigQuery refuses them -- so do not change \
        post_resolver/pivot.rs's refusal set without a dry run";
    assert_service_replies_with_evidence(
        &[
            (
                "SELECT * FROM (SELECT 1 AS k, 2 AS v) PIVOT(ARRAY_AGG(v) AS a FOR k IN (1))",
                "Use of aggregate function ARRAY_AGG as PIVOT expression is not supported \
                 unless IGNORE NULLS is specified at [1:45]",
            ),
            (
                "SELECT * FROM (SELECT 1 AS k, 2 AS v) PIVOT(ARRAY_AGG(v IGNORE NULLS) AS a \
                 FOR k IN (1))",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "SELECT * FROM (SELECT 1 AS k, 2 AS v) PIVOT(ARRAY_AGG(v RESPECT NULLS) AS a \
                 FOR k IN (1))",
                "Use of RESPECT NULLS in aggregate function used as a PIVOT expression is not \
                 supported at [1:45]",
            ),
            (
                "SELECT * FROM (SELECT 1 AS k, 2 AS v) PIVOT(APPROX_TOP_COUNT(v, 2) AS a \
                 FOR k IN (1))",
                "Use of aggregate function APPROX_TOP_COUNT as PIVOT expression is not \
                 supported at [1:45]",
            ),
            (
                "SELECT * FROM (SELECT 1 AS k, 2 AS v) PIVOT(APPROX_TOP_SUM(v, v, 2) AS a \
                 FOR k IN (1))",
                "Use of aggregate function APPROX_TOP_SUM as PIVOT expression is not \
                 supported at [1:45]",
            ),
            (
                "SELECT * FROM (SELECT 1 AS k, 2 AS v) PIVOT(ANY_VALUE(v HAVING MAX v) AS a \
                 FOR k IN (1))",
                "Use of HAVING inside an aggregate function used as a PIVOT expression is not \
                 supported at [1:45]",
            ),
            (
                "SELECT * FROM (SELECT 1 AS k, 2 AS v) PIVOT(SUM(v HAVING MAX v) AS a \
                 FOR k IN (1))",
                "Use of HAVING inside an aggregate function used as a PIVOT expression is not \
                 supported at [1:45]",
            ),
            (
                "SELECT * FROM (SELECT 1 AS k, 2 AS v) PIVOT(ANY_VALUE(v) AS a FOR k IN (1))",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "SELECT * FROM (SELECT 1 AS k, 2 AS v) PIVOT(SUM(v) AS a FOR k IN (1))",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "SELECT * FROM (SELECT 1 AS k, 2 AS v) PIVOT(COUNT(*) AS a FOR k IN (1))",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "SELECT * FROM (SELECT 1 AS k, 2 AS v) PIVOT(STRING_AGG(CAST(v AS STRING)) AS a \
                 FOR k IN (1))",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "SELECT * FROM (SELECT 1 AS k, 2 AS v) PIVOT(APPROX_QUANTILES(v, 2) AS a \
                 FOR k IN (1))",
                ACCEPTED_OUTRIGHT,
            ),
        ],
        EVIDENCE,
    );
}

#[test]
fn the_pivot_rewriter_rule_outranks_every_aggregate_rule_and_yields_to_every_resolver_gate() {
    const EVIDENCE: &str = "the rewriter runs over the finished tree, which both halves \
        measure (dry runs 2026-08-08, bigquerytest-503519). It outranks post_resolver's \
        aggregate rules -- SAFE, the in-aggregate null order, composite DISTINCT and the \
        having modifier -- and yields to a resolver failure anywhere in the statement, \
        including one written after the PIVOT clause. It applies inside a stored view body \
        too: `CREATE VIEW sq_scratch.zzz_pivot_probe AS SELECT * FROM (SELECT 1 AS k, 2 AS v) \
        PIVOT(ARRAY_AGG(v) AS a FOR k IN (1))` is refused at [1:87]";
    assert_service_replies_with_evidence(
        &[
            (
                "SELECT * FROM (SELECT 1 AS k, 2 AS v) PIVOT(SAFE.ARRAY_AGG(v) AS a \
                 FOR k IN (1))",
                "Use of aggregate function ARRAY_AGG as PIVOT expression is not supported \
                 unless IGNORE NULLS is specified at [1:45]",
            ),
            (
                "SELECT * FROM (SELECT 1 AS k, 2 AS v) \
                 PIVOT(ARRAY_AGG(v ORDER BY v NULLS FIRST) AS a FOR k IN (1))",
                "Use of aggregate function ARRAY_AGG as PIVOT expression is not supported \
                 unless IGNORE NULLS is specified at [1:45]",
            ),
            (
                "SELECT * FROM (SELECT 1 AS k, 2 AS v) PIVOT(ARRAY_AGG(DISTINCT STRUCT(v)) AS a \
                 FOR k IN (1))",
                "Use of aggregate function ARRAY_AGG as PIVOT expression is not supported \
                 unless IGNORE NULLS is specified at [1:45]",
            ),
            (
                "SELECT * FROM (SELECT 1 AS k, 2 AS v) \
                 PIVOT(COUNT(DISTINCT v) AS b, ARRAY_AGG(v) AS a FOR k IN (1))",
                "Use of aggregate function ARRAY_AGG as PIVOT expression is not supported \
                 unless IGNORE NULLS is specified at [1:69]",
            ),
            (
                "SELECT * FROM (SELECT 1 AS k, 2 AS v) PIVOT(ARRAY_AGG(v) AS a FOR k IN (1)) \
                 WHERE nosuchcolumn = 1",
                "Unrecognized name: nosuchcolumn at [1:83]",
            ),
            (
                "SELECT nosuchcolumn FROM (SELECT 1 AS k, 2 AS v) PIVOT(ARRAY_AGG(v) AS a \
                 FOR k IN (1))",
                "Unrecognized name: nosuchcolumn at [1:8]",
            ),
            (
                "SELECT SUM(nosuchcolumn) FROM (SELECT 1 AS k, 2 AS v) PIVOT(ARRAY_AGG(v) AS a \
                 FOR k IN (1))",
                "Unrecognized name: nosuchcolumn at [1:12]",
            ),
        ],
        EVIDENCE,
    );
}

#[test]
fn the_pivot_rewriter_refuses_a_collation_in_three_positions_and_in_that_order() {
    const EVIDENCE: &str = "the same rewriter pass that refuses an aggregate by name refuses a \
        collation, in three positions with two sentences. The FOR expression's collation \
        outranks every pivot expression, and within one pivot expression the call's operation \
        collation outranks the aggregate-name census, which outranks an argument's collation. \
        Every pairing is measured rather than read off the source. `min`, \
        `count(distinct ...)` and `approx_count_distinct` carry an operation collation, while \
        `count`, `string_agg`, `any_value` and `ARRAY_AGG(... IGNORE NULLS)` carry only the \
        argument's; `sum(length(val))` reaches neither and is accepted. A collated implicit \
        grouping column is accepted by the service, and a non-scalar collation renders as \
        `Collation <\"und:ci\"> is not supported on argument 1 ...`, a shape this port does \
        not build -- so it stands down there and smallquery-engine refuses it";
    const T: &str = "WITH t AS (SELECT COLLATE('a', 'und:ci') AS val, 1 AS b UNION ALL \
                     SELECT COLLATE('A', 'und:ci') AS val, 1 AS b) SELECT * FROM t PIVOT(";
    let case = |tail: &str| format!("{T}{tail}");
    assert_service_replies_with_evidence(
        &[
            (
                &case("count(*) FOR val IN ('a'))"),
                "Collation is not supported in a PIVOT clause yet at [1:148]",
            ),
            (
                &case("count(val) FOR val IN ('a'))"),
                "Collation is not supported in a PIVOT clause yet at [1:150]",
            ),
            (
                &case("ARRAY_AGG(b) FOR val IN ('a'))"),
                "Collation is not supported in a PIVOT clause yet at [1:152]",
            ),
            (
                &case("min(val) FOR b IN (1))"),
                "Collation is not supported in a PIVOT clause yet at [1:135]",
            ),
            (
                &case("count(distinct val) FOR b IN (1))"),
                "Collation is not supported in a PIVOT clause yet at [1:135]",
            ),
            (
                &case("approx_count_distinct(val) FOR b IN (1))"),
                "Collation is not supported in a PIVOT clause yet at [1:135]",
            ),
            (
                &case("min(val HAVING MAX b) FOR b IN (1))"),
                "Collation is not supported in a PIVOT clause yet at [1:135]",
            ),
            (
                &case("ARRAY_AGG(val) FOR b IN (1))"),
                "Use of aggregate function ARRAY_AGG as PIVOT expression is not supported \
                 unless IGNORE NULLS is specified at [1:135]",
            ),
            (
                &case("ARRAY_AGG(val RESPECT NULLS) FOR b IN (1))"),
                "Use of RESPECT NULLS in aggregate function used as a PIVOT expression is \
                 not supported at [1:135]",
            ),
            (
                &case("count(val) FOR b IN (1))"),
                "Collation \"und:ci\" is not supported on argument 1 of aggregate function \
                 in a PIVOT clause at [1:135]",
            ),
            (
                &case("string_agg(val) FOR b IN (1))"),
                "Collation \"und:ci\" is not supported on argument 1 of aggregate function \
                 in a PIVOT clause at [1:135]",
            ),
            (
                &case("any_value(val) FOR b IN (1))"),
                "Collation \"und:ci\" is not supported on argument 1 of aggregate function \
                 in a PIVOT clause at [1:135]",
            ),
            (
                &case("ARRAY_AGG(val IGNORE NULLS) FOR b IN (1))"),
                "Collation \"und:ci\" is not supported on argument 1 of aggregate function \
                 in a PIVOT clause at [1:135]",
            ),
            (&case("sum(length(val)) FOR b IN (1))"), ACCEPTED_OUTRIGHT),
        ],
        EVIDENCE,
    );
}

#[test]
fn a_pivot_input_subquery_keeps_the_collation_its_columns_compute() {
    assert_service_replies_with_evidence(
        &[
            (
                "SELECT * FROM (SELECT COLLATE('A','und:ci') AS l, 1 AS x) \
                 PIVOT(SUM(x) FOR l IN ('a'))",
                "Collation is not supported in a PIVOT clause yet at [1:76]",
            ),
            (
                "SELECT * FROM (SELECT COLLATE('A','und:ci') AS p, 1 AS x) \
                 PIVOT(SUM(x) FOR UPPER(p) IN ('A'))",
                "Collation is not supported in a PIVOT clause yet at [1:76]",
            ),
            (
                "SELECT * FROM (SELECT COLLATE('A','und:ci') AS p, 1 AS x) \
                 PIVOT(MIN(p) FOR x IN (1))",
                "Collation is not supported in a PIVOT clause yet at [1:65]",
            ),
            (
                "SELECT * FROM (SELECT COLLATE('A','und:ci') AS p, 1 AS x) \
                 PIVOT(COUNT(p) FOR x IN (1))",
                "Collation \"und:ci\" is not supported on argument 1 of aggregate function in a \
                 PIVOT clause at [1:65]",
            ),
            (
                "SELECT * FROM (SELECT p, 1 AS x FROM (SELECT COLLATE('A','und:ci') AS p)) \
                 PIVOT(COUNT(x) FOR p IN ('a'))",
                "Collation is not supported in a PIVOT clause yet at [1:94]",
            ),
        ],
        "measured against BigQuery on 2026-10-14, the FOR l case executed and the rest dry \
         runs: the subquery written directly before PIVOT computes every output column, and \
         that column carries the COLLATE result's und:ci into each position measured here -- \
         the FOR expression bare or through UPPER, MIN's operation collation, COUNT's \
         argument collation, and a FOR expression reading a column a nested subquery passed \
         through -- so the PIVOT rewriter refuses each exactly as it refuses the same column \
         read through a WITH alias",
    );
}

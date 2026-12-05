use super::{
    ACCEPTED_OUTRIGHT, analyzed, assert_service_replies, assert_service_replies_with_evidence,
    assert_well_formed, err, resolved,
};
use bigquerysql::analyze;
use bigquerysql::{AnalysisKind, Column, SimpleCatalog, SimpleTable, Type};

#[test]
fn differential_privacy_select_builds_its_dedicated_scan() {
    let dump = resolved(
        "SELECT WITH DIFFERENTIAL_PRIVACY \
         OPTIONS(epsilon=1.0, delta=0.01, max_groups_contributed=1, \
                 privacy_unit_column=x) \
         COUNT(*) AS c, label FROM t GROUP BY label",
    );
    for shape in [
        "DifferentialPrivacyAggregateScan",
        "$differential_privacy_count_star()",
        "epsilon := Literal(Float64(1.0)) [FLOAT64]",
        "delta := Literal(Float64(0.01)) [FLOAT64]",
        "max_groups_contributed := Literal(Int64(1)) [INT64]",
        "privacy_unit_column := ColumnRef(t.x#1) [INT64]",
    ] {
        assert!(dump.contains(shape), "missing {shape}:\n{dump}");
    }

    let bounded = resolved(
        "SELECT WITH DIFFERENTIAL_PRIVACY \
         OPTIONS(epsilon=1.0, delta=1e-5, privacy_unit_column=x) \
         SUM(x, contribution_bounds_per_group => (0, 100)) FROM t",
    );
    assert!(
        bounded.contains(
            "$differential_privacy_sum(ColumnRef(t.x#1) [INT64], \
             Literal(Struct([Int64(0), Int64(100)])) [STRUCT<INT64, INT64>])"
        ),
        "{bounded}",
    );
}

#[test]
fn a_parenthesized_privacy_unit_column_is_still_a_path_expression() {
    for sql in [
        "SELECT WITH DIFFERENTIAL_PRIVACY \
         OPTIONS(epsilon=1.0, delta=1e-5, privacy_unit_column=(x)) COUNT(*) FROM t",
        "SELECT WITH DIFFERENTIAL_PRIVACY \
         OPTIONS(epsilon=1.0, delta=1e-5, privacy_unit_column=((x))) COUNT(*) FROM t",
    ] {
        let dump = resolved(sql);
        assert!(
            dump.contains("privacy_unit_column := ColumnRef(t.x#1) [INT64]"),
            "{sql}:\n{dump}",
        );
    }
    assert!(
        resolved(
            "SELECT WITH AGGREGATION_THRESHOLD \
             OPTIONS(threshold=1, privacy_unit_column=(value)) \
             COUNT(*) FROM KeyValue"
        )
        .contains("privacy_unit_column := ColumnRef(KeyValue.Value#2) [STRING]"),
    );

    assert_eq!(
        err("SELECT WITH DIFFERENTIAL_PRIVACY \
             OPTIONS(epsilon=1.0, privacy_unit_column=('x')) COUNT(*) FROM t")
        .bigquery_string(),
        "Differential privacy option must be a path expression at [1:76]",
    );
    assert_eq!(
        err("SELECT WITH DIFFERENTIAL_PRIVACY \
             OPTIONS(epsilon=1.0, privacy_unit_column=(SELECT 1)) COUNT(*) FROM t")
        .bigquery_string(),
        "Differential privacy option must be a path expression at [1:75]",
    );
}

#[test]
fn aggregation_threshold_select_builds_its_dedicated_ordinary_aggregate_scan() {
    let sql = "SELECT WITH AGGREGATION_THRESHOLD \
               OPTIONS(threshold=1, privacy_unit_column=value) \
               COUNT(*) AS c, key FROM KeyValue GROUP BY key";
    let dump = resolved(sql);
    for shape in [
        "AggregationThresholdAggregateScan",
        "aggregate: c#3 := $count_star() [INT64]",
        "threshold := Literal(Int64(1)) [INT64]",
        "privacy_unit_column := ColumnRef(KeyValue.Value#2) [STRING]",
    ] {
        assert!(dump.contains(shape), "missing {shape}:\n{dump}");
    }

    assert!(
        resolved(
            "SELECT WITH AGGREGATION_THRESHOLD \
             OPTIONS(threshold=1, privacy_unit_column=x) \
             COUNT(*), label FROM t GROUP BY ROLLUP(label)"
        )
        .contains("grouping sets: ROLLUP"),
    );

    let pruned = resolved(
        "SELECT WITH AGGREGATION_THRESHOLD \
         OPTIONS(threshold=1, privacy_unit_column=value) \
         1 AS one FROM KeyValue GROUP BY key",
    );
    assert!(
        pruned.contains("AggregationThresholdAggregateScan []"),
        "{pruned}",
    );
    assert!(pruned.contains("group_by: key#"), "{pruned}");
}

#[test]
fn aggregation_threshold_option_and_query_errors_match_bigquery() {
    assert_service_replies(&[
        (
            "SELECT WITH AGGREGATION_THRESHOLD \
             OPTIONS(no_such_option=1, privacy_unit_column=uid) \
             COUNT(*) FROM (SELECT 1 AS uid)",
            "Unknown aggregation threshold option: no_such_option at [1:43]",
        ),
        (
            "SELECT WITH AGGREGATION_THRESHOLD \
             OPTIONS(threshold=1, threshold=2, privacy_unit_column=uid) \
             COUNT(*) FROM (SELECT 1 AS uid)",
            "Duplicate aggregation threshold option specified for 'threshold' at [1:56]",
        ),
        (
            "SELECT WITH AGGREGATION_THRESHOLD \
             OPTIONS(threshold=1, max_groups_contributed=2, \
                     max_rows_contributed=3, privacy_unit_column=uid) \
             COUNT(*) FROM (SELECT 1 AS uid)",
            "The aggregation threshold options specify mutually exclusive options \
             max_rows_contributed and max_groups_contributed at [1:42]",
        ),
        (
            "SELECT WITH AGGREGATION_THRESHOLD \
             OPTIONS(threshold=1.5, privacy_unit_column=uid) \
             COUNT(*) FROM (SELECT 1 AS uid)",
            "Aggregation threshold option threshold value has type FLOAT64 which cannot be \
             coerced to expected type INT64 at [1:53]",
        ),
        (
            "SELECT WITH AGGREGATION_THRESHOLD \
             OPTIONS(threshold=1, privacy_unit_column=1) \
             COUNT(*) FROM (SELECT 1 AS uid)",
            "Aggregation threshold option must be a path expression at [1:76]",
        ),
        (
            "SELECT WITH AGGREGATION_THRESHOLD \
             OPTIONS(threshold=1, privacy_unit_column=uid) \
             uid FROM (SELECT 1 AS uid)",
            "You must use GROUP BY or aggregation function in a SELECT WITH \
             AGGREGATION_THRESHOLD query, but it was absent at [1:81]",
        ),
        (
            "SELECT WITH AGGREGATION_THRESHOLD \
             OPTIONS(threshold=1, privacy_unit_column=uid) \
             DISTINCT uid FROM (SELECT 1 AS uid)",
            "SELECT WITH AGGREGATION_THRESHOLD does not support DISTINCT at [1:1]",
        ),
        (
            "SELECT WITH AGGREGATION_THRESHOLD \
             OPTIONS(threshold=1, privacy_unit_column=uid) \
             GROUPING(uid) FROM (SELECT 1 uid) GROUP BY ROLLUP(uid)",
            "GROUPING function is not supported in aggregation threshold queries at [1:81]",
        ),
    ]);

    for (sql, want) in [
        (
            "SELECT WITH AGGREGATION_THRESHOLD \
             OPTIONS(max_groups_contributed=2, threshold=1, privacy_unit_column=uid) \
             COUNT(*) FROM (SELECT 1 AS uid)",
            "Unsupported option for SELECT WITH AGGREGATION_THRESHOLD: \
             max_groups_contributed",
        ),
        (
            "SELECT WITH AGGREGATION_THRESHOLD COUNT(*) FROM (SELECT 1 AS uid)",
            "SELECT WITH AGGREGATION_THRESHOLD must query at least one table with privacy policy \
             or specify threshold and privacy_unit_column options.",
        ),
        (
            "SELECT WITH AGGREGATION_THRESHOLD \
             OPTIONS(max_groups_contributed=2, threshold=1, privacy_unit_column=uid) \
             SAFE.SUM(x) FROM (SELECT 1 uid, 2 x)",
            "Unsupported option for SELECT WITH AGGREGATION_THRESHOLD: \
             max_groups_contributed",
        ),
    ] {
        let error = err(sql);
        assert_eq!(
            error.analysis_kind(),
            Some(AnalysisKind::ProductRestriction)
        );
        assert_eq!(error.bigquery_string(), want, "{sql}");
    }
}

#[test]
fn aggregation_threshold_may_take_privacy_configuration_from_table_metadata() {
    let private = SimpleCatalog::new().with_table(
        SimpleTable::new(
            "private",
            vec![
                Column::new("uid", Type::Int64),
                Column::new("value", Type::Int64),
            ],
        )
        .with_anonymization_user_id_column("uid"),
    );
    for sql in [
        "SELECT WITH AGGREGATION_THRESHOLD COUNT(*) FROM private",
        "WITH q AS (SELECT uid FROM private) \
         SELECT WITH AGGREGATION_THRESHOLD COUNT(*) FROM q",
        "WITH q AS (SELECT uid FROM private), r AS (SELECT uid FROM q) \
         SELECT WITH AGGREGATION_THRESHOLD COUNT(*) FROM r",
        "SELECT WITH AGGREGATION_THRESHOLD COUNT(*) \
         FROM (WITH q AS (SELECT uid FROM private) SELECT uid FROM q)",
    ] {
        let stmt = analyze(sql, &private)
            .expect("table privacy metadata supplies the omitted options")
            .into_statement();
        assert_well_formed(sql, &stmt);
    }

    for sql in [
        "WITH q AS (SELECT uid FROM private) \
         SELECT WITH AGGREGATION_THRESHOLD COUNT(*) FROM (SELECT 1 AS uid)",
        "SELECT WITH AGGREGATION_THRESHOLD COUNT(*) \
         FROM (WITH q AS (SELECT uid FROM private), r AS (SELECT 1 AS uid) SELECT uid FROM r)",
    ] {
        assert_eq!(
            analyze(sql, &private)
                .expect_err("an unreferenced WITH entry is not a read of the table")
                .bigquery_string(),
            "SELECT WITH AGGREGATION_THRESHOLD must query at least one table with privacy \
             policy or specify threshold and privacy_unit_column options.",
            "{sql}",
        );
    }
}

#[test]
fn select_with_privacy_kinds_and_shape_are_checked() {
    assert_eq!(
        err("SELECT WITH anonymization x FROM t").bigquery_string(),
        "Invalid identifier after SELECT WITH; expected DIFFERENTIAL_PRIVACY, \
         AGGREGATION_THRESHOLD but got: anonymization at [1:13]",
    );
    assert_eq!(
        err("SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon=1.0) x FROM t").analysis_kind(),
        Some(AnalysisKind::InvalidClause),
    );
}

#[test]
fn differential_privacy_enum_options_resolve() {
    let tree = resolved(
        "SELECT WITH DIFFERENTIAL_PRIVACY \
         OPTIONS(epsilon=1.0, delta=1e-5, group_selection_strategy=LAPLACE_THRESHOLD, \
         privacy_unit_column=label) COUNT(*) FROM t",
    );
    assert!(
        tree.contains(
            "group_selection_strategy := Literal(Enum(1)) \
             [DIFFERENTIAL_PRIVACY_GROUP_SELECTION_STRATEGY]"
        ),
        "{tree}",
    );

    assert_eq!(
        err("SELECT WITH DIFFERENTIAL_PRIVACY \
             OPTIONS(group_selection_strategy=NOT_A_STRATEGY) COUNT(*) FROM t")
        .analysis_kind(),
        Some(AnalysisKind::InvalidClauseArgument),
    );
}

#[test]
fn dp_no_matching_signature_calls_every_aggregate_an_operator() {
    assert_eq!(
        err("SELECT WITH DIFFERENTIAL_PRIVACY PERCENTILE_CONT(label, 0.5) FROM t")
            .bigquery_string(),
        "No matching signature for aggregate operator PERCENTILE_CONT in \
         DIFFERENTIAL_PRIVACY context for argument types: STRING, FLOAT64\n  \
         Signature: PERCENTILE_CONT(FLOAT64, FLOAT64, [contribution_bounds_per_row => \
         STRUCT<FLOAT64, FLOAT64>]) -> FLOAT64\n    \
         Argument 1: Unable to coerce type STRING to expected type FLOAT64 at [1:34]",
        "the service's wording (dry run, 2026-07-31): every DP aggregate is an \
         `aggregate operator` there, not only COUNT(*)",
    );
    assert_eq!(
        err("SELECT WITH DIFFERENTIAL_PRIVACY SUM('x') FROM t").bigquery_string(),
        "No matching signature for aggregate operator SUM in DIFFERENTIAL_PRIVACY \
         context for argument types: STRING\n  \
         Signature: SUM(INT64, [contribution_bounds_per_group => \
         STRUCT<INT64, INT64>]) -> INT64\n    \
         Argument 1: Unable to coerce type STRING to expected type INT64\n  \
         Signature: SUM(FLOAT64, [contribution_bounds_per_group => \
         STRUCT<FLOAT64, FLOAT64>]) -> FLOAT64\n    \
         Argument 1: Unable to coerce type STRING to expected type FLOAT64\n  \
         Signature: SUM(NUMERIC, [contribution_bounds_per_group => \
         STRUCT<NUMERIC, NUMERIC>]) -> NUMERIC\n    \
         Argument 1: Unable to coerce type STRING to expected type NUMERIC at [1:34]",
        "the service's listing (dry run, 2026-07-31) also proves no UINT64 overload \
         is exposed",
    );
}

const DP_OPTIONS: &str = "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon=1.0, delta=1e-5, \
                          max_groups_contributed=1, privacy_unit_column=uid)";

const DP_INPUT: &str = "FROM UNNEST([STRUCT(1 AS uid, 2.0 AS d)])";

#[track_caller]
fn assert_dp_calls_reply(cases: &[(&str, &str)]) {
    let cases: Vec<(String, &str)> = cases
        .iter()
        .map(|(call, reply)| (format!("{DP_OPTIONS} {call} {DP_INPUT}"), *reply))
        .collect();
    assert_service_replies_with_evidence(&cases, "real_bigquery dry runs, 2026-10-14");
}

#[test]
fn dp_aggregates_bind_named_arguments_through_the_shared_binder() {
    assert_dp_calls_reply(&[
        (
            "COUNT(uid, contribution_bounds_per_group => (0,1), uid)",
            "Call to function GoogleSQL:$differential_privacy_count must not specify positional \
             arguments after named arguments; named arguments must be specified last in the \
             argument list at [1:129]",
        ),
        (
            "COUNT(contribution_bounds_per_group => (0,1), uid)",
            "Call to function GoogleSQL:$differential_privacy_count must not specify positional \
             arguments after named arguments; named arguments must be specified last in the \
             argument list at [1:124]",
        ),
        (
            "COUNT(*, contribution_bounds_per_group => (0,1), uid)",
            "Call to function GoogleSQL:$differential_privacy_count_star must not specify \
             positional arguments after named arguments; named arguments must be specified last \
             in the argument list at [1:127]",
        ),
        (
            "AVG(d, contribution_bounds_per_group => (0,1), d)",
            "Call to function GoogleSQL:$differential_privacy_avg must not specify positional \
             arguments after named arguments; named arguments must be specified last in the \
             argument list at [1:125]",
        ),
        (
            "COUNT(uid, contribution_bounds_per_group => (0,1), \
             contribution_bounds_per_group => (0,1))",
            "Duplicate named argument contribution_bounds_per_group found in call to function \
             GoogleSQL:$differential_privacy_count at [1:169]",
        ),
        (
            "SUM(uid, contribution_bounds_per_group => (0, 1), \
             contribution_bounds_per_group => (0, 1))",
            "Duplicate named argument contribution_bounds_per_group found in call to function \
             GoogleSQL:$differential_privacy_sum at [1:168]",
        ),
        (
            "COUNT(*, uid)",
            "No matching signature for aggregate operator COUNT(*) in DIFFERENTIAL_PRIVACY \
             context for argument types: INT64\n  \
             Signature: COUNT(*, [contribution_bounds_per_group => STRUCT<INT64, INT64>]) \
             -> INT64\n    \
             Positional argument at 1 is invalid because argument \
             `contribution_bounds_per_group` can only be referred to by name at [1:118]",
        ),
        (
            "PERCENTILE_CONT(d, 0.5, contribution_bounds_per_group => (0,1))",
            "No matching signature for aggregate operator PERCENTILE_CONT in \
             DIFFERENTIAL_PRIVACY context for argument types: FLOAT64, FLOAT64, \
             STRUCT<INT64, INT64>\n  \
             Signature: PERCENTILE_CONT(FLOAT64, FLOAT64, [contribution_bounds_per_row => \
             STRUCT<FLOAT64, FLOAT64>]) -> FLOAT64\n    \
             Named argument `contribution_bounds_per_group` does not exist in signature \
             at [1:118]",
        ),
        (
            "PERCENTILE_CONT(d, 0.5, contribution_bounds_per_row => (0,1), d)",
            "No matching signature for aggregate operator PERCENTILE_CONT in \
             DIFFERENTIAL_PRIVACY context for argument types: FLOAT64, FLOAT64, \
             STRUCT<INT64, INT64>, FLOAT64\n  \
             Signature: PERCENTILE_CONT(FLOAT64, FLOAT64, [contribution_bounds_per_row => \
             STRUCT<FLOAT64, FLOAT64>]) -> FLOAT64\n    \
             Signature accepts at most 3 arguments, found 4 arguments at [1:118]",
        ),
    ]);
}

#[test]
fn dp_count_sum_and_avg_bind_names_against_bigquerys_report_signatures_too() {
    assert_dp_calls_reply(&[
        (
            "COUNT(uid, report_format => 'JSON', report_format => 'JSON')",
            "Duplicate named argument report_format found in call to function \
             GoogleSQL:$differential_privacy_count at [1:154]",
        ),
        (
            "COUNT(*, report_format => 'JSON', report_format => 'JSON')",
            "Duplicate named argument report_format found in call to function \
             GoogleSQL:$differential_privacy_count_star at [1:152]",
        ),
        (
            "SUM(uid, report_format => 'JSON', report_format => 'JSON')",
            "Duplicate named argument report_format found in call to function \
             GoogleSQL:$differential_privacy_sum at [1:152]",
        ),
        (
            "COUNT(uid, report_format => 'JSON', uid)",
            "Call to function GoogleSQL:$differential_privacy_count must not specify positional \
             arguments after named arguments; named arguments must be specified last in the \
             argument list at [1:129]",
        ),
        (
            "PERCENTILE_CONT(d, 0.5, report_format => 'JSON', report_format => 'JSON')",
            "No matching signature for aggregate operator PERCENTILE_CONT in \
             DIFFERENTIAL_PRIVACY context for argument types: FLOAT64, FLOAT64, STRING, \
             STRING\n  \
             Signature: PERCENTILE_CONT(FLOAT64, FLOAT64, [contribution_bounds_per_row => \
             STRUCT<FLOAT64, FLOAT64>]) -> FLOAT64\n    \
             Named argument `report_format` does not exist in signature at [1:118]",
        ),
    ]);
    assert_service_replies_with_evidence(
        &[
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon=1.0, delta=1e-5, \
                 privacy_unit_column=uid) COUNT(*, report_format=>'JSON') \
                 FROM UNNEST([STRUCT(1 AS uid)])",
                "No matching signature for aggregate operator COUNT(*) in DIFFERENTIAL_PRIVACY \
                 context for argument types: STRING\n  \
                 Signature: COUNT(*, [contribution_bounds_per_group => STRUCT<INT64, INT64>]) \
                 -> INT64\n    \
                 Named argument `report_format` does not exist in signature at [1:92]",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon=1.0, delta=1e-5, \
                 privacy_unit_column=uid) COUNT(*, epsilon=>0.5) \
                 FROM UNNEST([STRUCT(1 AS uid)])",
                "No matching signature for aggregate operator COUNT(*) in DIFFERENTIAL_PRIVACY \
                 context for argument types: FLOAT64\n  \
                 Signature: COUNT(*, [contribution_bounds_per_group => STRUCT<INT64, INT64>]) \
                 -> INT64\n    \
                 Named argument `epsilon` does not exist in signature at [1:92]",
            ),
        ],
        "real_bigquery dry runs: a report signature binds names but never resolves a call",
    );
}

#[test]
fn only_a_listing_that_refuses_report_format_on_every_signature_is_the_report_format_refusal() {
    for (call, is_the_refusal) in [
        ("COUNT(*, report_format => 'JSON')", true),
        ("COUNT(uid, report_format => 'PROTO')", true),
        ("SUM(uid, report_format => 'JSON')", true),
        (
            "AVG(d, contribution_bounds_per_group => (0, 1), report_format => 'PROTO')",
            true,
        ),
        ("PERCENTILE_CONT(d, 0.5, report_format => 'JSON')", true),
        ("COUNT(*, epsilon => 0.5)", false),
        ("SUM('x')", false),
    ] {
        let sentence = err(&format!("{DP_OPTIONS} {call} {DP_INPUT}")).sentence();
        assert_eq!(
            bigquerysql::is_a_report_format_refusal(&sentence),
            is_the_refusal,
            "{sentence}",
        );
    }
}

#[test]
fn dp_count_lists_its_argument_as_the_second_template() {
    let listing = |argument_types: &str, reason: &str| {
        format!(
            "No matching signature for aggregate operator COUNT in DIFFERENTIAL_PRIVACY context \
             for argument types: {argument_types}\n  \
             Signature: COUNT(T2, [contribution_bounds_per_group => STRUCT<INT64, INT64>]) \
             -> INT64\n    \
             {reason} at [1:118]"
        )
    };
    let cases = [
        (
            "COUNT(uid, uid)",
            listing(
                "INT64, INT64",
                "Positional argument at 2 is invalid because argument \
                 `contribution_bounds_per_group` can only be referred to by name",
            ),
        ),
        (
            "COUNT(uid, uid, contribution_bounds_per_group => (0,1))",
            listing(
                "INT64, INT64, STRUCT<INT64, INT64>",
                "Signature accepts at most 2 arguments, found 3 arguments",
            ),
        ),
        (
            "COUNT(contribution_bounds_per_group => (0,1))",
            listing(
                "STRUCT<INT64, INT64>",
                "Required positional argument number 1 is not provided",
            ),
        ),
        (
            "COUNT(uid, bogus => 1, bogus => 2)",
            listing(
                "INT64, INT64, INT64",
                "Named argument `bogus` does not exist in signature",
            ),
        ),
        (
            "COUNT(uid, report_format => 1)",
            listing(
                "INT64, INT64",
                "Named argument `report_format` does not exist in signature",
            ),
        ),
        (
            "COUNT(uid, contribution_bounds_per_group => (0.5, 1))",
            listing(
                "INT64, STRUCT<FLOAT64, INT64>",
                "Named argument `contribution_bounds_per_group`: Unable to coerce type \
                 STRUCT<FLOAT64, INT64> to expected type STRUCT<INT64, INT64>",
            ),
        ),
    ];
    let cases: Vec<(&str, &str)> = cases
        .iter()
        .map(|(call, reply)| (*call, reply.as_str()))
        .collect();
    assert_dp_calls_reply(&cases);
}

#[test]
fn dp_contribution_bounds_must_be_a_literal_or_query_parameter_once_a_signature_matches() {
    assert_dp_calls_reply(&[
        (
            "COUNT(uid, contribution_bounds_per_group => (0, uid))",
            "Argument 'contribution_bounds_per_group' to COUNT must be a literal or query \
             parameter at [1:129]",
        ),
        (
            "COUNT(*, contribution_bounds_per_group => (0, uid))",
            "Argument 'contribution_bounds_per_group' to COUNT(*) must be a literal or query \
             parameter at [1:127]",
        ),
        (
            "SUM(uid, contribution_bounds_per_group => (0, uid))",
            "Argument 'contribution_bounds_per_group' to SUM must be a literal or query \
             parameter at [1:127]",
        ),
        (
            "COUNT(uid, contribution_bounds_per_group => (0, 1+1))",
            "Argument 'contribution_bounds_per_group' to COUNT must be a literal or query \
             parameter at [1:129]",
        ),
    ]);
}

#[test]
fn dp_contribution_bounds_coerce_field_by_field_to_the_signatures_struct() {
    let avg_bound_is_not_a_literal = "Argument 'contribution_bounds_per_group' to AVG must be \
                                      a literal or query parameter at [1:125]";
    assert_dp_calls_reply(&[
        (
            "AVG(uid, contribution_bounds_per_group => (0,100))",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "AVG(d, contribution_bounds_per_group => (0, 1))",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "AVG(d, contribution_bounds_per_group => STRUCT<a INT64, b INT64>(0, 1))",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SUM(uid, contribution_bounds_per_group => (0.5, 1))",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "AVG(d, contribution_bounds_per_group => (uid, uid))",
            avg_bound_is_not_a_literal,
        ),
        (
            "AVG(d, contribution_bounds_per_group => (0, NULL))",
            avg_bound_is_not_a_literal,
        ),
        (
            "AVG(d, contribution_bounds_per_group => (0, d))",
            avg_bound_is_not_a_literal,
        ),
        (
            "PERCENTILE_CONT(d, 0.5, contribution_bounds_per_row => (0, d))",
            "Argument 'contribution_bounds_per_row' to PERCENTILE_CONT must be a literal or \
             query parameter at [1:142]",
        ),
    ]);
}

#[test]
fn a_coerced_dp_bound_becomes_a_float64_pair_literal_and_the_call_returns_float64() {
    for (call, coerced_call) in [
        (
            "AVG(uid, contribution_bounds_per_group => (0,100))",
            "$differential_privacy_avg(Cast(GetStructField(ColumnRef($array.$unnest1#1) \
             [STRUCT<uid INT64, d FLOAT64>], 0) [INT64]) [FLOAT64], \
             Literal(Struct([Float64(0.0), Float64(100.0)])) [STRUCT<FLOAT64, FLOAT64>]) \
             [FLOAT64]",
        ),
        (
            "SUM(uid, contribution_bounds_per_group => (0.5, 1))",
            "$differential_privacy_sum(Cast(GetStructField(ColumnRef($array.$unnest1#1) \
             [STRUCT<uid INT64, d FLOAT64>], 0) [INT64]) [FLOAT64], \
             Literal(Struct([Float64(0.5), Float64(1.0)])) [STRUCT<FLOAT64, FLOAT64>]) \
             [FLOAT64]",
        ),
        (
            "AVG(d, contribution_bounds_per_group => STRUCT<a INT64, b INT64>(0, 1))",
            "Literal(Struct([Float64(0.0), Float64(1.0)]), has_explicit_type) \
             [STRUCT<FLOAT64, FLOAT64>]) [FLOAT64]",
        ),
    ] {
        let dump = resolved(&format!("{DP_OPTIONS} {call} {DP_INPUT}"));
        assert!(
            dump.contains(coerced_call),
            "real_bigquery's dry-run schema (2026-10-14) types `{call}` FLOAT, so the FLOAT64 \
             signature matched and the bound must be converted to its STRUCT<FLOAT64, \
             FLOAT64>:\n{dump}",
        );
    }
}

#[test]
fn a_dp_aggregate_refuses_argument_modifiers_as_an_aggregate_operator() {
    assert_dp_calls_reply(&[
        (
            "AVG(DISTINCT uid, contribution_bounds_per_group => (0, 1))",
            "Aggregate operator AVG does not support DISTINCT in arguments at [1:118]",
        ),
        (
            "AVG(DISTINCT d)",
            "Aggregate operator AVG does not support DISTINCT in arguments at [1:118]",
        ),
        (
            "SUM(uid ORDER BY uid)",
            "Aggregate operator SUM does not support ORDER BY in arguments at [1:126]",
        ),
        (
            "SUM(uid LIMIT 1)",
            "Aggregate operator SUM does not support LIMIT in arguments at [1:126]",
        ),
        (
            "SUM(uid HAVING MAX uid)",
            "Aggregate operator SUM does not support HAVING in arguments at [1:126]",
        ),
    ]);
    assert_service_replies_with_evidence(
        &[
            (
                format!("{DP_OPTIONS} COUNT(DISTINCT uid) FROM UNNEST([STRUCT(1 AS uid)])"),
                "Aggregate operator COUNT does not support DISTINCT in arguments at [1:118]",
            ),
            (
                format!("{DP_OPTIONS} COUNT(DISTINCT v) FROM UNNEST([STRUCT(1 AS uid, 2 AS v)])"),
                "Aggregate operator COUNT does not support DISTINCT in arguments at [1:118]",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon=1, delta=1e-5, \
                 privacy_unit_column=x) SUM(DISTINCT y) FROM UNNEST([STRUCT(1 AS x, 2 AS y)])"
                    .to_string(),
                "Aggregate operator SUM does not support DISTINCT in arguments at [1:88]",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon=1, delta=1e-5, \
                 privacy_unit_column=x) COUNT(DISTINCT y) FROM UNNEST([STRUCT(1 AS x, 2 AS y)])"
                    .to_string(),
                "Aggregate operator COUNT does not support DISTINCT in arguments at [1:88]",
            ),
        ],
        "real_bigquery dry runs: every DP aggregate is a `$differential_privacy_*` operator, so \
         its modifier refusals say `Aggregate operator` where an ordinary aggregate says \
         `Aggregate function`",
    );
}

#[test]
fn dp_argument_values_resolve_before_their_names_are_bound() {
    assert_dp_calls_reply(&[
        (
            "COUNT(uid, contribution_bounds_per_group => no_such, \
             contribution_bounds_per_group => (0,1))",
            "Unrecognized name: no_such at [1:162]",
        ),
        (
            "COUNT(no_such, contribution_bounds_per_group => (0,1), uid)",
            "Unrecognized name: no_such at [1:124]",
        ),
        (
            "COUNT(uid, bogus => no_such)",
            "Unrecognized name: no_such at [1:138]",
        ),
    ]);
}

#[test]
fn bigquery_hides_upstreams_dp_var_pop_stddev_pop_approx_quantiles_and_approx_count_distinct() {
    for (call, dp_name) in [
        ("VAR_POP(x)", "$differential_privacy_var_pop"),
        ("STDDEV_POP(x)", "$differential_privacy_stddev_pop"),
        (
            "APPROX_QUANTILES(x, 2)",
            "$differential_privacy_approx_quantiles",
        ),
        (
            "APPROX_COUNT_DISTINCT(label, max_contributions_per_group => 4)",
            "$differential_privacy_approx_count_distinct",
        ),
    ] {
        let error = err(&format!("SELECT WITH DIFFERENTIAL_PRIVACY {call} FROM t"));
        assert_eq!(
            error.bigquery_string(),
            format!("Function not found: `{dp_name}` at [1:34]"),
            "the live service maps {call} to {dp_name} under WITH DIFFERENTIAL_PRIVACY and then \
             fails the catalog lookup (dry runs, 2026-07-31)",
        );
        assert_eq!(error.analysis_kind(), Some(AnalysisKind::NameNotFound));
        assert!(bigquerysql::is_an_unregistered_differential_privacy_function(&error.sentence()));
    }
    for registered_or_absent in ["sum", "count_star", "percentile_cont", "max"] {
        assert!(
            !bigquerysql::is_an_unregistered_differential_privacy_function(&format!(
                "Function not found: `$differential_privacy_{registered_or_absent}`"
            ))
        );
    }
}

#[test]
fn a_privacy_option_value_coerces_or_is_rejected_like_bigquery() {
    let dp = |option: &str| {
        format!(
            "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS({option}) COUNT(x) \
             FROM (SELECT 1 AS id, 2 AS x)"
        )
    };
    for (options, want) in [
        (
            "epsilon=CONCAT('a','b'), delta=1e-5, privacy_unit_column=id",
            "Differential privacy option epsilon value has type STRING which cannot be coerced \
             to expected type FLOAT64 at [1:50]",
        ),
        (
            "EpSiLoN=CONCAT('a','b'), delta=1e-5, privacy_unit_column=id",
            "Differential privacy option EpSiLoN value has type STRING which cannot be coerced \
             to expected type FLOAT64 at [1:50]",
        ),
        (
            "epsilon=(SELECT 'a'), delta=1e-5, privacy_unit_column=id",
            "Differential privacy option epsilon value has type STRING which cannot be coerced \
             to expected type FLOAT64 at [1:50]",
        ),
        (
            "epsilon=1.0, delta=1e-5, privacy_unit_column=id, max_groups_contributed=CONCAT('a','b')",
            "Differential privacy option max_groups_contributed value has type STRING which \
             cannot be coerced to expected type INT64 at [1:114]",
        ),
        (
            "epsilon=1.0, delta=1e-5, privacy_unit_column=id, max_rows_contributed=CONCAT('a','b')",
            "Differential privacy option max_rows_contributed value has type STRING which cannot \
             be coerced to expected type INT64 at [1:112]",
        ),
        (
            "epsilon=1.0, delta=1e-5, privacy_unit_column=id, \
             group_selection_strategy=CONCAT('a','b')",
            "Differential privacy option group_selection_strategy value has type STRING which \
             cannot be coerced to expected type \
             DIFFERENTIAL_PRIVACY_GROUP_SELECTION_STRATEGY at [1:116]",
        ),
        (
            "epsilon=1.0, delta=1e-5, privacy_unit_column=id, \
             group_selection_strategy=CAST(1 AS INT64)",
            "Differential privacy option group_selection_strategy value has type INT64 which \
             cannot be coerced to expected type \
             DIFFERENTIAL_PRIVACY_GROUP_SELECTION_STRATEGY at [1:116]",
        ),
    ] {
        let sql = dp(options);
        assert_eq!(err(&sql).bigquery_string(), want, "{sql}");
    }

    let at = "SELECT WITH AGGREGATION_THRESHOLD OPTIONS(threshold=CONCAT('a','b'), \
              privacy_unit_column=id) COUNT(x) FROM (SELECT 1 AS id, 2 AS x)";
    assert_eq!(
        err(at).bigquery_string(),
        "Aggregation threshold option threshold value has type STRING which cannot be coerced to \
         expected type INT64 at [1:53]",
    );

    for options in [
        "epsilon=1, delta=1e-5, privacy_unit_column=id",
        "epsilon=NUMERIC '1', delta=1e-5, privacy_unit_column=id",
        "epsilon=CAST(1 AS NUMERIC), delta=1e-5, privacy_unit_column=id",
        "epsilon=1.0, delta=1e-5, privacy_unit_column=id, \
         group_selection_strategy=LAPLACE_THRESHOLD",
        "epsilon=1.0, delta=1e-5, privacy_unit_column=id, \
         group_selection_strategy='LAPLACE_THRESHOLD'",
    ] {
        let sql = dp(options);
        assert!(
            resolved(&sql).contains("DifferentialPrivacyAggregateScan"),
            "the service accepts this outright: {sql}",
        );
    }
    assert!(
        resolved(
            "SELECT WITH AGGREGATION_THRESHOLD OPTIONS(threshold=10, privacy_unit_column=id) \
             COUNT(x) FROM (SELECT 1 AS id, 2 AS x)"
        )
        .contains("AggregationThresholdAggregateScan"),
    );
}

#[test]
fn a_privacy_option_accepts_the_compound_assignment_operators() {
    assert!(
        resolved(
            "SELECT WITH AGGREGATION_THRESHOLD OPTIONS(threshold += 10, privacy_unit_column = id) \
             COUNT(*) AS c FROM (SELECT 1 AS id, 2 AS x)"
        )
        .contains("AggregationThresholdAggregateScan"),
        "the live service accepts `+=` here outright — `SELECT WITH AGGREGATION_THRESHOLD \
         OPTIONS(threshold += 10, privacy_unit_column = id) COUNT(*) AS c FROM sq_scratch.pk_t`, \
         dry run 2026-07-31 against bigquerytest-503519, answered with no error at all.",
    );

    assert!(
        resolved(
            "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon += 1, delta = 1e-5, \
             privacy_unit_column = id) COUNT(*) AS c FROM (SELECT 1 AS id, 2 AS x)"
        )
        .contains("epsilon+= Literal(Float64(1.0)) [FLOAT64]"),
        "`+=` must get past option resolution on the differential-privacy list too, and the value \
         must still be the coerced FLOAT64",
    );
    assert_eq!(
        err(
            "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon += 1) COUNT(*) AS c \
             FROM (SELECT 1 AS id, 2 AS x)"
        )
        .bigquery_string(),
        "A SELECT WITH DIFFERENTIAL_PRIVACY query must query data with a specified privacy unit \
         column at [1:1]",
        "the service answered `SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon += 1) COUNT(*) AS \
         c FROM sq_scratch.pk_t` with this sentence (dry run 2026-07-31): option resolution \
         accepted `+=` and the missing privacy unit column is refused after it",
    );
}

#[test]
fn the_default_assignment_operator_keeps_printing_its_own_spelling() {
    assert!(
        resolved("ALTER TABLE t SET OPTIONS(description = 'x')")
            .contains("description := Literal(String(\"x\")) [STRING]"),
        "the default operator must keep printing `:=` and must never grow a spelling of its own, \
         which is why `compound_label` returns `Option` rather than a total `&str`",
    );
}

#[test]
fn bigquery_refuses_the_differential_privacy_options_it_has_not_enabled() {
    let dp = |option: &str| {
        format!(
            "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon=1.0, delta=1e-5, \
             privacy_unit_column=event_id{option}) COUNT(x) FROM (SELECT 1 AS event_id, 2 AS x)"
        )
    };
    for accepted in [
        "",
        ", max_groups_contributed=3",
        ", group_selection_strategy=LAPLACE_THRESHOLD",
    ] {
        let sql = dp(accepted);
        assert!(
            bigquerysql::analyze(&sql, &super::catalog()).is_ok(),
            "the options BigQuery has enabled: epsilon, delta, privacy_unit_column, \
             max_groups_contributed, and group_selection_strategy=LAPLACE_THRESHOLD. Dry runs \
             against bigquerytest-503519, 2026-08-21, over `sq_scratch.x02_events_2023`; the \
             option list here is that statement's byte for byte.\n{sql}",
        );
    }
    for (option, want) in [
        (
            ", max_rows_contributed=3",
            "max_rows_contributed is not supported at [1:41]",
        ),
        (
            ", min_privacy_units_per_group=3",
            "min_privacy_units_per_group is not supported at [1:41]",
        ),
        (
            ", group_selection_epsilon=0.5",
            "Option group_selection_epsilon is not supported at [1:1]",
        ),
        (
            ", group_selection_strategy=PUBLIC_GROUPS",
            "Differential privacy option group_selection_strategy PUBLIC_GROUPS has not been \
             enabled at [1:97]",
        ),
        (
            ", kappa=3",
            "Unknown differential privacy option: kappa at [1:97]",
        ),
    ] {
        assert_eq!(
            err(&dp(option)).bigquery_string(),
            want,
            "measured on the same 2026-08-21 sweep, each option re-asked first in the list to \
             establish which position its rule reports: [1:41] and [1:1] did not move, so they \
             are the option list and the statement, while the last two followed the option's \
             own name (97 became 42).\n{option}",
        );
    }
}

#[test]
fn a_privacy_option_value_must_be_a_literal_where_bigquery_ranks_that_rule() {
    const FROM: &str = "FROM (SELECT 1 AS i)";
    for (sql, answered) in [
        (
            format!(
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = IF(TRUE, 1.0, 2.0), delta = \
                 1e-5, privacy_unit_column = i) COUNT(*) {FROM}"
            ),
            "Differential privacy option epsilon must be a literal.",
        ),
        (
            format!(
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1 + 1, delta = 1e-5, \
                 privacy_unit_column = i) COUNT(*) {FROM}"
            ),
            "Differential privacy option epsilon must be a literal.",
        ),
        (
            format!(
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(delta = IF(TRUE, 1e-5, 1e-6), epsilon = \
                 IF(TRUE, 1.0, 2.0), privacy_unit_column = i) COUNT(*) {FROM}"
            ),
            "Differential privacy option delta must be a literal.",
        ),
        (
            format!(
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = IF(TRUE, 1.0, 2.0), delta = \
                 1e-5, privacy_unit_column = i) COUNT(*), SAFE.SUM(i) {FROM}"
            ),
            "Differential privacy option epsilon must be a literal.",
        ),
        (
            format!(
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = IF(TRUE, 1.0, 2.0), delta = \
                 1e-5) COUNT(*) {FROM}"
            ),
            "A SELECT WITH DIFFERENTIAL_PRIVACY query must query data with a specified privacy \
             unit column at [1:1]",
        ),
        (
            format!(
                "SELECT WITH AGGREGATION_THRESHOLD OPTIONS(threshold = IF(TRUE, 2, 3), \
                 privacy_unit_column = i) COUNT(*) {FROM}"
            ),
            "Aggregation threshold option must be an INT64 literal.",
        ),
        (
            format!(
                "SELECT WITH AGGREGATION_THRESHOLD OPTIONS(threshold = IF(TRUE, 2, 3)) COUNT(*) \
                 {FROM}"
            ),
            "Aggregation threshold option must be an INT64 literal.",
        ),
        (
            format!(
                "SELECT WITH AGGREGATION_THRESHOLD OPTIONS(threshold = IF(TRUE, 2, 3), \
                 max_groups_contributed = 1, privacy_unit_column = i) COUNT(*) {FROM}"
            ),
            "Aggregation threshold option must be an INT64 literal.",
        ),
        (
            format!(
                "SELECT WITH AGGREGATION_THRESHOLD OPTIONS(threshold = 2, max_groups_contributed = \
                 IF(TRUE, 1, 2), privacy_unit_column = i) COUNT(*) {FROM}"
            ),
            "Unsupported option for SELECT WITH AGGREGATION_THRESHOLD: max_groups_contributed",
        ),
        (
            format!(
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1.0, delta = 1e-5, \
                 max_groups_contributed = IF(TRUE, 1, 2), privacy_unit_column = i) COUNT(*) \
                 {FROM}"
            ),
            "Option MAX_GROUPS_CONTRIBUTED must be an INT64 literal between 1 and 2147483647 at \
             [1:71]",
        ),
    ] {
        assert_eq!(
            err(&sql).bigquery_string(),
            answered,
            "dry run 2026-10-21 against bigquerytest-503519 with sq_scratch.chf_base for the \
             source: `{sql}`",
        );
    }
    for sql in [
        format!(
            "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = CAST('1' AS FLOAT64), delta = \
             1e-5, privacy_unit_column = i) COUNT(*) {FROM}"
        ),
        format!(
            "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = (1.0), delta = CAST(CAST(1e-5 \
             AS FLOAT64) AS FLOAT64), privacy_unit_column = i) COUNT(*) {FROM}"
        ),
        format!(
            "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1, delta = 1e-5, \
             privacy_unit_column = i, group_selection_strategy = LAPLACE_THRESHOLD) COUNT(*) \
             {FROM}"
        ),
        format!(
            "SELECT WITH AGGREGATION_THRESHOLD OPTIONS(threshold = CAST('2' AS INT64), \
             privacy_unit_column = i) COUNT(*) {FROM}"
        ),
        format!(
            "SELECT WITH AGGREGATION_THRESHOLD OPTIONS(threshold = (2), privacy_unit_column = i) \
             COUNT(*) {FROM}"
        ),
    ] {
        analyzed(&sql);
    }
}

#[test]
fn a_query_parameter_is_not_a_literal_privacy_option_value() {
    let options = bigquerysql::AnalyzeOptions::default().with_query_parameters(
        bigquerysql::QueryParameters::named([("eps", Type::Float64), ("n", Type::Int64)]),
    );
    for (sql, answered) in [
        (
            "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = @eps, delta = 1e-5, \
             privacy_unit_column = i) COUNT(*) FROM (SELECT 1 AS i)",
            "Differential privacy option epsilon must be a literal.",
        ),
        (
            "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = CAST(@eps AS FLOAT64), delta = \
             1e-5, privacy_unit_column = i) COUNT(*) FROM (SELECT 1 AS i)",
            "Differential privacy option epsilon must be a literal.",
        ),
        (
            "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1.0, delta = @eps, \
             privacy_unit_column = i) COUNT(*) FROM (SELECT 1 AS i)",
            "Differential privacy option delta must be a literal.",
        ),
        (
            "SELECT WITH AGGREGATION_THRESHOLD OPTIONS(threshold = @n, privacy_unit_column = i) \
             COUNT(*) FROM (SELECT 1 AS i)",
            "Aggregation threshold option must be an INT64 literal.",
        ),
    ] {
        let error = bigquerysql::analyze_with(sql, &super::catalog(), &options).expect_err(sql);
        assert_eq!(
            error.bigquery_string(),
            answered,
            "dry run 2026-10-21 against bigquerytest-503519 with sq_scratch.chf_base for the \
             source and a FLOAT64 @eps = 1.0 or INT64 @n = 2 declared: `{sql}`",
        );
    }
}

fn a_catalog_with_a_privacy_policy_view() -> SimpleCatalog {
    let columns = || {
        vec![
            Column::new("uid", Type::Int64),
            Column::new("int64", Type::Int64),
            Column::new("string", Type::String),
        ]
    };
    SimpleCatalog::new()
        .with_table(SimpleTable::new("dp_v", columns()).with_anonymization_user_id_column("uid"))
        .with_table(SimpleTable::new("t", columns()))
}

const OVER_A_PRIVACY_POLICY_VIEW: &str = "dry run 2026-10-21 against bigquerytest-503519, \
                                          over sq_run_dp_policy_opts.dp_v (SELECT 1 AS uid, 2 AS \
                                          int64, 'a' AS string, with a \
                                          differential_privacy_policy whose privacy_unit_column \
                                          is uid) and the plain table sq_run_dp_policy_opts.t, \
                                          named here without their dataset";

#[test]
fn a_privacy_policy_refuses_every_differential_privacy_option_but_epsilon_and_its_unit_column() {
    let dp = |options: &str| {
        format!("SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS({options}) COUNT(*) AS c FROM dp_v")
    };
    let unsupported =
        |name: &str| format!("Unsupported option for SELECT WITH DIFFERENTIAL_PRIVACY: {name}");
    let mut cases = Vec::new();
    for (options, name) in [
        ("delta = 0", "delta"),
        ("delta = 0.1", "delta"),
        ("delta = NULL", "delta"),
        ("delta = 1+2", "delta"),
        ("delta += 0", "delta"),
        ("max_groups_contributed = 1", "max_groups_contributed"),
        ("max_groups_contributed = 0", "max_groups_contributed"),
        ("max_groups_contributed = 1+2", "max_groups_contributed"),
        (
            "group_selection_strategy = LAPLACE_THRESHOLD",
            "group_selection_strategy",
        ),
        ("DeLtA = 0", "DeLtA"),
        ("MAX_GROUPS_CONTRIBUTED = 1", "MAX_GROUPS_CONTRIBUTED"),
        ("Epsilon = 1", "Epsilon"),
        ("EPSILON = 1+2", "EPSILON"),
        ("Privacy_Unit_Column = uid", "Privacy_Unit_Column"),
        ("delta = 0, max_groups_contributed = 1", "delta"),
        (
            "max_groups_contributed = 1, delta = 0",
            "max_groups_contributed",
        ),
        ("delta = 0, epsilon = 1+2", "delta"),
        ("delta = 0, epsilon = 0", "delta"),
        ("privacy_unit_column = uid, delta = 0", "delta"),
        ("delta = 0, privacy_unit_column = uid", "delta"),
    ] {
        cases.push((dp(options), unsupported(name)));
    }
    for options in [
        "epsilon = 1+2",
        "epsilon = IF(TRUE, 1.0, 2.0)",
        "epsilon = CAST('abc' AS FLOAT64)",
        "epsilon = 1+2, delta = 0",
        "epsilon = 1+2, max_groups_contributed = 1",
        "epsilon = 1+2, privacy_unit_column = uid",
    ] {
        cases.push((
            dp(options),
            "Differential Privacy Epsilon option must be a FLOAT64 literal.".to_owned(),
        ));
    }
    for options in [
        "epsilon = 0",
        "epsilon = 0.0",
        "epsilon = -1.0",
        "epsilon = NULL",
        "epsilon = CAST(NULL AS FLOAT64)",
        "epsilon = SAFE_CAST('abc' AS FLOAT64)",
        "epsilon = 0, delta = 0",
    ] {
        cases.push((
            dp(options),
            "Differential Privacy Epsilon option must be non-null and > 0.".to_owned(),
        ));
    }
    for options in [
        "epsilon = 1",
        "epsilon = 1.0",
        "epsilon = 10",
        "epsilon = CAST('1' AS FLOAT64)",
        "epsilon = CAST(1 AS FLOAT64)",
        "epsilon = CAST(1 AS INT64)",
        "epsilon = (1.0)",
        "epsilon = NUMERIC '1'",
        "epsilon += 1",
        "privacy_unit_column = uid",
        "privacy_unit_column = UID",
        "privacy_unit_column = dp_v.uid",
        "epsilon = 1, privacy_unit_column = uid",
    ] {
        cases.push((dp(options), ACCEPTED_OUTRIGHT.to_owned()));
    }
    for (sql, reply) in [
        (
            "SELECT WITH DIFFERENTIAL_PRIVACY COUNT(*) AS c FROM dp_v",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(delta = 0) COUNT(*) AS c FROM (SELECT * \
             FROM dp_v)",
            "Unsupported option for SELECT WITH DIFFERENTIAL_PRIVACY: delta",
        ),
        (
            "WITH q AS (SELECT * FROM dp_v) SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(delta = 0) \
             COUNT(*) AS c FROM q",
            "Unsupported option for SELECT WITH DIFFERENTIAL_PRIVACY: delta",
        ),
        (
            "SELECT * FROM (SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(delta = 0) COUNT(*) AS c \
             FROM dp_v)",
            "Unsupported option for SELECT WITH DIFFERENTIAL_PRIVACY: delta",
        ),
        (
            "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(delta = 0) COUNT(*) AS c FROM dp_v JOIN t \
             USING (uid)",
            "Unsupported option for SELECT WITH DIFFERENTIAL_PRIVACY: delta",
        ),
        (
            "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1) COUNT(*) AS c FROM dp_v JOIN t \
             USING (uid)",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE VIEW v_probe AS SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(delta = 0) COUNT(*) \
             AS c FROM dp_v",
            "Unsupported option for SELECT WITH DIFFERENTIAL_PRIVACY: delta",
        ),
        (
            "CREATE VIEW v_probe AS SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1+2) \
             COUNT(*) AS c FROM dp_v",
            "Differential Privacy Epsilon option must be a FLOAT64 literal.",
        ),
        (
            "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1, delta = 1e-5, \
             privacy_unit_column = uid) COUNT(*) AS c FROM t",
            ACCEPTED_OUTRIGHT,
        ),
    ] {
        cases.push((sql.to_owned(), reply.to_owned()));
    }
    let cases: Vec<(String, &str)> = cases
        .iter()
        .map(|(sql, reply)| (sql.clone(), reply.as_str()))
        .collect();
    super::reply::assert_replies_against(
        &a_catalog_with_a_privacy_policy_view(),
        &cases,
        OVER_A_PRIVACY_POLICY_VIEW,
        super::reply::service,
    );
}

#[test]
fn a_privacy_policy_refuses_options_after_the_resolver_and_before_the_clauses_aggregate_rules() {
    let dp = |rest: &str| format!("SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS({rest} FROM dp_v");
    super::reply::assert_replies_against(
        &a_catalog_with_a_privacy_policy_view(),
        &[
            (
                dp("delta = 0, foo = 0) COUNT(*) AS c"),
                "Unknown differential privacy option: foo at [1:53]",
            ),
            (
                dp("delta = 0, delta = 0) COUNT(*) AS c"),
                "Duplicate differential privacy option specified for 'delta' at [1:53]",
            ),
            (
                dp("delta = 'a') COUNT(*) AS c"),
                "Differential privacy option delta value has type STRING which cannot be coerced \
                 to expected type FLOAT64 at [1:50]",
            ),
            (
                dp("epsilon = '1') COUNT(*) AS c"),
                "Differential privacy option epsilon value has type STRING which cannot be \
                 coerced to expected type FLOAT64 at [1:52]",
            ),
            (
                dp("delta = 0, max_rows_contributed = 3) COUNT(*) AS c"),
                "max_rows_contributed is not supported at [1:41]",
            ),
            (
                dp("max_rows_contributed = 3, delta = 0) COUNT(*) AS c"),
                "max_rows_contributed is not supported at [1:41]",
            ),
            (
                dp("delta = 0, min_privacy_units_per_group = 3) COUNT(*) AS c"),
                "min_privacy_units_per_group is not supported at [1:41]",
            ),
            (
                dp("max_groups_contributed = 1, max_rows_contributed = 1) COUNT(*) AS c"),
                "At most one of the options max_groups_contributed or max_rows_contributed may \
                 be specified in differential privacy options, instead got: \
                 max_groups_contributed, max_rows_contributed at [1:41]",
            ),
            (
                dp("privacy_unit_column = nope) COUNT(*) AS c"),
                "Unrecognized name: nope at [1:64]",
            ),
            (
                dp("delta = 0) COUNT(nope) AS c"),
                "Unrecognized name: nope at [1:59]",
            ),
            (
                dp("delta = 0) uid"),
                "You must use GROUP BY or aggregation function in a SELECT WITH \
                 DIFFERENTIAL_PRIVACY query, but it was absent at [1:53]",
            ),
            (
                dp("delta = 0) ARRAY_AGG(int64) AS c"),
                "Unsupported option for SELECT WITH DIFFERENTIAL_PRIVACY: delta",
            ),
            (
                dp("epsilon = 1+2) ARRAY_AGG(int64) AS c"),
                "Differential Privacy Epsilon option must be a FLOAT64 literal.",
            ),
            (
                dp("epsilon = 1, privacy_unit_column = uid) ARRAY_AGG(int64) AS c"),
                "Unsupported function in DIFFERENTIAL_PRIVACY clause: ARRAY_AGG at [1:82]",
            ),
            (
                dp("delta = 0) COUNT(*) AS c, SAFE.SUM(int64) AS s"),
                "Unsupported option for SELECT WITH DIFFERENTIAL_PRIVACY: delta",
            ),
        ],
        OVER_A_PRIVACY_POLICY_VIEW,
        super::reply::service,
    );
}

const OVER_THIS_CATALOGS_SHAPES: &str = "dry run 2026-10-21 against bigquerytest-503519 with \
                                           defaultDataset sq_run_dp_followups, whose t and dp_v \
                                           have this catalog's columns, dp_v being a view with a \
                                           differential_privacy_policy whose privacy_unit_column \
                                           is uid";

#[test]
fn the_option_list_and_option_value_refusals_answer_after_resolution_in_bigquerys_order() {
    super::reply::assert_replies_against(
        &a_catalog_with_a_privacy_policy_view(),
        &[
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(max_groups_contributed = 1, \
                 max_rows_contributed = 1, privacy_unit_column = uid) COUNT(nope) AS c FROM t",
                "Unrecognized name: nope at [1:129]",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(max_groups_contributed = 1, \
                 max_rows_contributed = 1, privacy_unit_column = uid) COUNT(*) AS c FROM t \
                 GROUP BY ROLLUP(int64)",
                "GROUP BY ROLLUP is not supported in anonymization queries at [1:153]",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(max_rows_contributed = 3, \
                 privacy_unit_column = uid) COUNT(nope) AS c FROM t",
                "Unrecognized name: nope at [1:101]",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(min_privacy_units_per_group = 3, \
                 privacy_unit_column = uid) COUNT(*) AS c FROM t GROUP BY ROLLUP(int64)",
                "GROUP BY ROLLUP is not supported in anonymization queries at [1:132]",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(group_selection_epsilon = 0.5, \
                 privacy_unit_column = uid) COUNT(nope) AS c FROM t",
                "Unrecognized name: nope at [1:106]",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(group_selection_strategy = \
                 PUBLIC_GROUPS, privacy_unit_column = uid) COUNT(*) AS c FROM t GROUP BY \
                 ROLLUP(int64)",
                "GROUP BY ROLLUP is not supported in anonymization queries at [1:141]",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(max_rows_contributed = 3, \
                 privacy_unit_column = uid) int64 FROM t",
                "You must use GROUP BY or aggregation function in a SELECT WITH \
                 DIFFERENTIAL_PRIVACY query, but it was absent at [1:95]",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(group_selection_epsilon = 0.5, \
                 privacy_unit_column = uid) int64 FROM t",
                "You must use GROUP BY or aggregation function in a SELECT WITH \
                 DIFFERENTIAL_PRIVACY query, but it was absent at [1:100]",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(min_privacy_units_per_group = 3, \
                 max_rows_contributed = 3, privacy_unit_column = uid) COUNT(*) AS c FROM t",
                "max_rows_contributed is not supported at [1:41]",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(min_privacy_units_per_group = 3, \
                 max_groups_contributed = 1, max_rows_contributed = 1) COUNT(*) AS c FROM t",
                "At most one of the options max_groups_contributed or max_rows_contributed may \
                 be specified in differential privacy options, instead got: \
                 max_groups_contributed, max_rows_contributed at [1:41]",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(group_selection_strategy = \
                 PUBLIC_GROUPS, min_privacy_units_per_group = 3, privacy_unit_column = uid) \
                 COUNT(*) AS c FROM t",
                "min_privacy_units_per_group is not supported at [1:41]",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(max_groups_contributed = 1+2, \
                 min_privacy_units_per_group = 3, privacy_unit_column = uid) COUNT(*) AS c FROM \
                 t",
                "min_privacy_units_per_group is not supported at [1:41]",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(group_selection_epsilon = 0.5, \
                 group_selection_strategy = PUBLIC_GROUPS, privacy_unit_column = uid) COUNT(*) \
                 AS c FROM t",
                "Differential privacy option group_selection_strategy PUBLIC_GROUPS has not \
                 been enabled at [1:73]",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(max_groups_contributed = 1+2, \
                 group_selection_epsilon = 0.5, privacy_unit_column = uid) COUNT(*) AS c FROM t",
                "Option MAX_GROUPS_CONTRIBUTED must be an INT64 literal between 1 and \
                 2147483647 at [1:42]",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1+2, \
                 group_selection_epsilon = 0.5, privacy_unit_column = uid) COUNT(*) AS c FROM t",
                "Option group_selection_epsilon is not supported at [1:1]",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1+2, \
                 min_privacy_units_per_group = 3, privacy_unit_column = uid) COUNT(*) AS c FROM \
                 t",
                "min_privacy_units_per_group is not supported at [1:41]",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(max_rows_contributed = 3, \
                 privacy_unit_column = uid) ARRAY_AGG(int64) AS c FROM t",
                "max_rows_contributed is not supported at [1:41]",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(group_selection_strategy = \
                 PUBLIC_GROUPS) COUNT(*) AS c FROM t",
                "Differential privacy option group_selection_strategy PUBLIC_GROUPS has not \
                 been enabled at [1:42]",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(max_groups_contributed = 1+2) \
                 COUNT(*) AS c FROM t",
                "Option MAX_GROUPS_CONTRIBUTED must be an INT64 literal between 1 and \
                 2147483647 at [1:42]",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(group_selection_epsilon = 0.5, \
                 privacy_unit_column = uid) COUNT(*) AS c, SAFE.SUM(int64) AS s FROM t",
                "Option group_selection_epsilon is not supported at [1:1]",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(group_selection_epsilon = 0.5) \
                 COUNT(*) AS c FROM dp_v GROUP BY uid",
                "Unsupported option for SELECT WITH DIFFERENTIAL_PRIVACY: \
                 group_selection_epsilon",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(max_rows_contributed = 3) COUNT(*) \
                 AS c FROM dp_v",
                "max_rows_contributed is not supported at [1:41]",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(group_selection_epsilon = 0.5, \
                 max_rows_contributed = 3) COUNT(*) AS c FROM dp_v",
                "max_rows_contributed is not supported at [1:41]",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1, delta = 1e-5, \
                 max_groups_contributed = 0, privacy_unit_column = uid) COUNT(*) AS c FROM t",
                "Option MAX_GROUPS_CONTRIBUTED must be an INT64 literal between 1 and \
                 2147483647 at [1:69]",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1, delta = 1e-5, \
                 max_groups_contributed = -1, privacy_unit_column = uid) COUNT(*) AS c FROM t",
                "Option MAX_GROUPS_CONTRIBUTED must be an INT64 literal between 1 and \
                 2147483647 at [1:69]",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1, delta = 1e-5, \
                 max_groups_contributed = 2147483648, privacy_unit_column = uid) COUNT(*) AS c \
                 FROM t",
                "Option MAX_GROUPS_CONTRIBUTED must be an INT64 literal between 1 and \
                 2147483647 at [1:69]",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1, delta = 1e-5, \
                 max_groups_contributed = CAST('abc' AS INT64), privacy_unit_column = uid) \
                 COUNT(*) AS c FROM t",
                "Option MAX_GROUPS_CONTRIBUTED must be an INT64 literal between 1 and \
                 2147483647 at [1:69]",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1, delta = 1e-5, \
                 max_groups_contributed = NULL, privacy_unit_column = uid) COUNT(*) AS c FROM t",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1, delta = 1e-5, \
                 max_groups_contributed = CAST('3' AS INT64), privacy_unit_column = uid) \
                 COUNT(*) AS c FROM t",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1, delta = 1e-5, \
                 max_groups_contributed = 1, privacy_unit_column = uid) COUNT(*) AS c FROM t",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "SELECT WITH AGGREGATION_THRESHOLD OPTIONS(max_groups_contributed = 1, \
                 max_rows_contributed = 1, threshold = 2, privacy_unit_column = uid) \
                 COUNT(nope) AS c FROM t",
                "Unrecognized name: nope at [1:145]",
            ),
            (
                "SELECT WITH AGGREGATION_THRESHOLD OPTIONS(max_groups_contributed = 1, \
                 max_rows_contributed = 1, threshold = 2, privacy_unit_column = uid) int64 FROM \
                 t",
                "You must use GROUP BY or aggregation function in a SELECT WITH \
                 AGGREGATION_THRESHOLD query, but it was absent at [1:139]",
            ),
            (
                "SELECT WITH AGGREGATION_THRESHOLD OPTIONS(threshold = 1+2, \
                 max_groups_contributed = 1, max_rows_contributed = 1, privacy_unit_column = \
                 uid) COUNT(*) AS c FROM t",
                "The aggregation threshold options specify mutually exclusive options \
                 max_rows_contributed and max_groups_contributed at [1:42]",
            ),
        ],
        OVER_THIS_CATALOGS_SHAPES,
        super::reply::service,
    );
}

#[test]
fn the_option_refusals_rank_after_with_recursive_nesting_and_ahead_of_sampling_and_view_columns() {
    super::reply::assert_replies_against(
        &a_catalog_with_a_privacy_policy_view(),
        &[
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(max_rows_contributed = 3, \
                 privacy_unit_column = uid) COUNT(*) AS c FROM t TABLESAMPLE BERNOULLI(1 \
                 PERCENT)",
                "max_rows_contributed is not supported at [1:41]",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(max_groups_contributed = 1, \
                 max_rows_contributed = 1, privacy_unit_column = uid) COUNT(*) AS c FROM t \
                 TABLESAMPLE BERNOULLI(1 PERCENT)",
                "At most one of the options max_groups_contributed or max_rows_contributed may \
                 be specified in differential privacy options, instead got: \
                 max_groups_contributed, max_rows_contributed at [1:41]",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(group_selection_strategy = \
                 PUBLIC_GROUPS, privacy_unit_column = uid) COUNT(*) AS c FROM t TABLESAMPLE \
                 BERNOULLI(1 PERCENT)",
                "Differential privacy option group_selection_strategy PUBLIC_GROUPS has not \
                 been enabled at [1:42]",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(group_selection_epsilon = 0.5, \
                 privacy_unit_column = uid) COUNT(*) AS c FROM t TABLESAMPLE BERNOULLI(1 \
                 PERCENT)",
                "Option group_selection_epsilon is not supported at [1:1]",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(max_groups_contributed = 1+2, \
                 privacy_unit_column = uid) COUNT(*) AS c FROM t TABLESAMPLE BERNOULLI(1 \
                 PERCENT)",
                "Option MAX_GROUPS_CONTRIBUTED must be an INT64 literal between 1 and \
                 2147483647 at [1:42]",
            ),
            (
                "SELECT * FROM (SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(delta = 0) COUNT(*) \
                 AS c FROM dp_v) TABLESAMPLE BERNOULLI(1 PERCENT)",
                "Unsupported option for SELECT WITH DIFFERENTIAL_PRIVACY: delta",
            ),
            (
                "SELECT * FROM (SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1) COUNT(*) \
                 AS c FROM dp_v) TABLESAMPLE BERNOULLI(1 PERCENT)",
                "Unsupported sampling method BERNOULLI for TABLESAMPLE.",
            ),
            (
                "SELECT * FROM (SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(delta = 0) COUNT(*) \
                 AS c FROM dp_v) TABLESAMPLE SYSTEM (10 PERCENT)",
                "Unsupported option for SELECT WITH DIFFERENTIAL_PRIVACY: delta",
            ),
            (
                "SELECT * FROM (SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(max_rows_contributed \
                 = 3, privacy_unit_column = uid) COUNT(*) AS c FROM t) TABLESAMPLE SYSTEM (10 \
                 PERCENT)",
                "max_rows_contributed is not supported at [1:56]",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(max_rows_contributed = 3, \
                 privacy_unit_column = uid) COUNT(*) AS c FROM t TABLESAMPLE SYSTEM (1 ROWS)",
                "max_rows_contributed is not supported at [1:41]",
            ),
            (
                "SELECT * FROM (WITH RECURSIVE r AS (SELECT 1 AS n UNION ALL SELECT n FROM r \
                 WHERE false) SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(max_rows_contributed = \
                 3, privacy_unit_column = n) COUNT(*) AS c FROM r)",
                "WITH RECURSIVE is only allowed at the top level of the SELECT, CREATE TABLE \
                 AS SELECT, CREATE VIEW, INSERT, EXPORT DATA statements.",
            ),
            (
                "SELECT * FROM (WITH RECURSIVE r AS (SELECT uid FROM dp_v UNION ALL SELECT uid \
                 FROM r WHERE false) SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(delta = 0) \
                 COUNT(*) AS c FROM r)",
                "WITH RECURSIVE is only allowed at the top level of the SELECT, CREATE TABLE \
                 AS SELECT, CREATE VIEW, INSERT, EXPORT DATA statements.",
            ),
            (
                "CREATE MATERIALIZED VIEW mv_probe (c) AS SELECT WITH DIFFERENTIAL_PRIVACY \
                 OPTIONS(max_rows_contributed = 3, privacy_unit_column = uid) COUNT(*) AS c \
                 FROM t",
                "max_rows_contributed is not supported at [1:82]",
            ),
            (
                "CREATE MATERIALIZED VIEW mv_probe (c) AS SELECT WITH DIFFERENTIAL_PRIVACY \
                 OPTIONS(delta = 0) COUNT(*) AS c FROM dp_v",
                "Unsupported option for SELECT WITH DIFFERENTIAL_PRIVACY: delta",
            ),
            (
                "CREATE MATERIALIZED VIEW mv_probe (n) AS WITH RECURSIVE r AS (SELECT 1 AS n \
                 UNION ALL SELECT n FROM r WHERE false) SELECT n FROM r",
                "WITH RECURSIVE is only allowed at the top level of the SELECT, CREATE TABLE \
                 AS SELECT, CREATE VIEW, INSERT, EXPORT DATA statements.",
            ),
        ],
        OVER_THIS_CATALOGS_SHAPES,
        super::reply::service,
    );
}

#[test]
fn a_stored_view_or_function_body_defers_the_differential_privacy_literal_rule() {
    super::reply::assert_replies_against(
        &a_catalog_with_a_privacy_policy_view(),
        &[
            (
                "CREATE VIEW v_probe AS SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = \
                 1+2, privacy_unit_column = uid) COUNT(*) AS c FROM t",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "CREATE VIEW v_probe AS SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1, \
                 delta = 1+2, privacy_unit_column = uid) COUNT(*) AS c FROM t",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "CREATE VIEW v_probe AS SELECT * FROM (SELECT WITH DIFFERENTIAL_PRIVACY \
                 OPTIONS(epsilon = 1+2, privacy_unit_column = uid) COUNT(*) AS c FROM t)",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "CREATE TABLE FUNCTION f_probe() AS SELECT WITH DIFFERENTIAL_PRIVACY \
                 OPTIONS(epsilon = 1+2, privacy_unit_column = uid) COUNT(*) AS c FROM t",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "CREATE FUNCTION sf_probe() AS ((SELECT WITH DIFFERENTIAL_PRIVACY \
                 OPTIONS(epsilon = 1+2, privacy_unit_column = uid) COUNT(*) FROM t))",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "CREATE TABLE ctas_probe AS SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = \
                 1+2, privacy_unit_column = uid) COUNT(*) AS c FROM t",
                "Differential privacy option epsilon must be a literal.",
            ),
            (
                "CREATE MATERIALIZED VIEW mv_probe AS SELECT WITH DIFFERENTIAL_PRIVACY \
                 OPTIONS(epsilon = 1+2, privacy_unit_column = uid) COUNT(*) AS c FROM t",
                "Differential privacy option epsilon must be a literal.",
            ),
            (
                "CREATE VIEW v_probe AS SELECT WITH AGGREGATION_THRESHOLD OPTIONS(threshold = \
                 1+2, privacy_unit_column = uid) COUNT(*) AS c FROM t",
                "Aggregation threshold option must be an INT64 literal.",
            ),
            (
                "CREATE TABLE FUNCTION f_probe() AS SELECT WITH AGGREGATION_THRESHOLD \
                 OPTIONS(threshold = 1+2, privacy_unit_column = uid) COUNT(*) AS c FROM t",
                "Aggregation threshold option must be an INT64 literal.",
            ),
        ],
        OVER_THIS_CATALOGS_SHAPES,
        super::reply::service,
    );
}

#[test]
fn epsilon_delta_and_the_contribution_bound_are_checked_in_written_order_after_the_clause() {
    super::reply::assert_replies_against(
        &a_catalog_with_a_privacy_policy_view(),
        &[
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 0, delta = 1e-5, \
                 privacy_unit_column = uid) COUNT(*) AS c FROM t",
                "Epsilon must be finite and positive, but is 0",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = -0.0, delta = 1e-5, \
                 privacy_unit_column = uid) COUNT(*) AS c FROM t",
                "Epsilon must be finite and positive, but is -0",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = NULL, delta = 1e-5, \
                 privacy_unit_column = uid) COUNT(*) AS c FROM t",
                "Differential privacy option EPSILON must be set and non-NULL.",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = CAST('nan' AS FLOAT64), \
                 delta = 1e-5, privacy_unit_column = uid) COUNT(*) AS c FROM t",
                "Epsilon must be finite and positive, but is nan",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = CAST('inf' AS FLOAT64), \
                 delta = 1e-5, privacy_unit_column = uid) COUNT(*) AS c FROM t",
                "Epsilon must be finite and positive, but is inf",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = CAST('-inf' AS FLOAT64), \
                 delta = 1e-5, privacy_unit_column = uid) COUNT(*) AS c FROM t",
                "Epsilon must be finite and positive, but is -inf",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1e400, delta = 1e-5, \
                 privacy_unit_column = uid) COUNT(*) AS c FROM t",
                "Epsilon must be finite and positive, but is inf",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1e300, delta = 1e-5, \
                 privacy_unit_column = uid) COUNT(*) AS c FROM t",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1e-300, delta = 1e-5, \
                 privacy_unit_column = uid) COUNT(*) AS c FROM t",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1, delta = 0, \
                 privacy_unit_column = uid) COUNT(*) AS c FROM t",
                "Delta must be finite, positive, and no greater than 1 but is 0",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1, delta = NULL, \
                 privacy_unit_column = uid) COUNT(*) AS c FROM t",
                "Differential privacy option DELTA must be set and non-NULL.",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1, delta = 2, \
                 privacy_unit_column = uid) COUNT(*) AS c FROM t",
                "Delta must be finite, positive, and no greater than 1 but is 2",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1, delta = 1, \
                 privacy_unit_column = uid) COUNT(*) AS c FROM t",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1, delta = -1, \
                 privacy_unit_column = uid) COUNT(*) AS c FROM t",
                "Delta must be finite, positive, and no greater than 1 but is -1",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1, delta = CAST('nan' AS \
                 FLOAT64), privacy_unit_column = uid) COUNT(*) AS c FROM t",
                "Delta must be finite, positive, and no greater than 1 but is nan",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1, delta = CAST('inf' AS \
                 FLOAT64), privacy_unit_column = uid) COUNT(*) AS c FROM t",
                "Delta must be finite, positive, and no greater than 1 but is inf",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1, delta = 1e-400, \
                 privacy_unit_column = uid) COUNT(*) AS c FROM t",
                "Delta must be finite, positive, and no greater than 1 but is 0",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1, delta = 1.0000001, \
                 privacy_unit_column = uid) COUNT(*) AS c FROM t",
                "Delta must be finite, positive, and no greater than 1 but is 1",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1, delta = NUMERIC '1.5', \
                 privacy_unit_column = uid) COUNT(*) AS c FROM t",
                "Delta must be finite, positive, and no greater than 1 but is 1.5",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(delta = 1e-5, privacy_unit_column = \
                 uid) COUNT(*) AS c FROM t",
                "Differential privacy option EPSILON must be set and non-NULL.",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1, privacy_unit_column = \
                 uid) COUNT(*) AS c FROM t",
                "Differential privacy option DELTA must be set and non-NULL.",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(privacy_unit_column = uid) COUNT(*) \
                 AS c FROM t",
                "Differential privacy option EPSILON must be set and non-NULL.",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 0, delta = 0, \
                 privacy_unit_column = uid) COUNT(*) AS c FROM t",
                "Epsilon must be finite and positive, but is 0",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(delta = 0, epsilon = 0, \
                 privacy_unit_column = uid) COUNT(*) AS c FROM t",
                "Delta must be finite, positive, and no greater than 1 but is 0",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = NULL, delta = 0, \
                 privacy_unit_column = uid) COUNT(*) AS c FROM t",
                "Differential privacy option EPSILON must be set and non-NULL.",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(delta = 0, epsilon = NULL, \
                 privacy_unit_column = uid) COUNT(*) AS c FROM t",
                "Delta must be finite, positive, and no greater than 1 but is 0",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 0, delta = NULL, \
                 privacy_unit_column = uid) COUNT(*) AS c FROM t",
                "Epsilon must be finite and positive, but is 0",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(delta = NULL, epsilon = 0, \
                 privacy_unit_column = uid) COUNT(*) AS c FROM t",
                "Differential privacy option DELTA must be set and non-NULL.",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 0, delta = 1+2, \
                 privacy_unit_column = uid) COUNT(*) AS c FROM t",
                "Epsilon must be finite and positive, but is 0",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(delta = 1+2, epsilon = 0, \
                 privacy_unit_column = uid) COUNT(*) AS c FROM t",
                "Differential privacy option delta must be a literal.",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1+2, delta = 0, \
                 privacy_unit_column = uid) COUNT(*) AS c FROM t",
                "Differential privacy option epsilon must be a literal.",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(delta = 0, epsilon = 1+2, \
                 privacy_unit_column = uid) COUNT(*) AS c FROM t",
                "Delta must be finite, positive, and no greater than 1 but is 0",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 0, delta = 1e-5) COUNT(*) \
                 AS c FROM t",
                "A SELECT WITH DIFFERENTIAL_PRIVACY query must query data with a specified \
                 privacy unit column at [1:1]",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 0, delta = 1e-5, \
                 privacy_unit_column = uid) ARRAY_AGG(int64) AS c FROM t",
                "Unsupported function in DIFFERENTIAL_PRIVACY clause: ARRAY_AGG at [1:96]",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 0, delta = 1e-5, \
                 privacy_unit_column = uid) COUNT(*) AS c, SAFE.SUM(int64) AS s FROM t",
                "Epsilon must be finite and positive, but is 0",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 0, delta = 1e-5, \
                 max_groups_contributed = 1+2, privacy_unit_column = uid) COUNT(*) AS c FROM t",
                "Option MAX_GROUPS_CONTRIBUTED must be an INT64 literal between 1 and \
                 2147483647 at [1:69]",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1, delta = 1e-5, \
                 max_groups_contributed = 82000, privacy_unit_column = uid) COUNT(*) AS c FROM t",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1, delta = 1e-5, \
                 max_groups_contributed = 82001, privacy_unit_column = uid) COUNT(*) AS c FROM t",
                "Anonymization option kappa must be an integer between 1 and 82000",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1, delta = 1e-5, \
                 max_groups_contributed = 2147483647, privacy_unit_column = uid) COUNT(*) AS c \
                 FROM t",
                "Anonymization option kappa must be an integer between 1 and 82000",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 0, delta = 1e-5, \
                 max_groups_contributed = 82001, privacy_unit_column = uid) COUNT(*) AS c FROM t",
                "Epsilon must be finite and positive, but is 0",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(max_groups_contributed = 82001, \
                 epsilon = CAST('nan' AS FLOAT64), delta = 1e-5, privacy_unit_column = uid) \
                 COUNT(*) AS c FROM t",
                "Anonymization option kappa must be an integer between 1 and 82000",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1, max_groups_contributed \
                 = 82001, privacy_unit_column = uid) COUNT(*) AS c FROM t",
                "Anonymization option kappa must be an integer between 1 and 82000",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1, delta = NULL, \
                 max_groups_contributed = 82001, privacy_unit_column = uid) COUNT(*) AS c FROM t",
                "Differential privacy option DELTA must be set and non-NULL.",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1, delta = 1e-5, \
                 max_groups_contributed = 82001) COUNT(*) AS c FROM t",
                "A SELECT WITH DIFFERENTIAL_PRIVACY query must query data with a specified \
                 privacy unit column at [1:1]",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1, delta = 1e-5, \
                 max_groups_contributed = 82001, privacy_unit_column = uid) ARRAY_AGG(int64) AS \
                 c FROM t",
                "Unsupported function in DIFFERENTIAL_PRIVACY clause: ARRAY_AGG at [1:128]",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1, delta = 1e-5, \
                 max_groups_contributed = 82001, privacy_unit_column = uid) COUNT(*) AS c, \
                 SAFE.SUM(int64) AS s FROM t",
                "Anonymization option kappa must be an integer between 1 and 82000",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 0, delta = 1e-5, \
                 privacy_unit_column = uid) COUNT(*) AS c FROM (SELECT WITH \
                 DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1, delta = 0, privacy_unit_column = \
                 uid) COUNT(*) AS uid FROM t)",
                "Epsilon must be finite and positive, but is 0",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1, delta = 1e-5, \
                 privacy_unit_column = uid) COUNT(*) AS c FROM (SELECT WITH \
                 DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 0, delta = 1e-5, privacy_unit_column = \
                 uid) COUNT(*) AS uid FROM t)",
                "Epsilon must be finite and positive, but is 0",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1+2, delta = 1e-5, \
                 privacy_unit_column = uid) COUNT(*) AS c FROM (SELECT WITH \
                 DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 0, delta = 1e-5, privacy_unit_column = \
                 uid) COUNT(*) AS uid FROM t)",
                "Differential privacy option epsilon must be a literal.",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 0, delta = 1e-5, \
                 privacy_unit_column = uid) COUNT(*) AS c FROM (SELECT WITH \
                 DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1+2, delta = 1e-5, privacy_unit_column \
                 = uid) COUNT(*) AS uid FROM t)",
                "Epsilon must be finite and positive, but is 0",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1, privacy_unit_column = \
                 uid) SUM(int64, contribution_bounds_per_group => (0, 1)) AS c FROM t",
                "Differential privacy option DELTA must be set and non-NULL.",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1, privacy_unit_column = \
                 uid) COUNT(*) AS c FROM t GROUP BY int64",
                "Differential privacy option DELTA must be set and non-NULL.",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = CAST('nan' AS FLOAT64)) \
                 COUNT(*) AS c FROM dp_v",
                "Epsilon must be finite and positive, but is nan",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = CAST('nan' AS FLOAT64)) \
                 ARRAY_AGG(int64) AS c FROM dp_v",
                "Unsupported function in DIFFERENTIAL_PRIVACY clause: ARRAY_AGG at [1:76]",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = CAST('nan' AS FLOAT64)) \
                 COUNT(*) AS c, SAFE.SUM(int64) AS s FROM dp_v",
                "Epsilon must be finite and positive, but is nan",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1) COUNT(*) AS c FROM dp_v",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY COUNT(*) AS c FROM dp_v",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(max_groups_contributed = 1, \
                 privacy_unit_column = uid) COUNT(*) AS c FROM (SELECT WITH \
                 DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1) COUNT(*) AS uid FROM dp_v)",
                "Differential privacy option EPSILON must be set and non-NULL.",
            ),
            (
                "CREATE VIEW v_probe AS SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 0, \
                 delta = 1e-5, privacy_unit_column = uid) COUNT(*) AS c FROM t",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "CREATE VIEW v_probe AS SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(delta = 1e-5, \
                 privacy_unit_column = uid) COUNT(*) AS c FROM t",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "CREATE VIEW v_probe AS SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = \
                 CAST('nan' AS FLOAT64), delta = 1e-5, privacy_unit_column = uid) COUNT(*) AS c \
                 FROM t",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "CREATE VIEW v_probe AS SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1, \
                 delta = 1e-5, max_groups_contributed = 82001, privacy_unit_column = uid) \
                 COUNT(*) AS c FROM t",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "CREATE TABLE FUNCTION f_probe() AS SELECT WITH DIFFERENTIAL_PRIVACY \
                 OPTIONS(epsilon = 0, delta = 1e-5, privacy_unit_column = uid) COUNT(*) AS c \
                 FROM t",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "CREATE TABLE ctas_probe AS SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = \
                 0, delta = 1e-5, privacy_unit_column = uid) COUNT(*) AS c FROM t",
                "Epsilon must be finite and positive, but is 0",
            ),
            (
                "CREATE TABLE ctas_probe AS SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = \
                 1, delta = 1e-5, max_groups_contributed = 82001, privacy_unit_column = uid) \
                 COUNT(*) AS c FROM t",
                "Anonymization option kappa must be an integer between 1 and 82000",
            ),
            (
                "CREATE MATERIALIZED VIEW mv_probe AS SELECT WITH DIFFERENTIAL_PRIVACY \
                 OPTIONS(epsilon = 0, delta = 1e-5, privacy_unit_column = uid) COUNT(*) AS c \
                 FROM t",
                "Epsilon must be finite and positive, but is 0",
            ),
        ],
        OVER_THIS_CATALOGS_SHAPES,
        super::reply::service,
    );
}

const OVER_THE_SECOND_RUN_DATASET: &str = "dry run 2026-10-21 against bigquerytest-503519 \
                                            with defaultDataset sq_run_dp_followups2, whose t \
                                            and dp_v have this catalog's columns, dp_v being a \
                                            view with a differential_privacy_policy whose \
                                            privacy_unit_column is uid";

#[test]
fn the_option_list_refusals_answer_once_the_clauses_own_select_block_resolves() {
    super::reply::assert_replies_against(
        &a_catalog_with_a_privacy_policy_view(),
        &[
            (
                "SELECT nope FROM (SELECT WITH DIFFERENTIAL_PRIVACY \
                 OPTIONS(max_rows_contributed = 3, privacy_unit_column = uid) COUNT(*) AS c \
                 FROM t)",
                "max_rows_contributed is not supported at [1:59]",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1, delta = 1e-5, \
                 privacy_unit_column = uid) COUNT(nope) AS c FROM (SELECT WITH \
                 DIFFERENTIAL_PRIVACY OPTIONS(max_rows_contributed = 3, privacy_unit_column = \
                 uid) COUNT(*) AS uid FROM t)",
                "max_rows_contributed is not supported at [1:159]",
            ),
            (
                "SELECT c FROM (SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(max_rows_contributed \
                 = 3, privacy_unit_column = uid) COUNT(*) AS c FROM t) ORDER BY nope",
                "max_rows_contributed is not supported at [1:56]",
            ),
            (
                "SELECT * FROM (SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(max_rows_contributed \
                 = 3, privacy_unit_column = uid) COUNT(*) AS c FROM t), (SELECT nope)",
                "max_rows_contributed is not supported at [1:56]",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(max_rows_contributed = 3, \
                 privacy_unit_column = uid) COUNT(*) AS c FROM t LIMIT 'a'",
                "max_rows_contributed is not supported at [1:41]",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(max_rows_contributed = 3, \
                 privacy_unit_column = uid) COUNT(*) AS c FROM t UNION ALL SELECT nope",
                "max_rows_contributed is not supported at [1:41]",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(max_rows_contributed = 3, \
                 privacy_unit_column = uid) COUNT(*) AS c FROM t ORDER BY nope",
                "Unrecognized name: nope at [1:125]",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(max_rows_contributed = 3, \
                 privacy_unit_column = uid) COUNT(*) AS c FROM t HAVING nope",
                "Unrecognized name: nope at [1:123]",
            ),
            (
                "CREATE TABLE r1 (a STRING) AS SELECT WITH DIFFERENTIAL_PRIVACY \
                 OPTIONS(max_rows_contributed = 3, privacy_unit_column = uid) COUNT(*) AS c \
                 FROM t",
                "max_rows_contributed is not supported at [1:71]",
            ),
            (
                "CREATE VIEW r2 (a, b) AS SELECT WITH DIFFERENTIAL_PRIVACY \
                 OPTIONS(max_rows_contributed = 3, privacy_unit_column = uid) COUNT(*) AS c \
                 FROM t",
                "max_rows_contributed is not supported at [1:66]",
            ),
            (
                "CREATE TABLE r3 PARTITION BY nope AS SELECT WITH DIFFERENTIAL_PRIVACY \
                 OPTIONS(max_rows_contributed = 3, privacy_unit_column = uid) COUNT(*) AS c \
                 FROM t",
                "max_rows_contributed is not supported at [1:78]",
            ),
            (
                "CREATE TEMP VIEW tv AS SELECT WITH DIFFERENTIAL_PRIVACY \
                 OPTIONS(max_rows_contributed = 3, privacy_unit_column = uid) COUNT(*) AS c \
                 FROM t",
                "max_rows_contributed is not supported at [1:64]",
            ),
            (
                "@{a=1} CREATE VIEW hv AS SELECT WITH DIFFERENTIAL_PRIVACY \
                 OPTIONS(max_rows_contributed = 3, privacy_unit_column = uid) COUNT(*) AS c \
                 FROM t",
                "max_rows_contributed is not supported at [1:66]",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(max_rows_contributed = 3, \
                 privacy_unit_column = uid) COUNT(*) AS c FROM (SELECT WITH \
                 DIFFERENTIAL_PRIVACY OPTIONS(min_privacy_units_per_group = 3, \
                 privacy_unit_column = uid) COUNT(*) AS uid FROM t)",
                "min_privacy_units_per_group is not supported at [1:155]",
            ),
            (
                "WITH w AS (SELECT WITH DIFFERENTIAL_PRIVACY \
                 OPTIONS(min_privacy_units_per_group = 3, privacy_unit_column = uid) COUNT(*) \
                 AS uid FROM t) SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(max_rows_contributed = \
                 3, privacy_unit_column = uid) COUNT(*) AS c FROM w",
                "min_privacy_units_per_group is not supported at [1:52]",
            ),
            (
                "SELECT * FROM (SELECT WITH DIFFERENTIAL_PRIVACY \
                 OPTIONS(min_privacy_units_per_group = 3, privacy_unit_column = uid) COUNT(*) \
                 AS a FROM t), (SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(max_rows_contributed = \
                 3, privacy_unit_column = uid) COUNT(*) AS b FROM t)",
                "min_privacy_units_per_group is not supported at [1:56]",
            ),
            (
                "SELECT * FROM (SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(max_rows_contributed \
                 = 3, privacy_unit_column = uid) COUNT(*) AS c FROM t), (WITH RECURSIVE r AS \
                 (SELECT 1 AS n UNION ALL SELECT n FROM r WHERE false) SELECT n FROM r)",
                "WITH RECURSIVE is only allowed at the top level of the SELECT, CREATE TABLE \
                 AS SELECT, CREATE VIEW, INSERT, EXPORT DATA statements.",
            ),
            (
                "SELECT WITH AGGREGATION_THRESHOLD OPTIONS(max_groups_contributed = 1, \
                 max_rows_contributed = 1, threshold = 2, privacy_unit_column = uid) COUNT(*) \
                 AS c FROM t LIMIT 'a'",
                "The aggregation threshold options specify mutually exclusive options \
                 max_rows_contributed and max_groups_contributed at [1:42]",
            ),
        ],
        OVER_THE_SECOND_RUN_DATASET,
        super::reply::service,
    );
}

#[test]
fn the_policy_then_the_value_refusals_answer_ahead_of_every_post_resolver_rule() {
    super::reply::assert_replies_against(
        &a_catalog_with_a_privacy_policy_view(),
        &[
            (
                "SELECT nope FROM (SELECT WITH DIFFERENTIAL_PRIVACY \
                 OPTIONS(group_selection_epsilon = 0.5, privacy_unit_column = uid) COUNT(*) AS \
                 c FROM t)",
                "Unrecognized name: nope at [1:8]",
            ),
            (
                "SELECT nope FROM (SELECT WITH DIFFERENTIAL_PRIVACY \
                 OPTIONS(max_groups_contributed = 1+2, privacy_unit_column = uid) COUNT(*) AS c \
                 FROM t)",
                "Unrecognized name: nope at [1:8]",
            ),
            (
                "SELECT * FROM (SELECT WITH DIFFERENTIAL_PRIVACY \
                 OPTIONS(group_selection_epsilon = 0.5, privacy_unit_column = uid) COUNT(*) AS \
                 c FROM t), (SELECT nope)",
                "Unrecognized name: nope at [1:146]",
            ),
            (
                "CREATE TABLE q7 (a STRING) AS SELECT WITH DIFFERENTIAL_PRIVACY \
                 OPTIONS(group_selection_epsilon = 0.5, privacy_unit_column = uid) COUNT(*) AS \
                 c FROM t",
                "Column 'a' has type STRING which cannot be coerced from query output type \
                 INT64 at [1:18]",
            ),
            (
                "CREATE TABLE q6 PARTITION BY nope AS SELECT WITH DIFFERENTIAL_PRIVACY \
                 OPTIONS(max_groups_contributed = 1+2, privacy_unit_column = uid) COUNT(*) AS c \
                 FROM t",
                "Unrecognized name: nope at [1:30]",
            ),
            (
                "@{a=1} CREATE VIEW hv AS SELECT WITH DIFFERENTIAL_PRIVACY \
                 OPTIONS(max_groups_contributed = 1+2, privacy_unit_column = uid) COUNT(*) AS c \
                 FROM t",
                "Option MAX_GROUPS_CONTRIBUTED must be an INT64 literal between 1 and \
                 2147483647 at [1:67]",
            ),
            (
                "CREATE TEMP VIEW tv AS SELECT WITH DIFFERENTIAL_PRIVACY \
                 OPTIONS(max_groups_contributed = 1+2, privacy_unit_column = uid) COUNT(*) AS c \
                 FROM t",
                "Option MAX_GROUPS_CONTRIBUTED must be an INT64 literal between 1 and \
                 2147483647 at [1:65]",
            ),
            (
                "CREATE TEMP VIEW tv AS SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(delta = 0) \
                 COUNT(*) AS c FROM dp_v",
                "Unsupported option for SELECT WITH DIFFERENTIAL_PRIVACY: delta",
            ),
            (
                "@{a=1} CREATE VIEW hv AS SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(delta = 0) \
                 COUNT(*) AS c FROM dp_v",
                "Unsupported option for SELECT WITH DIFFERENTIAL_PRIVACY: delta",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(max_groups_contributed = 1+2, \
                 privacy_unit_column = uid) COUNT(*) AS c FROM (SELECT WITH \
                 DIFFERENTIAL_PRIVACY OPTIONS(group_selection_epsilon = 0.5, \
                 privacy_unit_column = uid) COUNT(*) AS uid FROM t)",
                "Option MAX_GROUPS_CONTRIBUTED must be an INT64 literal between 1 and \
                 2147483647 at [1:42]",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(max_groups_contributed = 1+2, \
                 privacy_unit_column = uid) COUNT(*) AS c FROM (SELECT WITH \
                 DIFFERENTIAL_PRIVACY OPTIONS(max_groups_contributed = 0, privacy_unit_column = \
                 uid) COUNT(*) AS uid FROM t)",
                "Option MAX_GROUPS_CONTRIBUTED must be an INT64 literal between 1 and \
                 2147483647 at [1:42]",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(group_selection_strategy = \
                 PUBLIC_GROUPS, privacy_unit_column = uid) COUNT(*) AS c FROM (SELECT WITH \
                 DIFFERENTIAL_PRIVACY OPTIONS(max_groups_contributed = 1+2, privacy_unit_column \
                 = uid) COUNT(*) AS uid FROM t)",
                "Differential privacy option group_selection_strategy PUBLIC_GROUPS has not \
                 been enabled at [1:42]",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(group_selection_epsilon = 0.5, \
                 privacy_unit_column = uid) COUNT(*) AS c FROM (SELECT WITH \
                 DIFFERENTIAL_PRIVACY OPTIONS(max_groups_contributed = 1+2, privacy_unit_column \
                 = uid) COUNT(*) AS uid FROM t)",
                "Option group_selection_epsilon is not supported at [1:1]",
            ),
            (
                "SELECT * FROM (SELECT WITH DIFFERENTIAL_PRIVACY \
                 OPTIONS(max_groups_contributed = 1+2, privacy_unit_column = uid) COUNT(*) AS a \
                 FROM t), (SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(group_selection_epsilon = \
                 0.5, privacy_unit_column = uid) COUNT(*) AS b FROM t)",
                "Option MAX_GROUPS_CONTRIBUTED must be an INT64 literal between 1 and \
                 2147483647 at [1:57]",
            ),
            (
                "SELECT nope FROM (SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(delta = 0) \
                 COUNT(*) AS c FROM dp_v)",
                "Unrecognized name: nope at [1:8]",
            ),
            (
                "CREATE TABLE q9 (a STRING) AS SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(delta \
                 = 0) COUNT(*) AS c FROM dp_v",
                "Column 'a' has type STRING which cannot be coerced from query output type \
                 INT64 at [1:18]",
            ),
            (
                "SELECT * FROM (SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(delta = 0) COUNT(*) \
                 AS a FROM dp_v), (SELECT WITH DIFFERENTIAL_PRIVACY \
                 OPTIONS(max_groups_contributed = 1+2, privacy_unit_column = uid) COUNT(*) AS b \
                 FROM t)",
                "Unsupported option for SELECT WITH DIFFERENTIAL_PRIVACY: delta",
            ),
            (
                "SELECT * FROM (SELECT WITH DIFFERENTIAL_PRIVACY \
                 OPTIONS(max_groups_contributed = 1+2, privacy_unit_column = uid) COUNT(*) AS a \
                 FROM t), (SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(delta = 0) COUNT(*) AS b \
                 FROM dp_v)",
                "Unsupported option for SELECT WITH DIFFERENTIAL_PRIVACY: delta",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(group_selection_epsilon = 0.5, \
                 privacy_unit_column = uid) COUNT(*) AS c FROM (SELECT WITH \
                 DIFFERENTIAL_PRIVACY OPTIONS(delta = 0) COUNT(*) AS uid FROM dp_v)",
                "Unsupported option for SELECT WITH DIFFERENTIAL_PRIVACY: delta",
            ),
            (
                "WITH w AS (SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(delta = 0) COUNT(*) AS \
                 uid FROM dp_v) SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(max_groups_contributed \
                 = 1+2, privacy_unit_column = uid) COUNT(*) AS c FROM w",
                "Unsupported option for SELECT WITH DIFFERENTIAL_PRIVACY: delta",
            ),
            (
                "WITH w AS (SELECT * FROM dp_v) SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(delta \
                 = 0) COUNT(*) AS c FROM w",
                "Unsupported option for SELECT WITH DIFFERENTIAL_PRIVACY: delta",
            ),
            (
                "WITH w AS (SELECT * FROM dp_v), x AS (SELECT * FROM w) SELECT WITH \
                 DIFFERENTIAL_PRIVACY OPTIONS(max_groups_contributed = 1) COUNT(*) AS c FROM x",
                "Unsupported option for SELECT WITH DIFFERENTIAL_PRIVACY: \
                 max_groups_contributed",
            ),
        ],
        OVER_THE_SECOND_RUN_DATASET,
        super::reply::service,
    );
}

#[test]
fn a_cast_that_does_not_fold_is_not_a_literal_privacy_option_value() {
    super::reply::assert_replies_against(
        &a_catalog_with_a_privacy_policy_view(),
        &[
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = CAST('abc' AS FLOAT64), \
                 privacy_unit_column = uid) COUNT(*) AS c FROM t",
                "Differential privacy option epsilon must be a literal.",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(delta = CAST('abc' AS FLOAT64), \
                 privacy_unit_column = uid) COUNT(*) AS c FROM t",
                "Differential privacy option delta must be a literal.",
            ),
            (
                "SELECT WITH AGGREGATION_THRESHOLD OPTIONS(threshold = CAST('abc' AS INT64), \
                 privacy_unit_column = uid) COUNT(*) AS c FROM t",
                "Aggregation threshold option must be an INT64 literal.",
            ),
        ],
        OVER_A_PRIVACY_POLICY_VIEW,
        super::reply::service,
    );
}

#[test]
fn an_outer_privacy_clause_over_a_nested_privacy_aggregate_reads_plain_data() {
    let over = |input: &str| {
        format!(
            "(SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1{input}) COUNT(*) AS uid FROM "
        )
    };
    let policy = format!("{}dp_v)", over(""));
    let plain = format!(
        "{}(SELECT 1 AS uid))",
        over(", delta = 1e-5, privacy_unit_column = uid")
    );
    let unit_column = "A SELECT WITH DIFFERENTIAL_PRIVACY query must query data with a specified \
                       privacy unit column at [1:1]";
    super::reply::assert_replies_against(
        &a_catalog_with_a_privacy_policy_view(),
        &[
            (
                format!(
                    "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(delta = 0) COUNT(*) AS c FROM {policy}"
                ),
                unit_column,
            ),
            (
                format!(
                    "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1) COUNT(*) AS c FROM {policy}"
                ),
                unit_column,
            ),
            (
                format!(
                    "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1+2, delta = 1e-5, \
                     privacy_unit_column = uid) COUNT(*) AS c FROM {policy}"
                ),
                "Differential privacy option epsilon must be a literal.",
            ),
            (
                format!("SELECT WITH AGGREGATION_THRESHOLD COUNT(*) AS c FROM {policy}"),
                "SELECT WITH AGGREGATION_THRESHOLD must query at least one table with privacy \
                 policy or specify threshold and privacy_unit_column options.",
            ),
            (
                format!(
                    "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1+2, delta = 1e-5, \
                     privacy_unit_column = uid) COUNT(*) AS c FROM {plain}"
                ),
                "Differential privacy option epsilon must be a literal.",
            ),
            (
                format!(
                    "SELECT WITH AGGREGATION_THRESHOLD OPTIONS(threshold = 1+2, \
                     privacy_unit_column = uid) COUNT(*) AS c FROM {plain}"
                ),
                "Aggregation threshold option must be an INT64 literal.",
            ),
            (
                "SELECT WITH AGGREGATION_THRESHOLD OPTIONS(threshold = 1+2, privacy_unit_column = \
                 uid) COUNT(*) AS c FROM (SELECT WITH AGGREGATION_THRESHOLD OPTIONS(threshold = 2, \
                 privacy_unit_column = uid) COUNT(*) AS uid FROM (SELECT 1 AS uid))"
                    .to_owned(),
                "Aggregation threshold option must be an INT64 literal.",
            ),
        ],
        "dry run 2026-10-21 against bigquerytest-503519: over a nested clause reading \
         sq_run_rvw_dpopt.pv, a view of dp_v's shape and policy named here without its dataset, \
         and over a nested clause reading no table",
        super::reply::service,
    );
}

#[test]
fn a_composite_grouping_refusal_names_the_group_by_clause() {
    super::reply::assert_replies_against(
        &a_catalog_with_a_privacy_policy_view(),
        &[
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1, delta = 1e-5, \
                 privacy_unit_column = uid) COUNT(*) AS c FROM t GROUP BY CUBE(int64)",
                "GROUP BY CUBE is not supported in anonymization queries at [1:126]",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1, delta = 1e-5, \
                 privacy_unit_column = uid) COUNT(*) AS c FROM t GROUP BY GROUPING SETS(int64)",
                "GROUP BY GROUPING SETS is not supported in anonymization queries at [1:126]",
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1, delta = 1e-5, \
                 privacy_unit_column = uid) COUNT(*) AS c FROM t GROUP BY ROLLUP(int64)",
                "GROUP BY ROLLUP is not supported in anonymization queries at [1:126]",
            ),
        ],
        OVER_THIS_CATALOGS_SHAPES,
        super::reply::service,
    );
}

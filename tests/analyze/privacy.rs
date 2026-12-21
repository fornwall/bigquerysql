use super::{
    ACCEPTED, assert_outcomes, assert_outcomes_against, assert_outcomes_with, catalog, rejected,
};
use bigquerysql::ErrorKind;
use bigquerysql::{
    AnalysisKind, AnalyzeOptions, Column, QueryParameters, SimpleCatalog, SimpleTable, Type,
};

const NO_THRESHOLD_SOURCE: &str = "SELECT WITH AGGREGATION_THRESHOLD must query at least one \
    table with privacy policy or specify threshold and privacy_unit_column options.";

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
    assert_outcomes_against(
        &private,
        &[
            (
                "SELECT WITH AGGREGATION_THRESHOLD COUNT(*) FROM private",
                ACCEPTED,
            ),
            (
                "WITH q AS (SELECT uid FROM private) \
                 SELECT WITH AGGREGATION_THRESHOLD COUNT(*) FROM q",
                ACCEPTED,
            ),
            (
                "WITH q AS (SELECT uid FROM private), r AS (SELECT uid FROM q) \
                 SELECT WITH AGGREGATION_THRESHOLD COUNT(*) FROM r",
                ACCEPTED,
            ),
            (
                "SELECT WITH AGGREGATION_THRESHOLD COUNT(*) \
                 FROM (WITH q AS (SELECT uid FROM private) SELECT uid FROM q)",
                ACCEPTED,
            ),
            // An unreferenced WITH entry is not a read of the table.
            (
                "WITH q AS (SELECT uid FROM private) \
                 SELECT WITH AGGREGATION_THRESHOLD COUNT(*) FROM (SELECT 1 AS uid)",
                NO_THRESHOLD_SOURCE,
            ),
            (
                "SELECT WITH AGGREGATION_THRESHOLD COUNT(*) \
                 FROM (WITH q AS (SELECT uid FROM private), r AS (SELECT 1 AS uid) SELECT uid FROM r)",
                NO_THRESHOLD_SOURCE,
            ),
        ],
    );
}

const DP_OPTIONS: &str = "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon=1.0, delta=1e-5, \
                          max_groups_contributed=1, privacy_unit_column=uid)";

const DP_INPUT: &str = "FROM UNNEST([STRUCT(1 AS uid, 2.0 AS d)])";

#[track_caller]
fn assert_dp_call_outcomes(cases: &[(&str, &str)]) {
    let cases: Vec<(String, &str)> = cases
        .iter()
        .map(|(call, reply)| (format!("{DP_OPTIONS} {call} {DP_INPUT}"), *reply))
        .collect();
    assert_outcomes(&cases);
}

#[test]
fn dp_aggregates_bind_named_arguments_through_the_shared_binder() {
    assert_dp_call_outcomes(&[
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
fn dp_aggregates_bind_names_against_report_signatures() {
    assert_dp_call_outcomes(&[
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
}

#[test]
fn a_report_format_refusal_needs_every_signature_to_refuse() {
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
        let error = rejected(&format!("{DP_OPTIONS} {call} {DP_INPUT}"));
        let sentence = error.message();
        assert_eq!(
            bigquerysql::dialect::is_report_format_error(sentence),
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
    assert_dp_call_outcomes(&cases);
}

#[test]
fn a_dp_contribution_bound_must_be_a_literal_or_parameter() {
    assert_dp_call_outcomes(&[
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
fn dp_contribution_bounds_coerce_field_by_field() {
    let avg_bound_is_not_a_literal = "Argument 'contribution_bounds_per_group' to AVG must be \
                                      a literal or query parameter at [1:125]";
    assert_dp_call_outcomes(&[
        (
            "AVG(uid, contribution_bounds_per_group => (0,100))",
            ACCEPTED,
        ),
        ("AVG(d, contribution_bounds_per_group => (0, 1))", ACCEPTED),
        (
            "AVG(d, contribution_bounds_per_group => STRUCT<a INT64, b INT64>(0, 1))",
            ACCEPTED,
        ),
        (
            "SUM(uid, contribution_bounds_per_group => (0.5, 1))",
            ACCEPTED,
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
fn a_dp_aggregate_refuses_argument_modifiers_as_an_aggregate_operator() {
    assert_dp_call_outcomes(&[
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
}

#[test]
fn dp_argument_values_resolve_before_their_names_are_bound() {
    assert_dp_call_outcomes(&[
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
fn dp_var_pop_stddev_pop_and_approx_aggregates_are_not_found() {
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
        let error = rejected(&format!("SELECT WITH DIFFERENTIAL_PRIVACY {call} FROM t"));
        assert_eq!(
            error.to_string(),
            format!("Function not found: `{dp_name}` at [1:34]"),
            "for `{call}`",
        );
        assert_eq!(
            error.kind(),
            ErrorKind::Analysis(AnalysisKind::NameNotFound)
        );
        assert!(
            bigquerysql::dialect::is_unregistered_differential_privacy_function(error.message())
        );
    }
    for registered_or_absent in ["sum", "count_star", "percentile_cont", "max"] {
        assert!(
            !bigquerysql::dialect::is_unregistered_differential_privacy_function(&format!(
                "Function not found: `$differential_privacy_{registered_or_absent}`"
            ))
        );
    }
}

#[test]
fn a_query_parameter_is_not_a_literal_privacy_option_value() {
    let options = AnalyzeOptions::default().with_query_parameters(QueryParameters::named([
        ("eps", Type::Float64),
        ("n", Type::Int64),
    ]));
    assert_outcomes_with(
        &catalog(),
        &options,
        &[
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
        ],
    );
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

#[test]
fn a_privacy_policy_admits_only_epsilon_and_the_unit_column() {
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
        cases.push((dp(options), ACCEPTED.to_owned()));
    }
    for (sql, reply) in [
        (
            "SELECT WITH DIFFERENTIAL_PRIVACY COUNT(*) AS c FROM dp_v",
            ACCEPTED,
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
            ACCEPTED,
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
            ACCEPTED,
        ),
    ] {
        cases.push((sql.to_owned(), reply.to_owned()));
    }
    let cases: Vec<(String, &str)> = cases
        .iter()
        .map(|(sql, reply)| (sql.clone(), reply.as_str()))
        .collect();
    super::assert_outcomes_against(&a_catalog_with_a_privacy_policy_view(), &cases);
}

#[test]
fn a_policy_option_refusal_follows_resolution() {
    let dp = |rest: &str| format!("SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS({rest} FROM dp_v");
    super::assert_outcomes_against(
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
    );
}

#[test]
fn dp_option_refusals_follow_resolution_in_a_fixed_order() {
    super::assert_outcomes_against(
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
                ACCEPTED,
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1, delta = 1e-5, \
                 max_groups_contributed = CAST('3' AS INT64), privacy_unit_column = uid) \
                 COUNT(*) AS c FROM t",
                ACCEPTED,
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1, delta = 1e-5, \
                 max_groups_contributed = 1, privacy_unit_column = uid) COUNT(*) AS c FROM t",
                ACCEPTED,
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
    );
}

#[test]
fn dp_option_refusals_are_ordered_against_nesting_and_sampling() {
    super::assert_outcomes_against(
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
    );
}

#[test]
fn a_stored_body_defers_the_dp_literal_rule() {
    super::assert_outcomes_against(
        &a_catalog_with_a_privacy_policy_view(),
        &[
            (
                "CREATE VIEW v_probe AS SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = \
                 1+2, privacy_unit_column = uid) COUNT(*) AS c FROM t",
                ACCEPTED,
            ),
            (
                "CREATE VIEW v_probe AS SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1, \
                 delta = 1+2, privacy_unit_column = uid) COUNT(*) AS c FROM t",
                ACCEPTED,
            ),
            (
                "CREATE VIEW v_probe AS SELECT * FROM (SELECT WITH DIFFERENTIAL_PRIVACY \
                 OPTIONS(epsilon = 1+2, privacy_unit_column = uid) COUNT(*) AS c FROM t)",
                ACCEPTED,
            ),
            (
                "CREATE TABLE FUNCTION f_probe() AS SELECT WITH DIFFERENTIAL_PRIVACY \
                 OPTIONS(epsilon = 1+2, privacy_unit_column = uid) COUNT(*) AS c FROM t",
                ACCEPTED,
            ),
            (
                "CREATE FUNCTION sf_probe() AS ((SELECT WITH DIFFERENTIAL_PRIVACY \
                 OPTIONS(epsilon = 1+2, privacy_unit_column = uid) COUNT(*) FROM t))",
                ACCEPTED,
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
    );
}

#[test]
fn epsilon_delta_and_bound_are_checked_in_written_order() {
    super::assert_outcomes_against(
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
                ACCEPTED,
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1e-300, delta = 1e-5, \
                 privacy_unit_column = uid) COUNT(*) AS c FROM t",
                ACCEPTED,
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
                ACCEPTED,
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
                ACCEPTED,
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
                ACCEPTED,
            ),
            (
                "SELECT WITH DIFFERENTIAL_PRIVACY COUNT(*) AS c FROM dp_v",
                ACCEPTED,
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
                ACCEPTED,
            ),
            (
                "CREATE VIEW v_probe AS SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(delta = 1e-5, \
                 privacy_unit_column = uid) COUNT(*) AS c FROM t",
                ACCEPTED,
            ),
            (
                "CREATE VIEW v_probe AS SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = \
                 CAST('nan' AS FLOAT64), delta = 1e-5, privacy_unit_column = uid) COUNT(*) AS c \
                 FROM t",
                ACCEPTED,
            ),
            (
                "CREATE VIEW v_probe AS SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1, \
                 delta = 1e-5, max_groups_contributed = 82001, privacy_unit_column = uid) \
                 COUNT(*) AS c FROM t",
                ACCEPTED,
            ),
            (
                "CREATE TABLE FUNCTION f_probe() AS SELECT WITH DIFFERENTIAL_PRIVACY \
                 OPTIONS(epsilon = 0, delta = 1e-5, privacy_unit_column = uid) COUNT(*) AS c \
                 FROM t",
                ACCEPTED,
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
    );
}

#[test]
fn dp_option_list_refusals_follow_the_select_block() {
    super::assert_outcomes_against(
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
    );
}

#[test]
fn policy_then_value_refusals_precede_post_resolver_rules() {
    super::assert_outcomes_against(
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
    );
}

#[test]
fn an_unfoldable_cast_is_not_a_literal_privacy_option() {
    super::assert_outcomes_against(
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
    );
}

#[test]
fn a_nested_privacy_aggregate_is_plain_data_to_the_outer_clause() {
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
    super::assert_outcomes_against(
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
    );
}

#[test]
fn a_composite_grouping_refusal_names_the_group_by_clause() {
    super::assert_outcomes_against(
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
    );
}

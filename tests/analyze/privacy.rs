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

pub(crate) fn catalog_with_a_privacy_policy() -> SimpleCatalog {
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
    super::assert_outcomes_against(&catalog_with_a_privacy_policy(), &cases);
}

use super::{assert_call_shapes, call_shape, catalog};
use crate::{ACCEPTED_OUTRIGHT, assert_replies_against, message};
use bigquerysql::Error;

#[test]
fn the_statistical_aggregates_put_their_decimal_rows_first() {
    assert_call_shapes(&[
        (
            "SELECT CORR(f, f) FROM t",
            "corr(FLOAT64, FLOAT64) -> FLOAT64",
        ),
        (
            "SELECT COVAR_POP(n, n) FROM t",
            "covar_pop(NUMERIC, NUMERIC) -> FLOAT64",
        ),
        (
            "SELECT COVAR_SAMP(f, f) FROM t",
            "covar_samp(FLOAT64, FLOAT64) -> FLOAT64",
        ),
        (
            "SELECT STDDEV_POP(f) FROM t",
            "stddev_pop(FLOAT64) -> FLOAT64",
        ),
        ("SELECT VAR_POP(n) FROM t", "var_pop(NUMERIC) -> FLOAT64"),
        ("SELECT VAR_SAMP(i) FROM t", "var_samp(FLOAT64) -> FLOAT64"),
        ("SELECT STDDEV(f) FROM t", "stddev_samp(FLOAT64) -> FLOAT64"),
        ("SELECT VARIANCE(f) FROM t", "var_samp(FLOAT64) -> FLOAT64"),
    ]);
    assert_replies_against(
        &catalog(),
        &[
            (
                "SELECT CORR(flag, flag) FROM t",
                "No matching signature for aggregate function CORR\n  \
                 Argument types: BOOL, BOOL\n  \
                 Signature: CORR(NUMERIC, NUMERIC)\n    \
                 Argument 1: Unable to coerce type BOOL to expected type NUMERIC\n  \
                 Signature: CORR(BIGNUMERIC, BIGNUMERIC)\n    \
                 Argument 1: Unable to coerce type BOOL to expected type BIGNUMERIC\n  \
                 Signature: CORR(FLOAT64, FLOAT64)\n    \
                 Argument 1: Unable to coerce type BOOL to expected type FLOAT64",
            ),
            (
                "SELECT STDDEV(flag) FROM t",
                "No matching signature for aggregate function STDDEV\n  \
                 Argument types: BOOL\n  \
                 Signature: STDDEV(NUMERIC)\n    \
                 Argument 1: Unable to coerce type BOOL to expected type NUMERIC\n  \
                 Signature: STDDEV(BIGNUMERIC)\n    \
                 Argument 1: Unable to coerce type BOOL to expected type BIGNUMERIC\n  \
                 Signature: STDDEV(FLOAT64)\n    \
                 Argument 1: Unable to coerce type BOOL to expected type FLOAT64",
            ),
        ],
        message,
    );
}

#[test]
fn the_bitwise_aggregates_have_the_int64_row_alone() {
    for name in ["bit_and", "bit_or", "bit_xor"] {
        let upper = name.to_ascii_uppercase();
        assert_eq!(
            call_shape(&format!("SELECT {upper}(i) FROM t")),
            format!("{name}(INT64) -> INT64")
        );
        assert_replies_against(
            &catalog(),
            &[(
                format!("SELECT {upper}(b) FROM t"),
                format!(
                    "No matching signature for aggregate function {upper}\n  \
                     Argument types: BYTES\n  \
                     Signature: {upper}(INT64)\n    \
                     Argument 1: Unable to coerce type BYTES to expected type INT64"
                )
                .as_str(),
            )],
            message,
        );
    }
}

#[test]
fn min_and_max_refuse_an_unorderable_argument_in_either_call_mode() {
    assert_replies_against(
        &catalog(),
        &[
            (
                "SELECT MIN(s) FROM (SELECT STRUCT(1.0 AS a) AS s)",
                "MIN is not defined for arguments of type STRUCT<a DOUBLE>",
            ),
            (
                "SELECT MIN(s) FROM (SELECT STRUCT(1 AS `a b`) AS s)",
                "MIN is not defined for arguments of type STRUCT<`a b` INT64>",
            ),
            (
                "SELECT MIN(x) FROM (SELECT [1.5] AS x)",
                "MIN is not defined for arguments of type ARRAY<DOUBLE>",
            ),
            (
                "SELECT MAX(x) FROM (SELECT [1] AS x)",
                "MAX is not defined for arguments of type ARRAY<INT64>",
            ),
            (
                "SELECT MIN([])",
                "MIN is not defined for arguments of type empty array",
            ),
            (
                "SELECT MAX([]) OVER () FROM t",
                "MAX is not defined for arguments of type empty array",
            ),
        ],
        message,
    );
}

#[test]
fn percentile_disc_argument_must_support_ordering() {
    assert_replies_against(
        &catalog(),
        &[
            (
                "SELECT PERCENTILE_DISC([1], 1) OVER () FROM t",
                "ERROR: Argument 1 to PERCENTILE_DISC must support ordering; Type ARRAY<INT64> \
                 does not [at 1:24]",
            ),
            (
                "SELECT PERCENTILE_DISC(STRUCT(1 AS x), 1) OVER () FROM t",
                "ERROR: Argument 1 to PERCENTILE_DISC must support ordering; Type STRUCT<x \
                 INT64> does not [at 1:24]",
            ),
            (
                "SELECT PERCENTILE_DISC(j, 1) OVER () FROM t",
                "ERROR: Argument 1 to PERCENTILE_DISC must support ordering; Type JSON does \
                 not [at 1:24]",
            ),
            (
                "SELECT PERCENTILE_DISC([1], 2) OVER () FROM t",
                "ERROR: Argument 1 to PERCENTILE_DISC must support ordering; Type ARRAY<INT64> \
                 does not [at 1:24]",
            ),
            (
                "SELECT PERCENTILE_DISC(i, 2) OVER () FROM t",
                "ERROR: Argument 2 to PERCENTILE_DISC must be between 0 and 1 [at 1:27]",
            ),
        ],
        Error::upstream_string,
    );
    assert_call_shapes(&[
        (
            "SELECT PERCENTILE_DISC(i, 1) OVER () FROM t",
            "percentile_disc(INT64, FLOAT64) -> INT64",
        ),
        (
            "SELECT PERCENTILE_CONT(f, 1) OVER () FROM t",
            "percentile_cont(FLOAT64, FLOAT64) -> FLOAT64",
        ),
    ]);
}

#[test]
fn the_percentile_decimal_rows_constrain_all_or_last_not_any() {
    assert_call_shapes(&[
        (
            "SELECT PERCENTILE_CONT(n, 0.5) OVER () FROM t",
            "percentile_cont(FLOAT64, FLOAT64) -> FLOAT64",
        ),
        (
            "SELECT PERCENTILE_DISC(n, 0.5) OVER () FROM t",
            "percentile_disc(NUMERIC, FLOAT64) -> NUMERIC",
        ),
        (
            "SELECT PERCENTILE_CONT(n, CAST(1 AS NUMERIC)) OVER () FROM t",
            "percentile_cont(NUMERIC, NUMERIC) -> NUMERIC",
        ),
        (
            "SELECT PERCENTILE_DISC(s, CAST(1 AS NUMERIC)) OVER () FROM t",
            "percentile_disc(STRING, NUMERIC) -> STRING",
        ),
    ]);
}

#[test]
fn array_and_string_aggregate_signatures_are_exact() {
    assert_call_shapes(&[
        (
            "SELECT ARRAY_AGG(x) FROM UNNEST([1, 2]) x",
            "array_agg(INT64) -> ARRAY<INT64>",
        ),
        (
            "SELECT STRING_AGG(x) FROM UNNEST(['a']) x",
            "string_agg(STRING) -> STRING",
        ),
        (
            "SELECT STRING_AGG(x, '|') FROM UNNEST(['a']) x",
            "string_agg(STRING, STRING) -> STRING",
        ),
        (
            "SELECT ARRAY_CONCAT_AGG(x) FROM (SELECT [1] x UNION ALL SELECT [2])",
            "array_concat_agg(ARRAY<INT64>) -> ARRAY<INT64>",
        ),
    ]);
    assert_replies_against(
        &catalog(),
        &[
            (
                "SELECT ARRAY_AGG([x]) FROM UNNEST([1]) x",
                "The argument to ARRAY_AGG must not be an array type but was ARRAY<INT64>",
            ),
            (
                "SELECT STRING_AGG(x, x) FROM UNNEST(['a']) x",
                "Argument 2 to STRING_AGG must be a literal or query parameter",
            ),
        ],
        message,
    );
}

#[test]
fn hll_count_init_returns_bytes() {
    assert_call_shapes(&[(
        "SELECT HLL_COUNT.INIT(x) FROM UNNEST([1]) x",
        "hll_count.init(INT64) -> BYTES",
    )]);
}

#[test]
fn the_approx_family_result_types_follow_their_arguments() {
    assert_call_shapes(&[
        (
            "SELECT APPROX_QUANTILES(i, 2) FROM t",
            "approx_quantiles(INT64, INT64) -> ARRAY<INT64>",
        ),
        (
            "SELECT APPROX_QUANTILES(NULL, 2) FROM t",
            "approx_quantiles(INT64, INT64) -> ARRAY<INT64>",
        ),
        (
            "SELECT APPROX_TOP_COUNT(s, 2) FROM t",
            "approx_top_count(STRING, INT64) -> ARRAY<STRUCT<value STRING, count INT64>>",
        ),
        (
            "SELECT APPROX_TOP_SUM(s, i, 2) FROM t",
            "approx_top_sum(STRING, INT64, INT64) -> ARRAY<STRUCT<value STRING, sum INT64>>",
        ),
        (
            "SELECT APPROX_TOP_SUM(s, f, 2) FROM t",
            "approx_top_sum(STRING, FLOAT64, INT64) -> ARRAY<STRUCT<value STRING, sum FLOAT64>>",
        ),
        (
            "SELECT APPROX_TOP_SUM(s, n, 2) FROM t",
            "approx_top_sum(STRING, NUMERIC, INT64) -> ARRAY<STRUCT<value STRING, sum NUMERIC>>",
        ),
    ]);
    assert_replies_against(
        &catalog(),
        &[(
            "SELECT APPROX_TOP_SUM(i, s, 1) FROM t",
            "No matching signature for aggregate function APPROX_TOP_SUM\n  \
             Argument types: INT64, STRING, INT64\n  \
             Signature: APPROX_TOP_SUM(T1, INT64, INT64)\n    \
             Argument 2: Unable to coerce type STRING to expected type INT64\n  \
             Signature: APPROX_TOP_SUM(T1, FLOAT64, INT64)\n    \
             Argument 2: Unable to coerce type STRING to expected type FLOAT64\n  \
             Signature: APPROX_TOP_SUM(T1, NUMERIC, INT64)\n    \
             Argument 2: Unable to coerce type STRING to expected type NUMERIC\n  \
             Signature: APPROX_TOP_SUM(T1, BIGNUMERIC, INT64)\n    \
             Argument 2: Unable to coerce type STRING to expected type BIGNUMERIC",
        )],
        message,
    );
}

#[test]
fn the_approx_family_gates_its_count_argument() {
    // Signature inference refuses an array of arrays ahead of the ordering constraint, and the
    // runtime cap of 100000 quantiles is no analysis check.
    assert_replies_against(
        &catalog(),
        &[
            (
                "SELECT APPROX_QUANTILES(i, 0) FROM t",
                "ERROR: Argument 2 to APPROX_QUANTILES must be at least 1 [at 1:28]",
            ),
            (
                "SELECT APPROX_QUANTILES(i, i) FROM t",
                "ERROR: Argument 2 to APPROX_QUANTILES must be a literal or query parameter \
                 [at 1:28]",
            ),
            (
                "SELECT APPROX_QUANTILES(i, NULL) FROM t",
                "ERROR: Argument 2 to APPROX_QUANTILES must be non-NULL [at 1:28]",
            ),
            (
                "SELECT APPROX_TOP_SUM(i, i, 0) FROM t",
                "ERROR: Argument 3 to APPROX_TOP_SUM must be at least 1 [at 1:29]",
            ),
            (
                "SELECT APPROX_QUANTILES(STRUCT(1 AS a), 2) FROM t",
                "ERROR: Argument 1 to APPROX_QUANTILES must support ordering; \
                 Type STRUCT<a INT64> does not [at 1:25]",
            ),
            (
                "SELECT APPROX_TOP_COUNT(j, 1) FROM t",
                "ERROR: Argument 1 to APPROX_TOP_COUNT must support grouping; Type JSON does \
                 not [at 1:25]",
            ),
            (
                "SELECT APPROX_QUANTILES([i], 2) FROM t",
                "ERROR: No matching signature for aggregate function APPROX_QUANTILES\n  \
                 Argument types: ARRAY<INT64>, INT64\n  \
                 Signature: APPROX_QUANTILES(T1, INT64)\n    \
                 <array<T1>> is inferred to be array of array, which is not supported [at 1:8]",
            ),
            (
                "SELECT APPROX_QUANTILES(i, 100001) FROM t",
                ACCEPTED_OUTRIGHT,
            ),
        ],
        Error::upstream_string,
    );
}

#[test]
fn max_by_and_min_by_take_any_value_and_an_orderable_key() {
    assert_call_shapes(&[
        (
            "SELECT MAX_BY(s, i) FROM t",
            "max_by(STRING, INT64) -> STRING",
        ),
        ("SELECT MAX_BY(j, i) FROM t", "max_by(JSON, INT64) -> JSON"),
        (
            "SELECT MIN_BY(s, i) FROM t",
            "min_by(STRING, INT64) -> STRING",
        ),
        (
            "SELECT MAX_BY(i, s) FROM t",
            "max_by(INT64, STRING) -> INT64",
        ),
        (
            "SELECT MAX_BY(i, NULL) FROM t",
            "max_by(INT64, INT64) -> INT64",
        ),
        (
            "SELECT MAX_BY(NULL, i) FROM t",
            "max_by(INT64, INT64) -> INT64",
        ),
    ]);
}

#[test]
fn max_by_and_min_by_reject_a_key_of_a_type_that_does_not_order() {
    assert_replies_against(
        &catalog(),
        &[
            (
                "SELECT MAX_BY(x, s) FROM UNNEST([STRUCT(1 AS x, STRUCT(1 AS a) AS s)])",
                "ERROR: Argument 2 to BIGQUERYGOOGLESQL:MAX_BY must support ordering; \
                 Type STRUCT<a INT64> does not [at 1:18]",
            ),
            (
                "SELECT MAX_BY(x, a) FROM UNNEST([STRUCT(1 AS x, [1] AS a)])",
                "ERROR: Argument 2 to BIGQUERYGOOGLESQL:MAX_BY must support ordering; \
                 Type ARRAY<INT64> does not [at 1:18]",
            ),
            (
                "SELECT MAX_BY(x, j) FROM UNNEST([STRUCT(1 AS x, JSON '1' AS j)])",
                "ERROR: Argument 2 to BIGQUERYGOOGLESQL:MAX_BY must support ordering; \
                 Type JSON does not [at 1:18]",
            ),
            (
                "SELECT MAX_BY(x, g) FROM UNNEST([STRUCT(1 AS x, ST_GEOGPOINT(0, 0) AS g)])",
                "ERROR: Argument 2 to BIGQUERYGOOGLESQL:MAX_BY must support ordering; \
                 Type GEOGRAPHY does not [at 1:18]",
            ),
            (
                "SELECT MAX_BY(DISTINCT x, s) FROM UNNEST([STRUCT(1 AS x, STRUCT(1 AS a) AS s)])",
                "ERROR: Argument 2 to BIGQUERYGOOGLESQL:MAX_BY must support ordering; \
                 Type STRUCT<a INT64> does not [at 1:27]",
            ),
        ],
        Error::upstream_string,
    );
}

#[test]
fn max_by_and_min_by_list_one_two_argument_signature() {
    assert_replies_against(
        &catalog(),
        &[
            (
                "SELECT MAX_BY(x) FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
                "ERROR: No matching signature for aggregate function BIGQUERYGOOGLESQL:MAX_BY\n  \
                 Argument types: INT64\n  Signature: MAX_BY(T1, T2)\n    \
                 Signature requires at least 2 arguments, found 1 argument [at 1:8]",
            ),
            (
                "SELECT MAX_BY(x, y, x) FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
                "ERROR: No matching signature for aggregate function BIGQUERYGOOGLESQL:MAX_BY\n  \
                 Argument types: INT64, INT64, INT64\n  Signature: MAX_BY(T1, T2)\n    \
                 Signature accepts at most 2 arguments, found 3 arguments [at 1:8]",
            ),
            (
                "SELECT MAX_BY() FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
                "ERROR: No matching signature for aggregate function BIGQUERYGOOGLESQL:MAX_BY \
                 with no arguments\n  Signature: MAX_BY(T1, T2)\n    \
                 Signature requires at least 2 arguments, found 0 arguments [at 1:8]",
            ),
            (
                "SELECT MAX_BY(value => x, y) FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
                "ERROR: No matching signature for aggregate function BIGQUERYGOOGLESQL:MAX_BY\n  \
                 Argument types: value => INT64, INT64\n  Signature: MAX_BY(T1, T2)\n    \
                 Named argument `value` does not exist in signature [at 1:8]",
            ),
            (
                "SELECT MAXBY(x, y) FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
                "ERROR: Function not found: MAXBY; Did you mean max_by? [at 1:8]",
            ),
        ],
        Error::upstream_string,
    );
}

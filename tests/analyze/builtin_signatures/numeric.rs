use super::{analyzed, assert_call_shapes, catalog};
use crate::{ACCEPTED_OUTRIGHT, assert_replies_against, assert_service_replies, message};
use bigquerysql::{AnalysisKind, Column, Error, SimpleCatalog, SimpleTable, Type};

#[test]
fn the_numeric_additions_keep_their_own_overload_sets() {
    assert_call_shapes(&[
        (
            "SELECT IEEE_DIVIDE(i, i) FROM t",
            "ieee_divide(FLOAT64, FLOAT64) -> FLOAT64",
        ),
        ("SELECT CBRT(i) FROM t", "cbrt(FLOAT64) -> FLOAT64"),
        ("SELECT CBRT(n) FROM t", "cbrt(NUMERIC) -> NUMERIC"),
        ("SELECT BIT_COUNT(i) FROM t", "bit_count(INT64) -> INT64"),
        ("SELECT BIT_COUNT(b) FROM t", "bit_count(BYTES) -> INT64"),
        ("SELECT CSCH(f) FROM t", "csch(FLOAT64) -> FLOAT64"),
        ("SELECT SECH(f) FROM t", "sech(FLOAT64) -> FLOAT64"),
        ("SELECT COTH(f) FROM t", "coth(FLOAT64) -> FLOAT64"),
    ]);
    assert_replies_against(
        &catalog(),
        &[
            (
                "SELECT IEEE_DIVIDE(flag, 1) FROM t",
                "No matching signature for function IEEE_DIVIDE\n  \
                 Argument types: BOOL, INT64\n  \
                 Signature: IEEE_DIVIDE(FLOAT64, FLOAT64)\n    \
                 Argument 1: Unable to coerce type BOOL to expected type FLOAT64",
            ),
            (
                "SELECT CBRT(flag) FROM t",
                "No matching signature for function CBRT\n  Argument types: BOOL\n  \
                 Signature: CBRT(FLOAT64)\n    \
                 Argument 1: Unable to coerce type BOOL to expected type FLOAT64\n  \
                 Signature: CBRT(NUMERIC)\n    \
                 Argument 1: Unable to coerce type BOOL to expected type NUMERIC\n  \
                 Signature: CBRT(BIGNUMERIC)\n    \
                 Argument 1: Unable to coerce type BOOL to expected type BIGNUMERIC",
            ),
            (
                "SELECT BIT_COUNT(flag) FROM t",
                "No matching signature for function BIT_COUNT\n  Argument types: BOOL\n  \
                 Signature: BIT_COUNT(INT64)\n    \
                 Argument 1: Unable to coerce type BOOL to expected type INT64\n  \
                 Signature: BIT_COUNT(BYTES)\n    \
                 Argument 1: Unable to coerce type BOOL to expected type BYTES",
            ),
        ],
        message,
    );
}

#[test]
fn greatest_and_least_take_one_templated_repeated_slot() {
    assert_call_shapes(&[
        (
            "SELECT GREATEST(i, i) FROM t",
            "greatest(INT64, INT64) -> INT64",
        ),
        (
            "SELECT LEAST(i, f) FROM t",
            "least(FLOAT64, FLOAT64) -> FLOAT64",
        ),
    ]);
    assert_replies_against(
        &catalog(),
        &[
            (
                "SELECT GREATEST([1], [2])",
                "GREATEST is not defined for arguments of type ARRAY<INT64>",
            ),
            (
                "SELECT LEAST(1, [])",
                "LEAST is not defined for arguments of type empty array",
            ),
        ],
        message,
    );
}

#[test]
fn round_takes_a_rounding_mode_only_as_a_string_literal() {
    assert_call_shapes(&[
        (
            "SELECT ROUND(NUMERIC '1.5', 0, 'ROUND_HALF_EVEN')",
            "round(NUMERIC, INT64, ROUNDING_MODE) -> NUMERIC",
        ),
        (
            "SELECT ROUND(BIGNUMERIC '1.5', 0, 'ROUND_HALF_AWAY_FROM_ZERO')",
            "round(BIGNUMERIC, INT64, ROUNDING_MODE) -> BIGNUMERIC",
        ),
    ]);
    // The mode folds to the number the proto declares for its name.
    for (sql, number) in [
        (
            "SELECT ROUND(NUMERIC '1.5', 0, 'ROUND_HALF_AWAY_FROM_ZERO')",
            1,
        ),
        ("SELECT ROUND(NUMERIC '1.5', 0, 'ROUND_HALF_EVEN')", 2),
    ] {
        let dump = analyzed(sql).debug_string();
        let folded = format!("Literal(Enum({number})) [ROUNDING_MODE]");
        assert!(dump.contains(&folded), "{sql}:\n{dump}");
    }
    let listing = |types: &str, numeric: &str, bignumeric: &str| {
        let too_many =
            |count: &str| format!("Signature accepts at most {count}, found 3 arguments");
        format!(
            "No matching signature for function ROUND\n  Argument types: {types}\n  \
             Signature: ROUND(FLOAT64)\n    {one}\n  Signature: ROUND(NUMERIC)\n    {one}\n  \
             Signature: ROUND(BIGNUMERIC)\n    {one}\n  Signature: ROUND(FLOAT64, INT64)\n    \
             {two}\n  Signature: ROUND(NUMERIC, INT64)\n    {two}\n  \
             Signature: ROUND(BIGNUMERIC, INT64)\n    {two}\n  \
             Signature: ROUND(NUMERIC, INT64, ROUNDING_MODE)\n    {numeric}\n  \
             Signature: ROUND(BIGNUMERIC, INT64, ROUNDING_MODE)\n    {bignumeric}",
            one = too_many("1 argument"),
            two = too_many("2 arguments"),
        )
    };
    let uncoercible = |ty: &str| {
        let reason =
            format!("Argument 3: Unable to coerce type {ty} to expected type ROUNDING_MODE");
        listing(&format!("NUMERIC, INT64, {ty}"), &reason, &reason)
    };
    assert_replies_against(
        &catalog(),
        &[
            ("SELECT ROUND(NUMERIC '1.5', 0, NULL)", ACCEPTED_OUTRIGHT),
            (
                "SELECT ROUND(NUMERIC '1.5', NULL, 'ROUND_HALF_EVEN')",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "SELECT SAFE.ROUND(NUMERIC '1.5', 0, 'ROUND_HALF_EVEN')",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "SELECT CAST('ROUND_HALF_EVEN' AS ROUNDING_MODE)",
                "Type not found: ROUNDING_MODE",
            ),
            (
                "SELECT ROUND(NUMERIC '1.5', 0, s) FROM t",
                &uncoercible("STRING"),
            ),
            (
                "SELECT ROUND(NUMERIC '1.5', 0, b'ROUND_HALF_EVEN')",
                &uncoercible("BYTES"),
            ),
            ("SELECT ROUND(NUMERIC '1.5', 0, 1)", &uncoercible("INT64")),
            (
                "SELECT ROUND(1.5, 0, 'ROUND_HALF_EVEN')",
                &listing(
                    "FLOAT64, INT64, STRING",
                    "At least one argument must have NUMERIC type",
                    "At least one argument must have BigNumeric type",
                ),
            ),
        ],
        message,
    );
    // An unknown mode is refused at the argument, suggesting only valid modes.
    assert_service_replies(&[
        (
            "SELECT ROUND(NUMERIC '1.5', 0, 'NOT_A_MODE')",
            r#"Could not cast literal "NOT_A_MODE" to type ROUNDING_MODE at [1:32]"#,
        ),
        (
            "SELECT ROUND(NUMERIC '1.5', 0, 'ROUNDING_MODE_UNSPECIFIED')",
            r#"Could not cast literal "ROUNDING_MODE_UNSPECIFIED" to type ROUNDING_MODE at [1:32]"#,
        ),
        (
            "SELECT ROUND(NUMERIC '1.5', 0, 'ROUND_HALF_EVE')",
            "Could not cast literal \"ROUND_HALF_EVE\" to type ROUNDING_MODE; Did you mean \
             'ROUND_HALF_EVEN'? at [1:32]",
        ),
        (
            "SELECT ROUND(NUMERIC '1.5', 0, 'round_half_even')",
            "Could not cast literal \"round_half_even\" to type ROUNDING_MODE; Did you mean \
             'ROUND_HALF_EVEN'? (Note: ENUM values are case sensitive) at [1:32]",
        ),
        (
            "SELECT SAFE.ROUND(NUMERIC '1.5', 0, 'NOT_A_MODE')",
            r#"Could not cast literal "NOT_A_MODE" to type ROUNDING_MODE at [1:37]"#,
        ),
        (
            "SELECT ROUND(NUMERIC '1.5', 0, 'ROUND_HALF_')",
            "Could not cast literal \"ROUND_HALF_\" to type ROUNDING_MODE; Did you mean \
             'ROUND_HALF_EVEN'? at [1:32]",
        ),
        (
            "SELECT ROUND(NUMERIC '1.5', 0, 'ROUND_HALF')",
            r#"Could not cast literal "ROUND_HALF" to type ROUNDING_MODE at [1:32]"#,
        ),
        (
            "SELECT ROUND(NUMERIC '1.5', 0, 'ROUND_HALF_AWAY')",
            "Could not cast literal \"ROUND_HALF_AWAY\" to type ROUNDING_MODE; Did you mean \
             'ROUND_HALF_EVEN'? at [1:32]",
        ),
        (
            "SELECT ROUND(NUMERIC '1.5', 0, 'ROUND_HALF_AWAY_FROM_ZERD')",
            "Could not cast literal \"ROUND_HALF_AWAY_FROM_ZERD\" to type ROUNDING_MODE; Did \
             you mean 'ROUND_HALF_AWAY_FROM_ZERO'? at [1:32]",
        ),
        (
            "SELECT ROUND(NUMERIC '1.5', 0, '')",
            r#"Could not cast literal "" to type ROUNDING_MODE at [1:32]"#,
        ),
    ]);
}

#[test]
fn mixed_sign_rows_are_listed_and_never_matched() {
    // UINT64 is outside BigQuery's type system, so every signature naming it is dropped before
    // matching, as googlesql-frontend does under PRODUCT_EXTERNAL.
    let catalog = SimpleCatalog::new().with_table(SimpleTable::new(
        "SimpleTypes",
        vec![
            Column::new("int64", Type::Int64),
            Column::new("uint64", Type::Uint64),
        ],
    ));
    assert_replies_against(
        &catalog,
        &[
            (
                "SELECT int64 = uint64 FROM SimpleTypes",
                "ERROR: No matching signature for operator = for argument types: INT64, UINT64\n  \
                 Signature: T1 = T1\n    \
                 Unable to find common supertype for templated argument <T1>\n      \
                 Input types for <T1>: {INT64, UINT64} [at 1:8]",
            ),
            (
                "SELECT int64 IS DISTINCT FROM uint64 FROM SimpleTypes",
                "ERROR: No matching signature for operator IS DISTINCT FROM\n  \
                 Argument types: INT64, UINT64\n  \
                 Signature: T1 IS DISTINCT FROM T1\n    \
                 Unable to find common supertype for templated argument <T1>\n      \
                 Input types for <T1>: {INT64, UINT64} [at 1:8]",
            ),
            (
                "SELECT int64 BETWEEN uint64 AND uint64 FROM SimpleTypes",
                "ERROR: No matching signature for operator BETWEEN\n  \
                 Argument types: INT64, UINT64, UINT64\n  \
                 Signature: (T1) BETWEEN (T1) AND (T1)\n    \
                 Unable to find common supertype for templated argument <T1>\n      \
                 Input types for <T1>: {INT64, UINT64} [at 1:14]",
            ),
        ],
        Error::upstream_string,
    );
    for sql in [
        "SELECT int64 = uint64 FROM SimpleTypes",
        "SELECT int64 IN (uint64) FROM SimpleTypes",
        "SELECT CASE int64 WHEN uint64 THEN 1 ELSE 2 END FROM SimpleTypes",
        "SELECT NULLIF(int64, uint64) FROM SimpleTypes",
        "SELECT IFNULL(int64, uint64) FROM SimpleTypes",
        "SELECT COALESCE(int64, uint64) FROM SimpleTypes",
    ] {
        let error = crate::rejected_against(&catalog, sql);
        assert_eq!(
            error.analysis_kind(),
            Some(AnalysisKind::NoMatchingSignature),
            "for `{sql}`: {error:?}"
        );
    }
}

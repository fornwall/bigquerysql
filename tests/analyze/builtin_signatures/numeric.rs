use super::{analyzed, catalog};
use crate::{ACCEPTED, assert_outcomes_against};
use bigquerysql::ErrorKind;
use bigquerysql::{AnalysisKind, Column, SimpleCatalog, SimpleTable, Type};

#[test]
fn round_takes_a_rounding_mode_only_as_a_string_literal() {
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
             Signature: ROUND(BIGNUMERIC, INT64, ROUNDING_MODE)\n    {bignumeric} at [1:8]",
            one = too_many("1 argument"),
            two = too_many("2 arguments"),
        )
    };
    let uncoercible = |ty: &str| {
        let reason =
            format!("Argument 3: Unable to coerce type {ty} to expected type ROUNDING_MODE");
        listing(&format!("NUMERIC, INT64, {ty}"), &reason, &reason)
    };
    assert_outcomes_against(
        &catalog(),
        &[
            ("SELECT ROUND(NUMERIC '1.5', 0, NULL)", ACCEPTED),
            (
                "SELECT ROUND(NUMERIC '1.5', NULL, 'ROUND_HALF_EVEN')",
                ACCEPTED,
            ),
            (
                "SELECT SAFE.ROUND(NUMERIC '1.5', 0, 'ROUND_HALF_EVEN')",
                ACCEPTED,
            ),
            (
                "SELECT CAST('ROUND_HALF_EVEN' AS ROUNDING_MODE)",
                "Type not found: ROUNDING_MODE at [1:34]",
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
    );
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
    assert_outcomes_against(
        &catalog,
        &[
            (
                "SELECT int64 = uint64 FROM SimpleTypes",
                "No matching signature for operator = for argument types: INT64, UINT64\n  \
                 Signature: T1 = T1\n    \
                 Unable to find common supertype for templated argument <T1>\n      \
                 Input types for <T1>: {INT64, UINT64} at [1:8]",
            ),
            (
                "SELECT int64 IS DISTINCT FROM uint64 FROM SimpleTypes",
                "No matching signature for operator IS DISTINCT FROM\n  \
                 Argument types: INT64, UINT64\n  \
                 Signature: T1 IS DISTINCT FROM T1\n    \
                 Unable to find common supertype for templated argument <T1>\n      \
                 Input types for <T1>: {INT64, UINT64} at [1:8]",
            ),
            (
                "SELECT int64 BETWEEN uint64 AND uint64 FROM SimpleTypes",
                "No matching signature for operator BETWEEN\n  \
                 Argument types: INT64, UINT64, UINT64\n  \
                 Signature: (T1) BETWEEN (T1) AND (T1)\n    \
                 Unable to find common supertype for templated argument <T1>\n      \
                 Input types for <T1>: {INT64, UINT64} at [1:14]",
            ),
        ],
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
            error.kind(),
            ErrorKind::Analysis(AnalysisKind::NoMatchingSignature),
            "for `{sql}`: {error:?}"
        );
    }
}

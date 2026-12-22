use super::catalog;
use crate::{analyzed, tree};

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
        let folded = format!("Literal(Enum({number}), ROUNDING_MODE)");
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
    let error = |sql| tree(&catalog(), sql).unwrap_err().to_string();
    for sql in [
        "SELECT ROUND(NUMERIC '1.5', 0, NULL)",
        "SELECT ROUND(NUMERIC '1.5', NULL, 'ROUND_HALF_EVEN')",
        "SELECT SAFE.ROUND(NUMERIC '1.5', 0, 'ROUND_HALF_EVEN')",
    ] {
        analyzed(sql);
    }
    assert_eq!(
        error("SELECT CAST('ROUND_HALF_EVEN' AS ROUNDING_MODE)"),
        "Type not found: ROUNDING_MODE at [1:34]",
    );
    for (sql, ty) in [
        ("SELECT ROUND(NUMERIC '1.5', 0, s) FROM t", "STRING"),
        (
            "SELECT ROUND(NUMERIC '1.5', 0, b'ROUND_HALF_EVEN')",
            "BYTES",
        ),
        ("SELECT ROUND(NUMERIC '1.5', 0, 1)", "INT64"),
    ] {
        assert_eq!(error(sql), uncoercible(ty));
    }
    assert_eq!(
        error("SELECT ROUND(1.5, 0, 'ROUND_HALF_EVEN')"),
        listing(
            "FLOAT64, INT64, STRING",
            "At least one argument must have NUMERIC type",
            "At least one argument must have BigNumeric type",
        ),
    );
}

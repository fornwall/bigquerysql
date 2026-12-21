use super::{call_shape, catalog};
use crate::assert_outcomes_against;

#[test]
fn the_bitwise_aggregates_have_the_int64_row_alone() {
    for name in ["bit_and", "bit_or", "bit_xor"] {
        let upper = name.to_ascii_uppercase();
        assert_eq!(
            call_shape(&format!("SELECT {upper}(i) FROM t")),
            format!("{name}(INT64) -> INT64")
        );
        assert_outcomes_against(
            &catalog(),
            &[(
                format!("SELECT {upper}(b) FROM t"),
                format!(
                    "No matching signature for aggregate function {upper}\n  \
                     Argument types: BYTES\n  \
                     Signature: {upper}(INT64)\n    \
                     Argument 1: Unable to coerce type BYTES to expected type INT64 at [1:8]"
                )
                .as_str(),
            )],
        );
    }
}

use super::{assert_outcomes_against, catalog};

#[test]
fn a_refusal_behind_an_unevaluated_option_value_is_unsupported() {
    // BigQuery evaluates the table's option values first, then walks the columns last to first;
    // a value the catalog did not evaluate leaves every refusal behind it unknown.
    const UNEVALUATED: &str = "unsupported: a rejection that depends on an option value computed \
                               by an expression the catalog did not evaluate";
    assert_outcomes_against(
        &catalog(),
        &[
            (
                "CREATE TABLE sq_scratch.opt_probe_zz (a INT64 OPTIONS(kms_key_name = 'x'), \
                 b STRING OPTIONS(description = CONCAT('a', 'b')))",
                UNEVALUATED,
            ),
            (
                "CREATE TABLE sq_scratch.opt_probe_zz (a STRING OPTIONS(description = \
                 CONCAT('a', 'b')), b INT64 OPTIONS(kms_key_name = 'x'))",
                "Unsupported option 'kms_key_name' in OPTIONS for field b",
            ),
            (
                "CREATE TABLE sq_scratch.opt_probe_zz (a INT64 OPTIONS(kms_key_name = 'x')) \
                 OPTIONS(description = CONCAT('a', 'b'))",
                UNEVALUATED,
            ),
        ],
    );
}

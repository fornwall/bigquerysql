use super::{assert_outcomes_against, catalog};

pub(super) const RESERVED: &str = "Field names are not allowed to start with the \
    (case-insensitive) prefixes _PARTITION, _TABLE_, _FILE_, _ROW_TIMESTAMP, __ROOT__, \
    _COLIDENTIFIER, and __DREMEL_PK_MERGED_STRUCT_";

pub(super) const INVALID_TAIL: &str = "Fields must contain the allowed characters, and be at most \
    300 characters long. For allowed characters, please refer to \
    https://cloud.google.com/bigquery/docs/schemas#column_names";

pub(super) const CHANGE_HISTORY: &str = "Field names are not allowed to start with the \
    (case-insensitive) prefixes _CHANGE_TYPE, _CHANGE_TIMESTAMP, _ADJUSTED_CHANGE_TIMESTAMP and \
    _CHANGE_SEQUENCE_NUMBER";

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

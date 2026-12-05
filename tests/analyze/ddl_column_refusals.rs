//! BigQuery validates a CREATE TABLE's field tree in one reverse walk that names the last
//! offending field, whatever rule it breaks. Within one field the rules rank NOT NULL on an
//! ARRAY, the MAX type parameter, OPTIONS on an ARRAY element, column OPTIONS (names and values
//! in written order), then COLLATE; a field is judged before its own subfields.

use super::{
    assert_diverging_replies, assert_product_restrictions, assert_replies_against, assert_resolves,
    assert_service_replies, assert_upstream_replies, catalog, resolved,
};
use bigquerysql::Error;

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
fn the_max_type_parameter_is_refused_on_a_ddl_field() {
    // The `_partitiondate` row orders this rule ahead of the reserved field name rule.
    assert_service_replies(&[
        (
            "CREATE TABLE sq_scratch.tp5 (s STRING(MAX))",
            "Field 's' has unsupported type parameter MAX",
        ),
        (
            "CREATE TABLE sq_scratch.tp11 (s BYTES(MAX))",
            "Field 's' has unsupported type parameter MAX",
        ),
        (
            "CREATE TABLE sq_scratch.s15 (n BIGNUMERIC(MAX))",
            "Field 'n' has unsupported type parameter MAX",
        ),
        (
            "CREATE TABLE sq_scratch.s16 (n BIGNUMERIC(MAX, 5))",
            "Field 'n' has unsupported type parameter MAX",
        ),
        (
            "CREATE TABLE sq_scratch.q2 (a ARRAY<STRING(MAX)>)",
            "Field 'a' has unsupported type parameter MAX",
        ),
        (
            "CREATE TABLE sq_scratch.q1 (a STRUCT<x STRING(MAX)>)",
            "Field 'a.x' has unsupported type parameter MAX",
        ),
        (
            "CREATE TABLE sq_scratch.r4 (s STRING(MAX)) AS (SELECT 'a' AS s)",
            "Field 's' has unsupported type parameter MAX",
        ),
        (
            "CREATE TABLE sq_scratch.r1 (a STRING(MAX), b STRING(MAX))",
            "Field 'b' has unsupported type parameter MAX",
        ),
        (
            "CREATE TABLE sq_scratch.r9 (a STRUCT<x STRING(MAX), y STRING(MAX)>)",
            "Field 'a.y' has unsupported type parameter MAX",
        ),
        (
            "CREATE TABLE sq_scratch.r10 (s BYTES(MAX), t STRING(MAX))",
            "Field 't' has unsupported type parameter MAX",
        ),
        (
            "CREATE TABLE sq_scratch.r5 (s STRING(MAX), _partitiondate INT64)",
            "Field 's' has unsupported type parameter MAX",
        ),
        (
            "CREATE TABLE sq_scratch.r6 (s STRING(MAX) OPTIONS(nosuchopt = 1))",
            "Unknown option: nosuchopt at [1:51]",
        ),
    ]);
}

#[test]
fn the_last_offending_field_answers_whichever_rule_it_breaks() {
    assert_service_replies(&[
        (
            "CREATE TABLE sq_scratch.r2 (a STRING(MAX), b ARRAY<INT64> NOT NULL)",
            "NOT NULL cannot be applied to ARRAY field 'b'. NULL arrays are always stored as an \
             empty array.",
        ),
        (
            "CREATE TABLE sq_scratch.r3 (a ARRAY<INT64> NOT NULL, b STRING(MAX))",
            "Field 'b' has unsupported type parameter MAX",
        ),
        (
            "CREATE TABLE sq_scratch.s5 (a STRUCT<x ARRAY<INT64> NOT NULL, y STRING(MAX)>)",
            "Field 'a.y' has unsupported type parameter MAX",
        ),
        (
            "CREATE TABLE sq_scratch.s6 (a STRUCT<x STRING(MAX), y ARRAY<INT64> NOT NULL>)",
            "NOT NULL cannot be applied to ARRAY field 'a.y'. NULL arrays are always stored as \
             an empty array.",
        ),
        (
            "CREATE TABLE sq_scratch.s7 (a ARRAY<STRUCT<x STRING(MAX)>> NOT NULL)",
            "NOT NULL cannot be applied to ARRAY field 'a'. NULL arrays are always stored as an \
             empty array.",
        ),
        (
            "CREATE TABLE sq_scratch.rev_d4 (a STRING OPTIONS(friendly_name = 'x'), \
             b STRING(MAX))",
            "Field 'b' has unsupported type parameter MAX",
        ),
        (
            "CREATE TABLE sq_scratch.rev_d5 (a STRING(MAX), b STRING OPTIONS(friendly_name = 'x'))",
            "Unsupported option 'friendly_name' in OPTIONS for field b",
        ),
        (
            "CREATE TABLE sq_scratch.rev_c2 (s STRING(MAX), c STRING COLLATE 'binary')",
            "Collation 'binary' is unsupported.",
        ),
        (
            "CREATE TABLE sq_scratch.rev_d6 (a STRING COLLATE 'binary', b STRING(MAX))",
            "Field 'b' has unsupported type parameter MAX",
        ),
        (
            "CREATE TABLE sq_scratch.rev_d1 (a STRING OPTIONS(friendly_name = 'x'), \
             c STRING COLLATE 'binary')",
            "Collation 'binary' is unsupported.",
        ),
        (
            "CREATE TABLE sq_scratch.rev_d7 (c STRING COLLATE 'binary', \
             a STRING OPTIONS(friendly_name = 'x'))",
            "Unsupported option 'friendly_name' in OPTIONS for field a",
        ),
        (
            "CREATE TABLE sq_scratch.rev_d3 (a ARRAY<INT64> NOT NULL, \
             b STRING OPTIONS(friendly_name = 'x'))",
            "Unsupported option 'friendly_name' in OPTIONS for field b",
        ),
        (
            "CREATE TABLE sq_scratch.rev_g6 (a STRING OPTIONS(friendly_name = 'x'), \
             b ARRAY<INT64> NOT NULL)",
            "NOT NULL cannot be applied to ARRAY field 'b'. NULL arrays are always stored as an \
             empty array.",
        ),
        (
            "CREATE TABLE sq_scratch.rev_d2 (a ARRAY<INT64> NOT NULL, c STRING COLLATE 'binary')",
            "Collation 'binary' is unsupported.",
        ),
        (
            "CREATE TABLE sq_scratch.rev_g7 (a STRING COLLATE 'binary', b ARRAY<INT64> NOT NULL)",
            "NOT NULL cannot be applied to ARRAY field 'b'. NULL arrays are always stored as an \
             empty array.",
        ),
        (
            "CREATE TABLE sq_scratch.rev_g28 (a STRUCT<x STRING(MAX)>, b STRING COLLATE 'binary')",
            "Collation 'binary' is unsupported.",
        ),
    ]);
}

#[test]
fn one_field_ranks_not_null_then_max_then_options_then_collate() {
    // A repeated option name sits at the OPTIONS rank.
    assert_service_replies(&[
        (
            "CREATE TABLE sq_scratch.rev_g2 (a ARRAY<STRING(MAX)> NOT NULL)",
            "NOT NULL cannot be applied to ARRAY field 'a'. NULL arrays are always stored as an \
             empty array.",
        ),
        (
            "CREATE TABLE sq_scratch.rev_g4 (a ARRAY<INT64> NOT NULL OPTIONS(friendly_name = 'x'))",
            "NOT NULL cannot be applied to ARRAY field 'a'. NULL arrays are always stored as an \
             empty array.",
        ),
        (
            "CREATE TABLE sq_scratch.rev_g5 (a ARRAY<STRING COLLATE 'binary'> NOT NULL)",
            "NOT NULL cannot be applied to ARRAY field 'a'. NULL arrays are always stored as an \
             empty array.",
        ),
        (
            "CREATE TABLE sq_scratch.rev_g25 (a ARRAY<INT64> NOT NULL \
             OPTIONS(description = 'x', description = 'y'))",
            "NOT NULL cannot be applied to ARRAY field 'a'. NULL arrays are always stored as an \
             empty array.",
        ),
        (
            "CREATE TABLE sq_scratch.rev_c1 (s STRING(MAX) OPTIONS(friendly_name = 'x'))",
            "Field 's' has unsupported type parameter MAX",
        ),
        (
            "CREATE TABLE sq_scratch.rev_g8 (s STRING(MAX) \
             OPTIONS(description = 'x', description = 'y'))",
            "Field 's' has unsupported type parameter MAX",
        ),
        (
            "CREATE TABLE sq_scratch.rev_g1 (a STRING(MAX) COLLATE 'binary')",
            "Field 'a' has unsupported type parameter MAX",
        ),
        (
            "CREATE TABLE sq_scratch.rev_g3 (a STRING COLLATE 'binary' \
             OPTIONS(friendly_name = 'x'))",
            "Unsupported option 'friendly_name' in OPTIONS for field a",
        ),
        (
            "CREATE TABLE sq_scratch.rev_g24 (a STRING COLLATE 'binary' \
             OPTIONS(description = 'x', description = 'y'))",
            "'description' is specified more than once in OPTIONS for field a",
        ),
    ]);
}

#[test]
fn a_field_is_judged_before_its_subfields() {
    assert_service_replies(&[
        (
            "CREATE TABLE sq_scratch.rev_g19 (a STRUCT<x STRING(MAX)> \
             OPTIONS(friendly_name = 'x'))",
            "Unsupported option 'friendly_name' in OPTIONS for field a",
        ),
        (
            "CREATE TABLE sq_scratch.rev_g20 (a STRUCT<x STRING COLLATE 'binary'> \
             OPTIONS(friendly_name = 'x'))",
            "Unsupported option 'friendly_name' in OPTIONS for field a",
        ),
        (
            "CREATE TABLE sq_scratch.rev_g15 (a STRUCT<x STRING COLLATE 'binary', \
             y STRING(MAX)>)",
            "Field 'a.y' has unsupported type parameter MAX",
        ),
        (
            "CREATE TABLE sq_scratch.rev_g16 (a STRUCT<x STRING(MAX), \
             y STRING COLLATE 'binary'>)",
            "Collation 'binary' is unsupported.",
        ),
        (
            "CREATE TABLE sq_scratch.rev_g21 (a STRUCT<x STRING OPTIONS(friendly_name = 'x'), \
             y STRING(MAX)>)",
            "Field 'a.y' has unsupported type parameter MAX",
        ),
        (
            "CREATE TABLE sq_scratch.rev_g26 (a STRUCT<x STRING(MAX), \
             y STRING OPTIONS(friendly_name = 'x')>)",
            "Unsupported option 'friendly_name' in OPTIONS for field a.y",
        ),
    ]);
}

#[test]
fn a_default_collate_outranks_the_field_scan() {
    // A table's DEFAULT COLLATE answers after CLUSTER BY's and PARTITION BY's shapes and key
    // enforcement; a collation BigQuery supports leaves the scan to answer.
    assert_service_replies(&[
        (
            "CREATE TABLE sq_scratch.rev_g9 (a STRING(MAX)) DEFAULT COLLATE 'binary'",
            "Collation 'binary' is unsupported.",
        ),
        (
            "CREATE TABLE sq_scratch.rev_g10 (a STRING COLLATE 'en:ci') DEFAULT COLLATE 'binary'",
            "Collation 'binary' is unsupported.",
        ),
        (
            "CREATE TABLE sq_scratch.rev_g11 (a STRING OPTIONS(friendly_name = 'x')) \
             DEFAULT COLLATE 'binary'",
            "Collation 'binary' is unsupported.",
        ),
        (
            "CREATE TABLE sq_scratch.rev_g12 (a ARRAY<INT64> NOT NULL) DEFAULT COLLATE 'binary'",
            "Collation 'binary' is unsupported.",
        ),
        (
            "CREATE TABLE sq_scratch.rev_h4 (a INT64, b INT64) DEFAULT COLLATE 'binary' \
             CLUSTER BY a, a",
            "Collation 'binary' is unsupported.",
        ),
        (
            "CREATE TABLE sq_scratch.rev_h5 (`bad!name` STRING) DEFAULT COLLATE 'binary'",
            "Collation 'binary' is unsupported.",
        ),
        (
            "CREATE TABLE sq_scratch.rev_h6 (_partition_x STRING) DEFAULT COLLATE 'binary'",
            "Collation 'binary' is unsupported.",
        ),
        (
            "CREATE TABLE sq_scratch.rev_g27 (a STRING(MAX)) DEFAULT COLLATE 'und:ci'",
            "Field 'a' has unsupported type parameter MAX",
        ),
        (
            "CREATE TABLE sq_scratch.rev_h1 (a ARRAY<INT64>) DEFAULT COLLATE 'binary' CLUSTER BY a",
            "CLUSTER BY columns may only have simple types, but column a has type ARRAY<INT64>",
        ),
        (
            "CREATE TABLE sq_scratch.rev_h3 (a INT64, PRIMARY KEY(a) ENFORCED) \
             DEFAULT COLLATE 'binary'",
            "Enforcement of primary keys is not supported",
        ),
        (
            "CREATE TABLE sq_scratch.rev_h8 (a INT64, FOREIGN KEY(a) REFERENCES KeyValue (Key) \
             ENFORCED) DEFAULT COLLATE 'binary'",
            "Enforcement of foreign keys is not supported yet",
        ),
        (
            "CREATE TABLE sq_scratch.rev_h2 (a INT64) DEFAULT COLLATE 'binary' PARTITION BY a",
            "PARTITION BY expression must be _PARTITIONDATE, DATE(_PARTITIONTIME), \
             DATE(<timestamp_column>), DATE(<datetime_column>), \
             DATETIME_TRUNC(<datetime_column>, DAY/HOUR/MONTH/YEAR), a DATE column, \
             TIMESTAMP_TRUNC(<timestamp_column>, DAY/HOUR/MONTH/YEAR), \
             DATE_TRUNC(<date_column>, MONTH/YEAR), or RANGE_BUCKET(<int64_column>, \
             GENERATE_ARRAY(<int64_value>, <int64_value>[, <int64_value>]))",
        ),
    ]);
}

#[test]
fn table_options_and_cluster_by_shapes_precede_the_field_scan() {
    // They win from any column position, while an illegal field name answers after the scan.
    assert_service_replies(&[
        (
            "CREATE TABLE sq_scratch.rev_g14 (a STRING OPTIONS(friendly_name = 'x')) \
             OPTIONS(use_longest_match = true)",
            "Unsupported option 'use_longest_match' in table OPTIONS",
        ),
        (
            "CREATE TABLE sq_scratch.rev_g13 (a STRING OPTIONS(friendly_name = 'x')) \
             OPTIONS(require_partition_filter = true)",
            "require_partition_filter value in table OPTIONS is only supported for a CREATE \
             TABLE statement with a PARTITION BY clause",
        ),
        (
            "CREATE TABLE sq_scratch.rev_c3 (s STRING(MAX), a ARRAY<INT64>) CLUSTER BY a",
            "CLUSTER BY columns may only have simple types, but column a has type ARRAY<INT64>",
        ),
        (
            "CREATE TABLE sq_scratch.rev_c4 (s STRING(MAX), a INT64) CLUSTER BY a, a",
            "Field 's' has unsupported type parameter MAX",
        ),
        (
            "CREATE TABLE sq_scratch.rev_g17 (a STRING(MAX), `bad!name` STRING)",
            "Field 'a' has unsupported type parameter MAX",
        ),
        (
            "CREATE TABLE sq_scratch.rev_g18 (`bad!name` STRING, b STRING(MAX))",
            "Field 'b' has unsupported type parameter MAX",
        ),
        (
            "CREATE TABLE sq_scratch.rev_h10 (`bad!name` STRING, b STRING COLLATE 'binary')",
            "Collation 'binary' is unsupported.",
        ),
    ]);
}

#[test]
fn a_collate_call_in_a_ctas_body_answers_after_the_field_scan() {
    assert_service_replies(&[(
        "CREATE TABLE sq_scratch.zz_rev_i1 (a STRING(MAX), b STRING) \
         AS SELECT 'x' AS a, COLLATE('y','binary') AS b",
        "Field 'a' has unsupported type parameter MAX",
    )]);
}

#[test]
fn a_default_collate_trails_table_options_and_sampling() {
    // BigQuery answers a CREATE TABLE's DEFAULT COLLATE ahead of the table OPTIONS name check,
    // the partition-only options and the sampling method.
    const COLLATION: &str = "Collation 'binary' is unsupported.";
    assert_diverging_replies(&[
        (
            "CREATE TABLE sq_scratch.rev_g22 (a STRING) DEFAULT COLLATE 'binary' \
             OPTIONS(use_longest_match = true)",
            "Unsupported option 'use_longest_match' in table OPTIONS",
            COLLATION,
        ),
        (
            "CREATE TABLE sq_scratch.rev_g23 (a STRING) DEFAULT COLLATE 'binary' \
             OPTIONS(require_partition_filter = true)",
            "require_partition_filter value in table OPTIONS is only supported for a CREATE \
             TABLE statement with a PARTITION BY clause",
            COLLATION,
        ),
        (
            "CREATE TABLE sq_scratch.rev_h7 (a INT64) DEFAULT COLLATE 'binary' AS SELECT 1 AS a \
             FROM sq_scratch.gt_person TABLESAMPLE BERNOULLI (10 PERCENT)",
            "Unsupported sampling method BERNOULLI for TABLESAMPLE.",
            COLLATION,
        ),
        (
            "CREATE TABLE sq_scratch.rev_h9 (a STRING(MAX), b STRING) DEFAULT COLLATE 'binary' \
             OPTIONS(use_longest_match = true)",
            "Unsupported option 'use_longest_match' in table OPTIONS",
            COLLATION,
        ),
    ]);
    // At CREATE SCHEMA the OPTIONS name answers first.
    assert_service_replies(&[(
        "CREATE SCHEMA zz_w39_schema DEFAULT COLLATE 'binary' OPTIONS(use_longest_match = true)",
        "Unsupported option 'use_longest_match' in schema OPTIONS",
    )]);
}

#[test]
fn a_refusal_behind_an_unevaluated_option_value_is_unsupported() {
    // BigQuery evaluates the table's option values first, then walks the columns last to first;
    // a value the catalog did not evaluate leaves every refusal behind it unknown.
    const UNEVALUATED: &str = "unsupported: a refusal behind an option value computed by an \
                               expression the catalog did not evaluate";
    assert_replies_against(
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
        Error::bigquery_string,
    );
}

#[test]
fn a_bare_identifier_option_value_is_a_string_literal() {
    assert!(
        resolved("CREATE TABLE tt (x INT64 OPTIONS(description = abc))")
            .contains("description := Literal(String(\"abc\")) [STRING]")
    );
    assert_upstream_replies(&[
        (
            "CREATE TABLE tt (x INT64) OPTIONS (description = (abc))",
            "ERROR: Unrecognized name: abc [at 1:51]",
        ),
        (
            "CREATE TABLE tt (x INT64) OPTIONS (description = abc.def)",
            "ERROR: Unrecognized name: abc [at 1:50]",
        ),
    ]);
}

#[test]
fn field_names_and_array_nullability_are_refused_unpositioned() {
    assert_product_restrictions(&[
        (
            "CREATE TABLE t (a ARRAY<INT64> NOT NULL)",
            "NOT NULL cannot be applied to ARRAY field 'a'. NULL arrays are always stored as an \
             empty array.",
        ),
        (
            "CREATE TABLE t (s STRUCT<a ARRAY<INT64> NOT NULL>)",
            "NOT NULL cannot be applied to ARRAY field 's.a'. NULL arrays are always stored as \
             an empty array.",
        ),
        ("CREATE TABLE t (`a.b` INT64)", "Illegal field name: a.b"),
        (
            "CREATE VIEW v AS SELECT 1 AS `a.b`",
            "Illegal field name: a.b",
        ),
    ]);
    assert_product_restrictions(&[
        (
            "CREATE TABLE t (`_file_x` INT64)",
            format!("Invalid field name \"_file_x\". {RESERVED}"),
        ),
        (
            "CREATE TABLE t (s STRUCT<`_row_timestamp_x` INT64>)",
            format!("Invalid field name \"_row_timestamp_x\". {RESERVED}"),
        ),
        (
            "CREATE VIEW v AS SELECT 1 AS `_partitiontime`",
            format!("Invalid field name \"_partitiontime\". {RESERVED}"),
        ),
        (
            "CREATE VIEW v (`_table_x`) AS SELECT 1 AS a",
            format!("Invalid field name \"_table_x\". {RESERVED}"),
        ),
        (
            "CREATE VIEW v AS SELECT STRUCT(1 AS `_partitiontime`) AS s",
            format!("Invalid field name \"_partitiontime\". {RESERVED}"),
        ),
        (
            "SELECT 1 AS `a.b`",
            format!("Invalid field name \"a.b\". {INVALID_TAIL}"),
        ),
        (
            "SELECT 1 AS `a😀b`",
            format!("Invalid field name \"a😀b\". {INVALID_TAIL}"),
        ),
    ]);
    assert_resolves(&[
        "CREATE TABLE t (s STRUCT<a INT64> NOT NULL)",
        "CREATE TABLE t (a ARRAY<INT64 NOT NULL>)",
        "SELECT 1 AS `_partitiontime`",
        "SELECT 1 AS `áb`",
        "SELECT 1 AS `a‿b`",
        "SELECT 1 AS `a—b`",
        "SELECT STRUCT(1 AS `a.b`) AS s",
    ]);
}

#[test]
fn reserved_field_name_prefixes_are_refused() {
    let reserved = [
        "_PARTITION",
        "_TABLE_",
        "_FILE_",
        "_ROW_TIMESTAMP",
        "__ROOT__",
        "_COLIDENTIFIER",
        "__DREMEL_PK_MERGED_STRUCT_",
    ]
    .map(|prefix| (prefix, RESERVED));
    let change_history = [
        "_CHANGE_TYPE",
        "_CHANGE_TIMESTAMP",
        "_ADJUSTED_CHANGE_TIMESTAMP",
        "_CHANGE_SEQUENCE_NUMBER",
    ]
    .map(|prefix| (prefix, CHANGE_HISTORY));
    let cases: Vec<_> = reserved
        .iter()
        .chain(&change_history)
        .map(|(prefix, sentence)| {
            (
                format!("CREATE TABLE t (`{prefix}x` INT64)"),
                format!("Invalid field name \"{prefix}x\". {sentence}"),
            )
        })
        .collect();
    assert_product_restrictions(&cases);
}

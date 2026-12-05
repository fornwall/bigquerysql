use super::{assert_service_replies_with_evidence, err};

#[test]
fn bigquery_refuses_the_max_type_parameter_keyword_on_a_ddl_field() {
    for (sql, reply) in [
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
    ] {
        let error = err(sql);
        assert_eq!(error.upstream_string(), format!("ERROR: {reply}"), "{sql}");
        assert_eq!(
            error.position(),
            None,
            "an unpositioned sentence is BigQuery's own post-resolver validator, and every \
             reply above is the live service's for that exact statement (dry run 2026-08-01); \
             the `_partitiondate` row is what orders this rule ahead of `reserved_field_name`, \
             which would otherwise name that column"
        );
    }
}

#[test]
fn the_max_keyword_rule_and_the_array_not_null_rule_share_one_reverse_pass() {
    for (sql, reply) in [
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
    ] {
        assert_eq!(
            err(sql).upstream_string(),
            format!("ERROR: {reply}"),
            "the last offending field wins in every mixed pair the service was asked (dry run \
             2026-08-01), and a column is judged before its own subfields — one reverse \
             traversal deciding both rules, not two passes ordered against each other: {sql}"
        );
    }
    assert_eq!(
        err("CREATE TABLE sq_scratch.r6 (s STRING(MAX) OPTIONS(nosuchopt = 1))").upstream_string(),
        "ERROR: Unknown option: nosuchopt [at 1:51]",
        "so does an option the service does not know"
    );
}

const ONE_SCAN: &str = "product/post_resolver/column_walk.rs makes ONE reverse walk over the \
    DDL field tree and names the LAST offending field, whatever rule family that field's offence \
    belongs to: NOT NULL-on-ARRAY, the MAX type-parameter keyword, OPTIONS on an ARRAY's element, \
    a refused or repeated column OPTION or an option value that is refused, fails to evaluate or \
    names no rounding mode, an out-of-domain COLLATE. Within one field the families are totally \
    ordered NOT NULL > MAX > ARRAY-element OPTIONS > OPTIONS (names and values in written order) \
    > COLLATE, a field is judged before its own subfields, and a later subfield outranks an \
    earlier one whatever family either belongs to";

#[test]
fn one_scan_over_the_ddl_field_tree_names_the_last_offending_field() {
    for (sql, reply) in [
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
    ] {
        let error = err(sql);
        assert_eq!(error.bigquery_string(), reply, "{ONE_SCAN}. {sql}");
        assert_eq!(
            error.position(),
            None,
            "an unpositioned sentence is BigQuery's own post-resolver validator. {sql}"
        );
    }
}

#[test]
fn one_ddl_field_orders_not_null_then_max_then_options_then_collate() {
    assert_service_replies_with_evidence(
        &[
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
        ],
        &format!(
            "the six same-field pairings are a total order, and the repeated-name half of the \
             OPTIONS family sits at the OPTIONS rank rather than at one of its own. {ONE_SCAN}"
        ),
    );
}

#[test]
fn a_ddl_field_is_judged_before_its_subfields_and_a_later_subfield_wins() {
    assert_service_replies_with_evidence(
        &[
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
        ],
        &format!(
            "rev_g15/rev_g16 are the same two families swapped between two subfields of one \
             column and the service answers for the later subfield both times, so the scan \
             recurses into the field tree rather than deciding a top-level column whole. \
             {ONE_SCAN}"
        ),
    );
}

#[test]
fn a_ddl_tables_default_collate_outranks_the_whole_field_scan() {
    assert_service_replies_with_evidence(
        &[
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
        ],
        "the table's own DEFAULT COLLATE is decided before the field scan starts and after \
         CLUSTER BY's shapes, PARTITION BY's shapes and a key's enforcement (dry runs \
         2026-08-01, sq_scratch.rev_g9-g12, rev_g27, rev_h1-h6, rev_h8); a spec BigQuery has \
         leaves the scan to answer. The rev_h8 row swaps the referenced table for the one this \
         catalog has",
    );
}

#[test]
fn the_ddl_field_scan_is_reached_only_after_the_rules_outside_it() {
    assert_service_replies_with_evidence(
        &[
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
        ],
        "a table OPTIONS refusal and CLUSTER BY's shapes are decided before the field scan \
         and win from any column position, while an illegal field name is decided after it \
         and loses from every column position — so those rule families are NOT in the one \
         scan, however much they read like column rules (dry runs 2026-08-01, \
         sq_scratch.rev_g13, rev_g14, rev_g17, rev_g18, rev_h10)",
    );
}

#[test]
fn a_ddl_tables_default_collate_is_not_yet_ahead_of_the_table_wide_rules() {
    const NOT_THE_SERVICES: &str = "the table's own DEFAULT COLLATE beats two rules this \
        pass still decides first and one it decides much earlier: the table OPTIONS name check \
        inside constraint_and_option_lists, partition_only_table_options, and tablesample_method \
        over a CREATE TABLE AS SELECT body (dry runs 2026-08-01, sq_scratch.rev_g22, rev_g23, \
        rev_h7). Both verdicts are a rejection either way, so this is a wrong sentence and never \
        a wrong accept. These assertions are what will fail when someone writes that split";
    for (sql, port_answers, the_service_answers) in [
        (
            "CREATE TABLE sq_scratch.rev_g22 (a STRING) DEFAULT COLLATE 'binary' \
             OPTIONS(use_longest_match = true)",
            "Unsupported option 'use_longest_match' in table OPTIONS",
            "Collation 'binary' is unsupported.",
        ),
        (
            "CREATE TABLE sq_scratch.rev_g23 (a STRING) DEFAULT COLLATE 'binary' \
             OPTIONS(require_partition_filter = true)",
            "require_partition_filter value in table OPTIONS is only supported for a CREATE \
             TABLE statement with a PARTITION BY clause",
            "Collation 'binary' is unsupported.",
        ),
        (
            "CREATE TABLE sq_scratch.rev_h7 (a INT64) DEFAULT COLLATE 'binary' AS SELECT 1 AS a \
             FROM sq_scratch.gt_person TABLESAMPLE BERNOULLI (10 PERCENT)",
            "Unsupported sampling method BERNOULLI for TABLESAMPLE.",
            "Collation 'binary' is unsupported.",
        ),
        (
            "CREATE TABLE sq_scratch.rev_h9 (a STRING(MAX), b STRING) DEFAULT COLLATE 'binary' \
             OPTIONS(use_longest_match = true)",
            "Unsupported option 'use_longest_match' in table OPTIONS",
            "Collation 'binary' is unsupported.",
        ),
    ] {
        let answered = err(sql).bigquery_string();
        assert_eq!(answered, port_answers, "{NOT_THE_SERVICES}. {sql}");
        assert_ne!(answered, the_service_answers, "{NOT_THE_SERVICES}. {sql}");
    }
    assert_eq!(
        err("CREATE SCHEMA zz_w39_schema DEFAULT COLLATE 'binary' \
             OPTIONS(use_longest_match = true)")
        .bigquery_string(),
        "Unsupported option 'use_longest_match' in schema OPTIONS",
        "{NOT_THE_SERVICES}. This is the asymmetry itself: the same two rules meet at CREATE \
         SCHEMA and the service answers the OPTIONS name there, where at CREATE TABLE it answers \
         the collation",
    );
}

#[test]
fn a_collate_call_in_a_ctas_body_is_not_one_of_the_ddl_field_scans_offences() {
    assert_eq!(
        err(
            "CREATE TABLE sq_scratch.zz_rev_i1 (a STRING(MAX), b STRING) \
             AS SELECT 'x' AS a, COLLATE('y','binary') AS b"
        )
        .bigquery_string(),
        "Field 'a' has unsupported type parameter MAX",
        "collation_name_in_a_collate_call is decided after the whole field scan, so a COLLATE() \
         call in a CTAS body loses to an offence on any column, here an earlier one",
    );
}

#[test]
fn a_computed_option_value_ahead_of_a_refusal_is_unported_without_a_ddl_option_evaluator() {
    assert_eq!(
        err(
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64 OPTIONS(kms_key_name = 'x'), b STRING \
             OPTIONS(description = CONCAT('a', 'b')))"
        )
        .to_string(),
        "unsupported: a refusal behind an option value computed by an expression the catalog \
         did not evaluate",
        "dry runs 2026-10-21 against bigquerytest-503519 walk the columns last to first and \
         evaluate b's description before they reach a's option name: with CAST(1/0 AS STRING) \
         they answer `division by zero: 1 / 0; failed to evaluate 'description' in OPTIONS for \
         field b`, as option-constant-expression.yml records; a catalog without a DDL option \
         evaluator leaves the value unknown, so the refusal behind it is unported",
    );
    assert_eq!(
        err(
            "CREATE TABLE sq_scratch.opt_probe_zz (a STRING OPTIONS(description = CONCAT('a', \
             'b')), b INT64 OPTIONS(kms_key_name = 'x'))"
        )
        .bigquery_string(),
        "Unsupported option 'kms_key_name' in OPTIONS for field b",
        "the walk reaches b's option name before a's value, so no unknown value stands ahead of \
         the refusal",
    );
    assert_eq!(
        err(
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64 OPTIONS(kms_key_name = 'x')) \
             OPTIONS(description = CONCAT('a', 'b'))"
        )
        .to_string(),
        "unsupported: a refusal behind an option value computed by an expression the catalog \
         did not evaluate",
        "dry runs 2026-10-21 against bigquerytest-503519 evaluate the table's option values \
         before the column walk: `OPTIONS(description = CAST(1/0 AS STRING))` there answers its \
         division by zero ahead of every column, as option-constant-expression.yml records",
    );
}

use super::reply;
use super::udf_stub::StubFunction;
use super::{
    ACCEPTED_OUTRIGHT, assert_replies_against, assert_service_replies,
    assert_service_replies_with_evidence,
};
use bigquerysql::{SimpleCatalog, Type, UserDefinedFunctionSignature};

#[test]
fn table_option_constant_expressions_use_bigquerys_post_resolver_refusals() {
    assert_service_replies(&[
        (
            "CREATE TABLE opt_rand (a INT64) OPTIONS(expiration_timestamp = \
             TIMESTAMP_SECONDS(CAST(RAND() * 1000000000 AS INT64)))",
            "Found unsupported function call 'RAND'; failed to evaluate 'expiration_timestamp' \
             in table OPTIONS",
        ),
        (
            "ALTER TABLE t SET OPTIONS(expiration_timestamp = \
             TIMESTAMP_SECONDS(CAST(RAND() * 1000000000 AS INT64)))",
            "Found unsupported function call 'RAND'; failed to set 'expiration_timestamp' in \
             OPTIONS()",
        ),
        (
            "CREATE TABLE opt_error (a INT64) OPTIONS(expiration_timestamp = ERROR('boom'))",
            "Found unsupported function call 'ERROR'; failed to evaluate 'expiration_timestamp' \
             in table OPTIONS",
        ),
        (
            "CREATE TABLE opt_uuid (a INT64) OPTIONS(description = GENERATE_UUID())",
            "Found unsupported function call 'GENERATE_UUID'; failed to evaluate 'description' \
             in table OPTIONS",
        ),
        (
            "CREATE TABLE opt_session_user (a INT64) OPTIONS(description = SESSION_USER())",
            "Found unsupported function call 'SESSION_USER'; failed to evaluate 'description' \
             in table OPTIONS",
        ),
        (
            "CREATE TABLE opt_geogpoint (a INT64) \
             OPTIONS(description = FORMAT('%t', ST_GEOGPOINT(1, 2)))",
            "Found unsupported function call 'ST_GEOGPOINT'; failed to evaluate 'description' \
             in table OPTIONS",
        ),
        (
            "CREATE TABLE opt_array (a INT64) OPTIONS(expiration_timestamp = \
             [CURRENT_TIMESTAMP()][OFFSET(0)])",
            "Found unsupported function call 'ARRAY[...]'; failed to evaluate \
             'expiration_timestamp' in table OPTIONS",
        ),
        (
            "CREATE TABLE opt_prand (d DATE) PARTITION BY d \
             OPTIONS(partition_expiration_days = RAND())",
            "Found unsupported function call 'RAND'; failed to evaluate \
             'partition_expiration_days' in table OPTIONS",
        ),
        (
            "CREATE TABLE opt_sub (d DATE) PARTITION BY d \
             OPTIONS(require_partition_filter = (SELECT TRUE))",
            "Expected constant expression but found unsupported statement or clause; failed to \
             evaluate 'require_partition_filter' in table OPTIONS",
        ),
    ]);
}

#[test]
fn outer_or_left_option_constant_expression_offence_wins_for_every_pair() {
    const RAND: &str = "Found unsupported function call 'RAND'; failed to evaluate \
                        'partition_expiration_days' in table OPTIONS";
    const ERROR: &str = "Found unsupported function call 'ERROR'; failed to evaluate \
                         'partition_expiration_days' in table OPTIONS";
    const ARRAY: &str = "Found unsupported function call 'ARRAY[...]'; failed to evaluate \
                         'partition_expiration_days' in table OPTIONS";
    const SUBQUERY: &str = "Expected constant expression but found unsupported statement or \
                            clause; failed to evaluate 'partition_expiration_days' in table \
                            OPTIONS";

    assert_service_replies(&[
        (
            "CREATE TABLE sq_scratch.opt_pair (d DATE) PARTITION BY d \
             OPTIONS(partition_expiration_days = IF(RAND() > 0, ERROR('boom'), 1.0))",
            RAND,
        ),
        (
            "CREATE TABLE sq_scratch.opt_pair (d DATE) PARTITION BY d \
             OPTIONS(partition_expiration_days = IF(TRUE, ERROR('boom'), RAND()))",
            ERROR,
        ),
        (
            "CREATE TABLE sq_scratch.opt_pair (d DATE) PARTITION BY d \
             OPTIONS(partition_expiration_days = IF(RAND() > 0, \
             [1.0][OFFSET(0)], 1.0))",
            RAND,
        ),
        (
            "CREATE TABLE sq_scratch.opt_pair (d DATE) PARTITION BY d \
             OPTIONS(partition_expiration_days = [RAND()][OFFSET(0)])",
            ARRAY,
        ),
        (
            "CREATE TABLE sq_scratch.opt_pair (d DATE) PARTITION BY d \
             OPTIONS(partition_expiration_days = IF(RAND() > 0, (SELECT 1.0), 1.0))",
            RAND,
        ),
        (
            "CREATE TABLE sq_scratch.opt_pair (d DATE) PARTITION BY d \
             OPTIONS(partition_expiration_days = (SELECT RAND()))",
            SUBQUERY,
        ),
        (
            "CREATE TABLE sq_scratch.opt_pair (d DATE) PARTITION BY d \
             OPTIONS(partition_expiration_days = ERROR(\
             [CAST(1 AS STRING)][OFFSET(0)]))",
            ERROR,
        ),
        (
            "CREATE TABLE sq_scratch.opt_pair (d DATE) PARTITION BY d \
             OPTIONS(partition_expiration_days = [ERROR('boom')][OFFSET(0)])",
            ARRAY,
        ),
        (
            "CREATE TABLE sq_scratch.opt_pair (d DATE) PARTITION BY d \
             OPTIONS(partition_expiration_days = ERROR((SELECT 'boom')))",
            ERROR,
        ),
        (
            "CREATE TABLE sq_scratch.opt_pair (d DATE) PARTITION BY d \
             OPTIONS(partition_expiration_days = (SELECT ERROR('boom')))",
            SUBQUERY,
        ),
        (
            "CREATE TABLE sq_scratch.opt_pair (d DATE) PARTITION BY d \
             OPTIONS(partition_expiration_days = [(SELECT 1.0)][OFFSET(0)])",
            ARRAY,
        ),
        (
            "CREATE TABLE sq_scratch.opt_pair (d DATE) PARTITION BY d \
             OPTIONS(partition_expiration_days = (SELECT [1.0][OFFSET(0)]))",
            SUBQUERY,
        ),
    ]);
}

#[test]
fn labels_offences_name_the_uncollapsed_constructor_with_an_evaluate_suffix() {
    const TABLE: &str = "Found unsupported function call 'ARRAY[...]'; failed to evaluate \
                         'labels' in table OPTIONS";
    #[rustfmt::skip]
    assert_service_replies(&[
        ("CREATE TABLE opt_labels (a INT64) OPTIONS(labels = [('k1', CONCAT('v', '1'))])", TABLE),
        ("CREATE TABLE opt_labels (a INT64) OPTIONS(labels = [('k1', (SELECT 'v'))])", TABLE),
        (
            "CREATE TABLE opt_labels (a INT64) OPTIONS(labels = \
             [[('k', 'v')][OFFSET(0)], ('k2', 'v2')])",
            TABLE,
        ),
        ("CREATE TABLE opt_labels (a INT64) OPTIONS(labels = [('k', STRUCT('v' AS s).s)])", TABLE),
        ("ALTER TABLE t SET OPTIONS(labels = [('k1', CONCAT('v', '1'))])", TABLE),
        (
            "ALTER TABLE t SET OPTIONS(labels = (SELECT [('k1', 'v1')]))",
            "Expected constant expression but found unsupported statement or clause; failed to \
             evaluate 'labels' in table OPTIONS",
        ),
        (
            "CREATE TABLE opt_labels (a INT64) OPTIONS(labels = IF(RAND() < 2, \
             [('k1', 'v1')], NULL))",
            "Found unsupported function call 'RAND'; failed to evaluate 'labels' in table OPTIONS",
        ),
        (
            "CREATE VIEW opt_labels_v OPTIONS(labels = [('k1', CONCAT('v', '1'))]) \
             AS SELECT 1 AS a",
            TABLE,
        ),
        ("ALTER VIEW t SET OPTIONS(labels = [('k1', CONCAT('v', '1'))])", TABLE),
        (
            "CREATE SCHEMA opt_labels_ds OPTIONS(labels = [('k1', CONCAT('v', '1'))])",
            "Found unsupported function call 'ARRAY[...]'; failed to evaluate 'labels' in schema \
             OPTIONS",
        ),
        (
            "ALTER SCHEMA opt_labels_ds SET OPTIONS(labels = [('k1', CONCAT('v', '1'))])",
            "Found unsupported function call 'ARRAY[...]'; failed to evaluate 'labels' in schema \
             OPTIONS",
        ),
        (
            "CREATE MATERIALIZED VIEW opt_labels_mv OPTIONS(labels = \
             [('k1', CONCAT('v', '1'))]) AS SELECT 1 AS a",
            "Found unsupported function call 'ARRAY[...]'; failed to evaluate 'labels' in \
             materialized view OPTIONS",
        ),
    ]);
}

#[test]
fn an_all_literal_array_constructor_collapses_out_of_the_offence_walk() {
    assert_service_replies(&[
        (
            "CREATE TABLE labels_ok (a INT64) OPTIONS(labels = [('k', 'v')])",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE TABLE labels_cast (a INT64) OPTIONS(labels = \
             [('k1', 'v1'), ('k2', CAST('v2' AS STRING))])",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE TABLE labels_acat (a INT64) OPTIONS(labels = \
             ARRAY_CONCAT([('k1', 'v1')], [('k2', 'v2')]))",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE TABLE labels_if (a INT64) OPTIONS(labels = IF(TRUE, [('k1', 'v1')], NULL))",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE TABLE opt_litarr (a INT64) OPTIONS(expiration_timestamp = \
             [TIMESTAMP '2030-01-01'][OFFSET(0)])",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE TABLE opt_castarr (a INT64) OPTIONS(expiration_timestamp = \
             [CAST(NULL AS TIMESTAMP)][OFFSET(0)])",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE TABLE opt_pexp_litarr (d DATE) PARTITION BY d \
             OPTIONS(partition_expiration_days = [3.0][OFFSET(0)])",
            ACCEPTED_OUTRIGHT,
        ),
    ]);
}

#[test]
fn ordinary_functions_are_allowed_in_option_constant_expressions() {
    assert_service_replies(&[
        (
            "CREATE TABLE expression_ok (a INT64) OPTIONS(expiration_timestamp = \
             IF(TRUE, CURRENT_TIMESTAMP(), NULL))",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE TABLE comparison_ok (d DATE) PARTITION BY d \
             OPTIONS(require_partition_filter = \
             CURRENT_DATE() < DATE '2030-01-01')",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE TABLE ifnull_ok (d DATE) PARTITION BY d \
             OPTIONS(require_partition_filter = IFNULL(TRUE, FALSE))",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE TABLE date_sub_ok (a INT64) OPTIONS(expiration_timestamp = \
             TIMESTAMP(DATE_SUB(DATE '2030-01-02', INTERVAL 1 DAY)))",
            ACCEPTED_OUTRIGHT,
        ),
    ]);
}

#[test]
fn every_measured_ddl_option_site_uses_the_same_function_disposition_walk() {
    assert_service_replies(&[
        (
            "CREATE SCHEMA opt_schema OPTIONS(description = GENERATE_UUID())",
            "Found unsupported function call 'GENERATE_UUID'; failed to evaluate 'description' \
             in schema OPTIONS",
        ),
        (
            "CREATE VIEW opt_view OPTIONS(description = GENERATE_UUID()) AS SELECT 1 AS a",
            "Found unsupported function call 'GENERATE_UUID'; failed to evaluate 'description' \
             in table OPTIONS",
        ),
        (
            "CREATE FUNCTION opt_function() RETURNS STRING \
             OPTIONS(description = GENERATE_UUID()) AS ('value')",
            "Found unsupported function call 'GENERATE_UUID'; failed to evaluate 'description' \
             in function OPTIONS",
        ),
        (
            "CREATE TABLE FUNCTION opt_table_function() RETURNS TABLE<a INT64> \
             OPTIONS(description = GENERATE_UUID()) AS SELECT 1 AS a",
            "Found unsupported function call 'GENERATE_UUID'; failed to evaluate 'description' \
             in table valued function OPTIONS",
        ),
        (
            "CREATE TABLE opt_column (a STRING OPTIONS(description = GENERATE_UUID()))",
            "Found unsupported function call 'GENERATE_UUID'; failed to evaluate 'description' \
             in OPTIONS for field a",
        ),
        (
            "CREATE TABLE opt_nested_column \
             (a STRUCT<b STRING OPTIONS(description = GENERATE_UUID())>)",
            "Found unsupported function call 'GENERATE_UUID'; failed to evaluate 'description' \
             in OPTIONS for field a.b",
        ),
        (
            "ALTER TABLE KeyValue ADD COLUMN b STRING \
             OPTIONS(description = GENERATE_UUID())",
            "Found unsupported function call 'GENERATE_UUID'; failed to evaluate 'description' \
             in OPTIONS for field b",
        ),
        (
            "ALTER TABLE KeyValue ALTER COLUMN Value \
             SET OPTIONS(description = GENERATE_UUID())",
            "Found unsupported function call 'GENERATE_UUID'; failed to evaluate 'description' \
             in ALTER COLUMN options",
        ),
        (
            "ALTER VIEW KeyValue ALTER COLUMN Key \
             SET OPTIONS(description = GENERATE_UUID())",
            "Found unsupported function call 'GENERATE_UUID'; failed to evaluate 'description' \
             in ALTER COLUMN options",
        ),
    ]);
}

#[test]
fn ordinary_functions_remain_accepted_at_every_measured_ddl_option_site() {
    assert_service_replies(&[
        (
            "CREATE SCHEMA opt_schema OPTIONS(description = IFNULL('a', 'b'))",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE VIEW opt_view OPTIONS(description = IFNULL('a', 'b')) AS SELECT 1 AS a",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE FUNCTION opt_function() RETURNS STRING \
             OPTIONS(description = IFNULL('a', 'b')) AS ('value')",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE TABLE FUNCTION opt_table_function() RETURNS TABLE<a INT64> \
             OPTIONS(description = IFNULL('a', 'b')) AS SELECT 1 AS a",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE TABLE opt_column \
             (a STRING OPTIONS(description = IFNULL('a', 'b')))",
            ACCEPTED_OUTRIGHT,
        ),
    ]);
}

#[test]
fn each_declared_option_owns_its_constant_evaluator_failure_suffix() {
    assert_service_replies(&[
        (
            "CREATE TABLE opt_file_format (a INT64) \
             OPTIONS(file_format = GENERATE_UUID())",
            "Found unsupported function call 'GENERATE_UUID'; failed to set 'file_format' in \
             OPTIONS()",
        ),
        (
            "ALTER TABLE KeyValue SET OPTIONS(kms_key_name = GENERATE_UUID())",
            "Found unsupported function call 'GENERATE_UUID'; failed to set 'kms_key_name' in \
             OPTIONS()",
        ),
        (
            "ALTER TABLE KeyValue \
             SET OPTIONS(require_partition_filter = GENERATE_UUID() = '')",
            "Found unsupported function call 'GENERATE_UUID'; failed to evaluate \
             'require_partition_filter' in table OPTIONS",
        ),
        (
            "ALTER TABLE KeyValue SET OPTIONS(description = GENERATE_UUID())",
            "Found unsupported function call 'GENERATE_UUID'; failed to evaluate 'description' \
             in table OPTIONS",
        ),
        (
            "ALTER VIEW KeyValue SET OPTIONS(description = GENERATE_UUID())",
            "Found unsupported function call 'GENERATE_UUID'; failed to evaluate 'description' \
             in table OPTIONS",
        ),
        (
            "ALTER SCHEMA opt_schema SET OPTIONS(description = GENERATE_UUID())",
            "Found unsupported function call 'GENERATE_UUID'; failed to evaluate 'description' \
             in schema OPTIONS",
        ),
        (
            "CREATE FUNCTION opt_js() RETURNS STRING LANGUAGE js \
             OPTIONS(library = [GENERATE_UUID()]) AS ''",
            "Found unsupported function call 'ARRAY[...]'; failed to set 'library' in OPTIONS()",
        ),
    ]);
}

#[test]
fn alter_schema_option_names_and_values_keep_their_measured_priority() {
    assert_service_replies(&[
        (
            "ALTER SCHEMA opt_schema SET OPTIONS(use_longest_match = (SELECT TRUE))",
            "Unsupported option 'use_longest_match' in schema OPTIONS",
        ),
        (
            "ALTER SCHEMA opt_schema SET OPTIONS(\
             description = 'literal', description = GENERATE_UUID())",
            "'description' is specified more than once in schema OPTIONS",
        ),
    ]);
}

#[test]
fn each_ddl_option_list_orders_names_duplicates_and_values_per_occurrence() {
    const TABLE_UUID: &str = "Found unsupported function call 'GENERATE_UUID'; failed to \
                              evaluate 'description' in table OPTIONS";
    const SCHEMA_UUID: &str = "Found unsupported function call 'GENERATE_UUID'; failed to \
                               evaluate 'description' in schema OPTIONS";
    const FIELD_UUID: &str = "Found unsupported function call 'GENERATE_UUID'; failed to \
                              evaluate 'description' in OPTIONS for field a";
    assert_service_replies(&[
        (
            "CREATE TABLE opt_dup (a INT64) OPTIONS(\
             description = GENERATE_UUID(), description = 'x')",
            TABLE_UUID,
        ),
        (
            "CREATE TABLE opt_dup (a INT64) OPTIONS(\
             description = 'x', description = GENERATE_UUID())",
            "'description' is specified more than once in table OPTIONS",
        ),
        (
            "CREATE SCHEMA opt_dup OPTIONS(\
             description = GENERATE_UUID(), description = 'x')",
            SCHEMA_UUID,
        ),
        (
            "CREATE SCHEMA opt_dup OPTIONS(\
             description = 'x', description = GENERATE_UUID())",
            "'description' is specified more than once in schema OPTIONS",
        ),
        (
            "CREATE VIEW opt_dup OPTIONS(\
             description = GENERATE_UUID(), description = 'x') AS SELECT 1 AS a",
            TABLE_UUID,
        ),
        (
            "CREATE VIEW opt_dup OPTIONS(\
             description = 'x', description = GENERATE_UUID()) AS SELECT 1 AS a",
            "'description' is specified more than once in table OPTIONS",
        ),
        (
            "CREATE TABLE opt_dup (a STRING OPTIONS(\
             description = GENERATE_UUID(), description = 'x'))",
            FIELD_UUID,
        ),
        (
            "CREATE TABLE opt_dup (a STRING OPTIONS(\
             description = 'x', description = GENERATE_UUID()))",
            "'description' is specified more than once in OPTIONS for field a",
        ),
        (
            "CREATE TABLE opt_dup (a STRUCT<b STRING OPTIONS(\
             description = 'x', description = GENERATE_UUID())>)",
            "'description' is specified more than once in OPTIONS for field a.b",
        ),
        (
            "CREATE VIEW opt_dup (a OPTIONS(\
             description = 'x', description = GENERATE_UUID())) AS SELECT 'x' AS a",
            "'description' is specified more than once in OPTIONS for field a",
        ),
    ]);
}

#[test]
fn refused_column_option_names_and_structural_annotations_keep_priority() {
    assert_service_replies(&[
        (
            "CREATE TABLE opt_field (a STRING OPTIONS(friendly_name = GENERATE_UUID()))",
            "Unsupported option 'friendly_name' in OPTIONS for field a",
        ),
        (
            "CREATE TABLE opt_field (a STRING \
             OPTIONS(labels = [('k', GENERATE_UUID())]))",
            "Unsupported option 'labels' in OPTIONS for field a",
        ),
        (
            "CREATE TABLE opt_field \
             (a STRING OPTIONS(asynchronous = GENERATE_UUID() = ''))",
            "Found unsupported function call 'GENERATE_UUID'; failed to evaluate 'asynchronous' \
             in OPTIONS for field a",
        ),
        (
            "CREATE TABLE opt_field \
             (a ARRAY<STRING OPTIONS(description = GENERATE_UUID())>)",
            "OPTIONS cannot be applied to the ARRAY element in field 'a'; please move it to after \
             ARRAY<>.",
        ),
        (
            "CREATE TABLE opt_field \
             (a ARRAY<STRUCT<b STRING OPTIONS(description = GENERATE_UUID())>>)",
            "Found unsupported function call 'GENERATE_UUID'; failed to evaluate 'description' \
             in OPTIONS for field a.b",
        ),
        (
            "CREATE TABLE opt_field \
             (a STRING(MAX) OPTIONS(description = GENERATE_UUID()))",
            "Field 'a' has unsupported type parameter MAX",
        ),
        (
            "CREATE TABLE opt_field \
             (a STRING COLLATE 'binary' OPTIONS(description = GENERATE_UUID()))",
            "Found unsupported function call 'GENERATE_UUID'; failed to evaluate 'description' \
             in OPTIONS for field a",
        ),
    ]);
}

#[test]
fn routine_option_names_duplicates_values_and_language_semantics_are_ordered() {
    const FUNCTION_UUID: &str = "Found unsupported function call 'GENERATE_UUID'; failed to \
                                 evaluate 'description' in function OPTIONS";
    const TVF_UUID: &str = "Found unsupported function call 'GENERATE_UUID'; failed to evaluate \
                            'description' in table valued function OPTIONS";
    assert_service_replies(&[
        (
            "CREATE FUNCTION opt_routine() RETURNS STRING OPTIONS(\
             description = GENERATE_UUID(), description = 'x') AS ('x')",
            FUNCTION_UUID,
        ),
        (
            "CREATE FUNCTION opt_routine() RETURNS STRING OPTIONS(\
             description = 'x', description = GENERATE_UUID()) AS ('x')",
            "'description' is specified more than once in function OPTIONS",
        ),
        (
            "CREATE TABLE FUNCTION opt_routine() OPTIONS(\
             description = GENERATE_UUID(), description = 'x') AS (SELECT 1 AS a)",
            TVF_UUID,
        ),
        (
            "CREATE TABLE FUNCTION opt_routine() OPTIONS(\
             description = 'x', description = GENERATE_UUID()) AS (SELECT 1 AS a)",
            "'description' is specified more than once in table valued function OPTIONS",
        ),
        (
            "CREATE FUNCTION sq_scratch.opt_review_unknown() RETURNS STRING \
             OPTIONS(foo = GENERATE_UUID()) AS ('x')",
            "Unknown option: foo at [1:72]",
        ),
        (
            "CREATE TABLE FUNCTION sq_scratch.opt_review_unknown_tvf() \
             OPTIONS(foo = GENERATE_UUID()) AS (SELECT 1 AS a)",
            "Unknown option: foo at [1:67]",
        ),
        (
            "CREATE TABLE FUNCTION opt_routine() \
             OPTIONS(library = GENERATE_UUID()) AS (SELECT 1 AS a)",
            "Unknown option: library at [1:45]",
        ),
        (
            "CREATE FUNCTION opt_routine() RETURNS STRING \
             OPTIONS(library = GENERATE_UUID()) AS ('x')",
            "Found unsupported function call 'GENERATE_UUID'; failed to evaluate 'library' in \
             function OPTIONS",
        ),
        (
            "CREATE FUNCTION opt_routine() RETURNS STRING LANGUAGE js \
             OPTIONS(library = GENERATE_UUID()) AS ''",
            "Found unsupported function call 'GENERATE_UUID'; failed to set 'library' in \
             OPTIONS()",
        ),
        (
            "CREATE FUNCTION opt_routine() RETURNS STRING \
             OPTIONS(library = ['gs://bucket/lib.js']) AS ('x')",
            "Invalid library option for language SQL",
        ),
        (
            "CREATE FUNCTION opt_routine() RETURNS STRING OPTIONS(library = 1) AS ('x')",
            "Expected STRING or ARRAY<STRING>; got INT64; failed to set 'library' in function \
             OPTIONS",
        ),
        (
            "CREATE FUNCTION opt_routine() RETURNS STRING LANGUAGE js \
             OPTIONS(library = 'gs://bucket/lib.js') AS ''",
            ACCEPTED_OUTRIGHT,
        ),
    ]);
}

#[test]
fn user_defined_calls_are_refused_by_outer_identity_regardless_of_volatility() {
    let udf = |name: &str, volatile| {
        StubFunction::new(
            [name],
            vec![UserDefinedFunctionSignature {
                arguments: Vec::new(),
                result_type: Type::String,
            }],
        )
        .volatile(volatile)
    };
    let catalog = SimpleCatalog::new()
        .with_function(udf("sq_option_deterministic", false))
        .with_function(udf("sq_option_volatile", true));

    let call = |function: &str| {
        format!("CREATE TABLE opt_udf (a INT64) OPTIONS(description = {function}())")
    };
    assert_replies_against(
        &catalog,
        &[
            (
                call("sq_option_deterministic"),
                "Found unsupported function call 'sq_option_deterministic'; failed to evaluate \
                 'description' in table OPTIONS",
            ),
            (
                call("sq_option_volatile"),
                "Found unsupported function call 'sq_option_volatile'; failed to evaluate \
                 'description' in table OPTIONS",
            ),
        ],
        "real BigQuery dry runs on 2026-08-28 refused deterministic and volatile UDFs by their \
         outer call identity",
        reply::service,
    );
}

#[test]
fn a_namespace_option_value_is_read_for_constness() {
    assert_service_replies(&[
        (
            "CREATE CONNECTION zz_bare_conn OPTIONS(connection_type = (SELECT 'X'))",
            "Expected constant expression but found unsupported statement or clause; failed to \
             evaluate 'connection_type' in Create Connection OPTIONS",
        ),
        (
            "CREATE CONNECTION `us.c` OPTIONS(description = (SELECT 'x'))",
            "Expected constant expression but found unsupported statement or clause; failed to \
             evaluate 'description' in Create Connection OPTIONS",
        ),
        (
            "CREATE EXTERNAL SCHEMA es OPTIONS(external_source = (SELECT 'x'))",
            "Expected constant expression but found unsupported statement or clause; failed to \
             evaluate 'external_source' in schema OPTIONS",
        ),
        (
            "UNDROP SCHEMA ds OPTIONS(location = (SELECT 'US'))",
            "Expected constant expression but found unsupported statement or clause; failed to \
             set 'location' in OPTIONS()",
        ),
    ]);
}

#[test]
fn the_option_evaluator_refuses_each_measured_call() {
    const BY_NAME: &[(&str, &str)] = &[
        ("AEAD.DECRYPT_BYTES(b'k', b'x', b'y')", "AEAD.DECRYPT_BYTES"),
        (
            "AEAD.DECRYPT_STRING(b'k', b'x', 'y')",
            "AEAD.DECRYPT_STRING",
        ),
        ("AEAD.ENCRYPT(b'k', 'p', 'a')", "AEAD.ENCRYPT"),
        (
            "AEAD.ENVELOPE_DECRYPT_BYTES('gcp-kms://projects/p/locations/us/keyRings/r/cryptoKeys/k', b'x', b'y', b'z')",
            "AEAD.ENVELOPE_DECRYPT_BYTES",
        ),
        (
            "AEAD.ENVELOPE_DECRYPT_STRING('gcp-kms://projects/p/locations/us/keyRings/r/cryptoKeys/k', b'x', b'y', 'z')",
            "AEAD.ENVELOPE_DECRYPT_STRING",
        ),
        (
            "AEAD.ENVELOPE_ENCRYPT('gcp-kms://projects/p/locations/us/keyRings/r/cryptoKeys/k', b'x', 'p', 'a')",
            "AEAD.ENVELOPE_ENCRYPT",
        ),
        (
            "AI.CLASSIFY('hi',['a','b'],examples=>NULL)",
            "BIGQUERYGOOGLESQL:AI.CLASSIFY",
        ),
        ("AI.COUNT_TOKENS('a')", "BIGQUERYGOOGLESQL:AI.COUNT_TOKENS"),
        (
            "AI.EMBED(JSON '1', endpoint => 'text-embedding-005')",
            "BIGQUERYGOOGLESQL:AI.EMBED",
        ),
        ("AI.GENERATE('a')", "BIGQUERYGOOGLESQL:AI.GENERATE"),
        (
            "AI.GENERATE_BOOL('a')",
            "BIGQUERYGOOGLESQL:AI.GENERATE_BOOL",
        ),
        (
            "AI.GENERATE_DOUBLE('a')",
            "BIGQUERYGOOGLESQL:AI.GENERATE_DOUBLE",
        ),
        ("AI.GENERATE_INT('a')", "BIGQUERYGOOGLESQL:AI.GENERATE_INT"),
        ("AI.IF('a')", "BIGQUERYGOOGLESQL:AI.IF"),
        ("AI.SCORE('a')", "BIGQUERYGOOGLESQL:AI.SCORE"),
        (
            "AI.SIMILARITY('a','b',model_params=>JSON '{}')",
            "BIGQUERYGOOGLESQL:AI.SIMILARITY",
        ),
        (
            "AI.TRANSLATE('hi','fr',model=>NULL)",
            "BIGQUERYGOOGLESQL:AI.TRANSLATE",
        ),
        ("ARRAY_INCLUDES_ALL([1], [1])", "ARRAY_INCLUDES_ALL"),
        ("ARRAY_INCLUDES_ANY([1], [1])", "ARRAY_INCLUDES_ANY"),
        ("BAG_OF_WORDS(NULL)", "BIGQUERYGOOGLESQL:BAG_OF_WORDS"),
        (
            "DETERMINISTIC_DECRYPT_BYTES(b'k', b'x', b'y')",
            "DETERMINISTIC_DECRYPT_BYTES",
        ),
        (
            "DETERMINISTIC_DECRYPT_STRING(b'k', b'x', 'y')",
            "DETERMINISTIC_DECRYPT_STRING",
        ),
        (
            "DETERMINISTIC_ENCRYPT(b'k', b'p', b'a')",
            "DETERMINISTIC_ENCRYPT",
        ),
        (
            "DLP_DETERMINISTIC_DECRYPT(DLP_KEY_CHAIN('gcp-kms://projects/p/locations/us/keyRings/r/cryptoKeys/k', b'x'), 'a', 'b')",
            "BIGQUERYGOOGLESQL:DLP_DETERMINISTIC_DECRYPT",
        ),
        (
            "DLP_DETERMINISTIC_ENCRYPT(DLP_KEY_CHAIN('gcp-kms://projects/p/locations/us/keyRings/r/cryptoKeys/k', b'x'), 'a', 'b')",
            "BIGQUERYGOOGLESQL:DLP_DETERMINISTIC_ENCRYPT",
        ),
        (
            "DLP_KEY_CHAIN('x', b'x')",
            "BIGQUERYGOOGLESQL:DLP_KEY_CHAIN",
        ),
        (
            "KEYS.ADD_KEY_FROM_RAW_BYTES(b'x', 'AES_CBC_PKCS', b'1234567890123456')",
            "KEYS.ADD_KEY_FROM_RAW_BYTES",
        ),
        (
            "KEYS.KEYSET_CHAIN('gcp-kms://projects/p/locations/us/keyRings/r/cryptoKeys/k', b'x')",
            "KEYS.KEYSET_CHAIN",
        ),
        ("KEYS.KEYSET_FROM_JSON('a')", "KEYS.KEYSET_FROM_JSON"),
        ("KEYS.KEYSET_LENGTH(b'k')", "KEYS.KEYSET_LENGTH"),
        ("KEYS.KEYSET_TO_JSON(b'k')", "KEYS.KEYSET_TO_JSON"),
        ("KEYS.NEW_KEYSET('AEAD_AES_GCM_256')", "KEYS.NEW_KEYSET"),
        (
            "KEYS.NEW_WRAPPED_KEYSET('gcp-kms://projects/p/locations/us/keyRings/r/cryptoKeys/k', 'AEAD_AES_GCM_256')",
            "KEYS.NEW_WRAPPED_KEYSET",
        ),
        (
            "KEYS.REWRAP_KEYSET('gcp-kms://projects/p/locations/us/keyRings/r/cryptoKeys/k', 'gcp-kms://projects/p/locations/us/keyRings/r/cryptoKeys/k2', b'x')",
            "KEYS.REWRAP_KEYSET",
        ),
        (
            "KEYS.ROTATE_KEYSET(b'x', 'AEAD_AES_GCM_256')",
            "KEYS.ROTATE_KEYSET",
        ),
        (
            "KEYS.ROTATE_WRAPPED_KEYSET('gcp-kms://projects/p/locations/us/keyRings/r/cryptoKeys/k', b'x', 'AEAD_AES_GCM_256')",
            "KEYS.ROTATE_WRAPPED_KEYSET",
        ),
        ("LPAD('a', 1)", "LPAD"),
        ("ML.BUCKETIZE(1, [0, 2])", "BIGQUERYGOOGLESQL:ML.BUCKETIZE"),
        (
            "ML.CONVERT_COLOR_SPACE(([1, 1, 3], NULL), 'HSV')",
            "BIGQUERYGOOGLESQL:ML.CONVERT_COLOR_SPACE",
        ),
        (
            "ML.CONVERT_IMAGE_TYPE(NULL)",
            "BIGQUERYGOOGLESQL:ML.CONVERT_IMAGE_TYPE",
        ),
        ("ML.DECODE_IMAGE(b'a')", "BIGQUERYGOOGLESQL:ML.DECODE_IMAGE"),
        (
            "ML.DISTANCE([STRUCT(1 AS k,2 AS v)],[STRUCT(1 AS k,2.0 AS v)])",
            "BIGQUERYGOOGLESQL:ML.DISTANCE",
        ),
        (
            "ML.FEATURE_CROSS(STRUCT('x' AS a_b,'y' AS a,'z' AS b))",
            "BIGQUERYGOOGLESQL:ML.FEATURE_CROSS",
        ),
        (
            "ML.HASH_BUCKETIZE('a',0)",
            "BIGQUERYGOOGLESQL:ML.HASH_BUCKETIZE",
        ),
        ("ML.LP_NORM([1])", "BIGQUERYGOOGLESQL:ML.LP_NORM"),
        ("ML.NGRAMS(NULL)", "BIGQUERYGOOGLESQL:ML.NGRAMS"),
        ("ML.NORMALIZER([1])", "BIGQUERYGOOGLESQL:ML.NORMALIZER"),
        (
            "ML.POLYNOMIAL_EXPAND(STRUCT(1 AS x))",
            "BIGQUERYGOOGLESQL:ML.POLYNOMIAL_EXPAND",
        ),
        (
            "ML.RESIZE_IMAGE(STRUCT([1,1,1] AS dimensions,[1] AS values),NULL,1,FALSE)",
            "BIGQUERYGOOGLESQL:ML.RESIZE_IMAGE",
        ),
        (
            "ML.TFDV_VALIDATE(JSON '{}', JSON '{}')",
            "BIGQUERYGOOGLESQL:ML.TFDV_VALIDATE",
        ),
        (
            "OBJ.FETCH_METADATA(NULL)",
            "BIGQUERYGOOGLESQL:OBJ.FETCH_METADATA",
        ),
        (
            "OBJ.GET_ACCESS_URL(NULL, 'r')",
            "BIGQUERYGOOGLESQL:OBJ.GET_ACCESS_URL",
        ),
        (
            "OBJ.GET_READ_URL(NULL)",
            "BIGQUERYGOOGLESQL:OBJ.GET_READ_URL",
        ),
        ("OBJ.MAKE_REF('a')", "BIGQUERYGOOGLESQL:OBJ.MAKE_REF"),
        ("REGEXP_REPLACE('a', 'a', 'a')", "REGEXP_REPLACE"),
        ("REPEAT('a', 1)", "REPEAT"),
        ("RPAD('a', 1)", "RPAD"),
        ("S2_CELLIDFROMPOINT(NULL)", "S2_CELLIDFROMPOINT"),
        ("S2_COVERINGCELLIDS(NULL)", "S2_COVERINGCELLIDS"),
        ("SEARCH(1, 'x')", "BIGQUERYGOOGLESQL:SEARCH"),
        ("ST_ANGLE(NULL, NULL, NULL)", "ST_ANGLE"),
        ("ST_AREA(NULL)", "ST_AREA"),
        ("ST_ASBINARY(NULL)", "ST_ASBINARY"),
        ("ST_ASGEOJSON(NULL)", "ST_ASGEOJSON"),
        ("ST_ASTEXT(NULL)", "ST_ASTEXT"),
        ("ST_AZIMUTH(NULL, NULL)", "ST_AZIMUTH"),
        ("ST_BOUNDARY(NULL)", "ST_BOUNDARY"),
        ("ST_BOUNDINGBOX(NULL)", "ST_BOUNDINGBOX"),
        (
            "ST_BUFFER(ST_GEOGPOINT(1,2), 100, num_seg_quarter_circle => 8)",
            "ST_BUFFER",
        ),
        (
            "ST_BUFFERWITHTOLERANCE(ST_GEOGPOINT(1,2), 100, 10, use_spheroid => FALSE)",
            "ST_BUFFERWITHTOLERANCE",
        ),
        ("ST_CENTROID(NULL)", "ST_CENTROID"),
        ("ST_CLOSESTPOINT(NULL, NULL)", "ST_CLOSESTPOINT"),
        ("ST_CONTAINS(NULL, NULL)", "ST_CONTAINS"),
        ("ST_CONVEXHULL(NULL)", "ST_CONVEXHULL"),
        ("ST_COVEREDBY(NULL, NULL)", "ST_COVEREDBY"),
        ("ST_COVERS(NULL, NULL)", "ST_COVERS"),
        ("ST_DIFFERENCE(NULL, NULL)", "ST_DIFFERENCE"),
        ("ST_DIMENSION(NULL)", "ST_DIMENSION"),
        ("ST_DISJOINT(NULL, NULL)", "ST_DISJOINT"),
        (
            "ST_DISTANCE(ST_GEOGPOINT(0,0), ST_GEOGPOINT(1,1))",
            "ST_DISTANCE",
        ),
        ("ST_DUMP(NULL)", "ST_DUMP"),
        ("ST_DWITHIN(NULL, NULL, 1.0)", "ST_DWITHIN"),
        ("ST_ENDPOINT(NULL)", "ST_ENDPOINT"),
        ("ST_EQUALS(NULL, NULL)", "ST_EQUALS"),
        ("ST_EXTERIORRING(NULL)", "ST_EXTERIORRING"),
        ("ST_GEOGFROM('a')", "ST_GEOGFROM"),
        ("ST_GEOGFROMGEOJSON('a')", "ST_GEOGFROMGEOJSON"),
        ("ST_GEOGFROMTEXT('a')", "ST_GEOGFROMTEXT"),
        ("ST_GEOGFROMWKB('a')", "ST_GEOGFROMWKB"),
        ("ST_GEOGPOINTFROMGEOHASH('a')", "ST_GEOGPOINTFROMGEOHASH"),
        ("ST_GEOHASH(NULL)", "ST_GEOHASH"),
        ("ST_GEOMETRYTYPE(NULL)", "ST_GEOMETRYTYPE"),
        ("ST_HAUSDORFFDISTANCE(NULL, NULL)", "ST_HAUSDORFFDISTANCE"),
        (
            "ST_HAUSDORFFDWITHIN(NULL, NULL, 1.0)",
            "ST_HAUSDORFFDWITHIN",
        ),
        ("ST_INTERIORRINGS(NULL)", "ST_INTERIORRINGS"),
        ("ST_INTERSECTION(NULL, NULL)", "ST_INTERSECTION"),
        ("ST_INTERSECTS(NULL, NULL)", "ST_INTERSECTS"),
        ("ST_INTERSECTSBOX(NULL, 0, 0, 1, 1)", "ST_INTERSECTSBOX"),
        ("ST_ISCLOSED(NULL)", "ST_ISCLOSED"),
        ("ST_ISCOLLECTION(NULL)", "ST_ISCOLLECTION"),
        ("ST_ISEMPTY(NULL)", "ST_ISEMPTY"),
        ("ST_ISRING(NULL)", "ST_ISRING"),
        ("ST_LENGTH(NULL)", "ST_LENGTH"),
        (
            "ST_LINEINTERPOLATEPOINT(NULL, 0.5)",
            "ST_LINEINTERPOLATEPOINT",
        ),
        ("ST_LINELOCATEPOINT(NULL, NULL)", "ST_LINELOCATEPOINT"),
        ("ST_LINESUBSTRING(NULL, 0.1, 0.5)", "ST_LINESUBSTRING"),
        ("ST_MAKELINE(NULL)", "ST_MAKELINE"),
        ("ST_MAKEPOLYGON(NULL)", "ST_MAKEPOLYGON"),
        ("ST_MAKEPOLYGONORIENTED(NULL)", "ST_MAKEPOLYGONORIENTED"),
        ("ST_MAXDISTANCE(NULL, NULL)", "ST_MAXDISTANCE"),
        ("ST_NPOINTS(NULL)", "ST_NPOINTS"),
        ("ST_NUMGEOMETRIES(NULL)", "ST_NUMGEOMETRIES"),
        ("ST_NUMPOINTS(NULL)", "ST_NUMPOINTS"),
        ("ST_PERIMETER(NULL)", "ST_PERIMETER"),
        ("ST_POINTN(NULL, 1)", "ST_POINTN"),
        (
            "ST_REGIONSTATS(ST_GEOGPOINT(0,0), 'x')",
            "BIGQUERYGOOGLESQL:ST_REGIONSTATS",
        ),
        ("ST_SIMPLIFY(NULL, 1.0)", "ST_SIMPLIFY"),
        ("ST_SNAPTOGRID(NULL, 1.0)", "ST_SNAPTOGRID"),
        ("ST_STARTPOINT(NULL)", "ST_STARTPOINT"),
        ("ST_TOUCHES(NULL, NULL)", "ST_TOUCHES"),
        ("ST_UNION(NULL)", "ST_UNION"),
        ("ST_WITHIN(NULL, NULL)", "ST_WITHIN"),
        ("ST_X(NULL)", "ST_X"),
        ("ST_Y(NULL)", "ST_Y"),
        ("TEXT_ANALYZE('a')", "BIGQUERYGOOGLESQL:TEXT_ANALYZE"),
    ];
    const AS_A_CLAUSE: &[&str] = &[
        "'a' LIKE ALL ('b')",
        "'a' LIKE ALL UNNEST(['b'])",
        "'a' LIKE ANY ('b')",
        "'a' LIKE ANY UNNEST(['b'])",
        "'a' NOT LIKE ALL ('b')",
        "'a' NOT LIKE ALL UNNEST(['b'])",
        "'a' NOT LIKE ANY ('b')",
        "'a' NOT LIKE ANY UNNEST(['b'])",
    ];
    const WHEN_COLLATED: &[(&str, &str)] = &[
        ("GREATEST(COLLATE('a', 'und:ci'), 'b')", "greatest"),
        ("LEAST(COLLATE('a', 'und:ci'), 'b')", "least"),
        ("NULLIF(COLLATE('a', 'und:ci'), 'b')", "nullif"),
        (
            "RANGE_BUCKET(COLLATE('a', 'und:ci'), ['b'])",
            "range_bucket",
        ),
    ];
    const WRITTEN_AS_AN_ALIAS: &[(&str, &str)] = &[
        ("CEILING(1)", "ceiling"),
        ("CHARACTER_LENGTH('a')", "character_length"),
        ("OCTET_LENGTH('a')", "octet_length"),
        ("POWER(1, 1)", "power"),
        ("SUBSTRING('a', 1)", "substring"),
        ("REGEXP_SUBSTR('a', 'a')", "regexp_substr"),
    ];
    const EVALUATED: &[&str] = &[
        "ARRAY_FIRST([1])",
        "ARRAY_SLICE([1], 1, 1)",
        "ARRAY_INCLUDES([1], 1)",
    ];
    const SUFFIX: &str = "; failed to evaluate 'description' in table OPTIONS";
    let sql = |expression: &str| {
        format!(
            "CREATE TABLE opt_call (c STRING) OPTIONS(description = IF(({expression}) IS NULL, \
             'a', 'b'))"
        )
    };
    let cases: Vec<(String, String)> = BY_NAME
        .iter()
        .map(|(expression, name)| {
            (
                sql(expression),
                format!("Found unsupported function call '{name}'{SUFFIX}"),
            )
        })
        .chain(AS_A_CLAUSE.iter().map(|expression| {
            (
                sql(expression),
                format!(
                    "Expected constant expression but found unsupported statement or clause{SUFFIX}"
                ),
            )
        }))
        .chain(WHEN_COLLATED.iter().map(|(expression, name)| {
            (
                sql(expression),
                format!("Collation is not supported for function: {name}{SUFFIX}"),
            )
        }))
        .chain(WRITTEN_AS_AN_ALIAS.iter().map(|(expression, alias)| {
            (
                sql(expression),
                format!("Unsupported built-in function: {alias}{SUFFIX}"),
            )
        }))
        .chain(
            EVALUATED
                .iter()
                .map(|expression| (sql(expression), ACCEPTED_OUTRIGHT.to_owned())),
        )
        .collect();
    let cases: Vec<(&String, &str)> = cases
        .iter()
        .map(|(sql, reply)| (sql, reply.as_str()))
        .collect();
    assert_service_replies_with_evidence(
        &cases,
        "dry runs 2026-10-21 against bigquerytest-503519 of `CREATE TABLE sq_scratch.zq_ovr_t \
         (c STRING) OPTIONS(description = IF((<call>) IS NULL, 'a', 'b'))`",
    );
}

#[test]
fn a_collated_call_is_refused_after_every_call_refused_by_name() {
    const COLLATED: &str = "GREATEST(COLLATE('a', 'und:ci'), 'b')";
    let sql = |value: String| {
        format!("CREATE TABLE opt_collated (c STRING) OPTIONS(description = {value})")
    };
    assert_service_replies_with_evidence(
        &[
            (
                sql(format!(
                    "IF({COLLATED} IS NULL, CAST(RAND() AS STRING), 'b')"
                )),
                "Found unsupported function call 'RAND'; failed to evaluate 'description' in \
                 table OPTIONS",
            ),
            (
                sql(format!("IF({COLLATED} IS NULL, (SELECT 'x'), 'b')")),
                "Expected constant expression but found unsupported statement or clause; failed \
                 to evaluate 'description' in table OPTIONS",
            ),
            (
                sql(format!(
                    "CONCAT(NULLIF(COLLATE('a', 'und:ci'), 'b'), {COLLATED})"
                )),
                "Collation is not supported for function: nullif; failed to evaluate \
                 'description' in table OPTIONS",
            ),
            (
                sql(format!("IF(FALSE, {COLLATED}, 'c')")),
                "Collation is not supported for function: greatest; failed to evaluate \
                 'description' in table OPTIONS",
            ),
            (
                sql("GREATEST(NULLIF(COLLATE('a', 'und:ci'), 'b'), 'c')".to_owned()),
                "Collation is not supported for function: nullif; failed to evaluate \
                 'description' in table OPTIONS",
            ),
            (
                sql("NULLIF(GREATEST(COLLATE('a', 'und:ci'), 'b'), 'c')".to_owned()),
                "Collation is not supported for function: greatest; failed to evaluate \
                 'description' in table OPTIONS",
            ),
            (
                sql(
                    "IF((RANGE_BUCKET('a', [COLLATE('a', 'und:ci')])) IS NULL, 'a', 'b')"
                        .to_owned(),
                ),
                "Found unsupported function call 'ARRAY[...]'; failed to evaluate 'description' \
                 in table OPTIONS",
            ),
        ],
        "dry runs 2026-10-21 against bigquerytest-503519 with sq_scratch.zq_ovr_t: a call \
         refused by name or a subquery anywhere in the value outranks a collated call, the \
         innermost collated call answers and then the leftmost, and an IF branch that is never \
         taken is still read",
    );
}

#[test]
fn no_query_rule_reaches_an_option_value() {
    const VALUES: &[&str] = &[
        "COLLATE('a', 'binary')",
        "IF(ARRAY_INCLUDES([1], 1), 'a', 'b')",
        "IF(STRUCT(1 AS a) IS DISTINCT FROM STRUCT(2 AS a), 'a', 'b')",
        "IF(ARRAY_IS_DISTINCT([1.0, 2.0]), 'a', 'b')",
        "IF(ARRAY_IS_DISTINCT([STRUCT(1 AS a)]), 'a', 'b')",
        "IF(SAFE.ASCII(b'a') = 97, 'a', 'b')",
        "IF(SAFE.JSON_VALUE('{\"a\":1}', '$.a') = '1', 'a', 'b')",
        "IF(COLLATE('a', 'und:ci') IS DISTINCT FROM 'b', 'a', 'b')",
    ];
    const SITES: &[&str] = &[
        "ALTER TABLE KeyValue ADD COLUMN zq_c STRING OPTIONS(description = VALUE)",
        "CREATE TABLE opt_value (c STRING OPTIONS(description = VALUE))",
        "CREATE TABLE opt_value (c STRING) OPTIONS(description = VALUE)",
        "ALTER TABLE KeyValue SET OPTIONS(description = VALUE)",
        "ALTER TABLE KeyValue ALTER COLUMN Key SET OPTIONS(description = VALUE)",
        "CREATE VIEW opt_view OPTIONS(description = VALUE) AS SELECT 1 AS x",
        "CREATE VIEW opt_view (x OPTIONS(description = VALUE)) AS SELECT 1 AS x",
        "CREATE MATERIALIZED VIEW opt_mv OPTIONS(description = VALUE) AS SELECT Key FROM KeyValue",
        "CREATE SCHEMA opt_schema OPTIONS(description = VALUE)",
        "ALTER SCHEMA opt_schema SET OPTIONS(description = VALUE)",
        "CREATE FUNCTION opt_function() AS (1) OPTIONS(description = VALUE)",
        "CREATE TABLE opt_value OPTIONS(description = VALUE) AS SELECT 1 AS x",
    ];
    let cases: Vec<(String, &str)> = SITES
        .iter()
        .flat_map(|site| {
            VALUES
                .iter()
                .map(move |value| (site.replace("VALUE", value), ACCEPTED_OUTRIGHT))
        })
        .collect();
    assert_service_replies_with_evidence(
        &cases,
        "dry runs 2026-10-21 against bigquerytest-503519, with sq_scratch.chf_base and its \
         column i for KeyValue and Key, sq_scratch for the altered schema and sq_scratch.zq_ovr_* \
         for each created object, accept every value at every site; a SELECT of each value is \
         refused with the query rule's sentence",
    );
}

#[test]
fn a_query_rule_still_answers_beside_an_option_value_it_skips() {
    assert_service_replies_with_evidence(
        &[
            (
                "CREATE TABLE opt_value OPTIONS(description = \
                 TO_HEX(KEYS.NEW_KEYSET('AEAD_AES_GCM_256'))) AS SELECT IF(ARRAY_INCLUDES([1], \
                 1), 'a', 'b') AS x",
                "Found unsupported function call 'KEYS.NEW_KEYSET'; failed to evaluate \
                 'description' in table OPTIONS",
            ),
            (
                "SELECT Key FROM KeyValue @{x = IF(ARRAY_INCLUDES([1], 1), 1, 2)}",
                "Unexpected identifier \"x\"",
            ),
            (
                "SELECT Key FROM KeyValue @{x = COLLATE('a', 'binary')}",
                "Unexpected identifier \"x\"",
            ),
            (
                "SELECT Key FROM KeyValue @{x = IF(STRUCT(1 AS a) IS DISTINCT FROM STRUCT(2 AS \
                 a), 1, 2)}",
                "Unexpected identifier \"x\"",
            ),
        ],
        "dry runs 2026-10-21 against bigquerytest-503519, with sq_scratch.zq_ovr_t for \
         opt_value and sq_scratch.chf_base for KeyValue",
    );
}

#[test]
fn an_added_columns_keyset_answers_in_written_order_against_a_rounding_mode() {
    const KEYSET: &str =
        "ADD COLUMN zq_c STRING OPTIONS(description = TO_HEX(KEYS.NEW_KEYSET('AEAD_AES_GCM_256')))";
    const KEYSET_REFUSED: &str = "Found unsupported function call 'KEYS.NEW_KEYSET'; failed to \
                                  evaluate 'description' in OPTIONS for field zq_c";
    const NOPE: &str = "ADD COLUMN zq_r NUMERIC OPTIONS(rounding_mode = 'NOPE')";
    const NOPE_REFUSED: &str =
        "'NOPE' is not a valid value; failed to set 'rounding_mode' in OPTIONS for field zq_r";
    const COMPUTED_NOPE: &str =
        "ADD COLUMN zq_r NUMERIC OPTIONS(rounding_mode = CONCAT('NO', 'PE'))";
    assert_service_replies_with_evidence(
        &[
            (
                format!("ALTER TABLE KeyValue {KEYSET}, {NOPE}"),
                KEYSET_REFUSED,
            ),
            (
                format!("ALTER TABLE KeyValue {NOPE}, {KEYSET}"),
                NOPE_REFUSED,
            ),
            (
                format!("ALTER TABLE KeyValue {KEYSET}, {COMPUTED_NOPE}"),
                KEYSET_REFUSED,
            ),
        ],
        "dry runs 2026-10-21 against bigquerytest-503519:sq_scratch.chf_base",
    );
}

#[test]
fn an_alias_spelling_is_refused_where_a_collated_call_is() {
    const COLLATED: &str = "GREATEST(COLLATE('a', 'und:ci'), 'b')";
    let sql =
        |value: &str| format!("CREATE TABLE opt_alias (c STRING) OPTIONS(description = {value})");
    let ceiling = "Unsupported built-in function: ceiling; failed to evaluate 'description' in \
                   table OPTIONS";
    let greatest = "Collation is not supported for function: greatest; failed to evaluate \
                    'description' in table OPTIONS";
    assert_service_replies_with_evidence(
        &[
            (
                sql("CONCAT(CAST(CEILING(1.5) AS STRING), CAST(RAND() AS STRING))"),
                "Found unsupported function call 'RAND'; failed to evaluate 'description' in \
                 table OPTIONS",
            ),
            (
                sql("IF(CEILING(1.5) = 2, (SELECT 'a'), 'b')"),
                "Expected constant expression but found unsupported statement or clause; failed \
                 to evaluate 'description' in table OPTIONS",
            ),
            (
                sql(&format!("CONCAT({COLLATED}, CAST(CEILING(1.5) AS STRING))")),
                greatest,
            ),
            (
                sql(&format!("CONCAT(CAST(CEILING(1.5) AS STRING), {COLLATED})")),
                ceiling,
            ),
            (sql("CAST(POWER(CEILING(1.5), 2) AS STRING)"), ceiling),
            (sql("IF(FALSE, CAST(CEILING(1.5) AS STRING), 'c')"), ceiling),
            (
                sql("GREATEST(SUBSTRING(COLLATE('a', 'und:ci'), 1), 'b')"),
                "Unsupported built-in function: substring; failed to evaluate 'description' in \
                 table OPTIONS",
            ),
            (
                sql("SUBSTRING(GREATEST(COLLATE('a', 'und:ci'), 'b'), 1)"),
                greatest,
            ),
            (sql("CAST(CEIL(1.5) AS STRING)"), ACCEPTED_OUTRIGHT),
        ],
        "dry runs 2026-10-21 against bigquerytest-503519 with sq_scratch.zq_ovr_t: an alias \
         spelling answers after every call refused by name or clause, innermost first and then \
         leftmost among alias spellings and collated calls alike, and the canonical spelling \
         is evaluated",
    );
}

#[test]
fn every_alter_column_option_is_read_for_constness() {
    let sql =
        |options: &str| format!("ALTER TABLE KeyValue ALTER COLUMN Key SET OPTIONS({options})");
    assert_service_replies_with_evidence(
        &[
            (
                sql("rounding_mode = IF(LPAD('a', 1) = 'a', 'ROUND_HALF_EVEN', 'ROUND_HALF_EVEN')"),
                "Found unsupported function call 'LPAD'; failed to evaluate 'rounding_mode' in \
                 ALTER COLUMN options",
            ),
            (
                sql("rounding_mode = CONCAT('ROUND_HALF_', 'EVEN'), description = LPAD('a', 3)"),
                "Found unsupported function call 'LPAD'; failed to evaluate 'description' in \
                 ALTER COLUMN options",
            ),
            (
                sql("description = LPAD('a', 3), rounding_mode = CAST(RAND() AS STRING)"),
                "Found unsupported function call 'LPAD'; failed to evaluate 'description' in \
                 ALTER COLUMN options",
            ),
            (
                sql("rounding_mode = IF(CEILING(1.5) = 2, 'ROUND_HALF_EVEN', 'ROUND_HALF_EVEN')"),
                "Unsupported built-in function: ceiling; failed to evaluate 'rounding_mode' in \
                 ALTER COLUMN options",
            ),
            (
                sql(
                    "rounding_mode = IF(ARRAY_INCLUDES([1], 1), 'ROUND_HALF_EVEN', \
                     'ROUND_HALF_EVEN')",
                ),
                ACCEPTED_OUTRIGHT,
            ),
        ],
        "dry runs 2026-10-21 against bigquerytest-503519:sq_scratch.chf_base, its column i \
         standing for Key",
    );
}

use super::time_travel::{BOOL, FLOAT64, INT64, NULL, NUMERIC};
use super::{
    ACCEPTED_OUTRIGHT, assert_diverging_replies, assert_messages, assert_resolves,
    assert_service_replies, err, resolved,
};
use bigquerysql::AnalysisKind;

const DATETIME: &str =
    "FOR SYSTEM_TIME AS OF must be of type TIMESTAMP but was of type DATETIME at [1:49]";
const CONSTANT: &str = "Expected constant expression but found unsupported statement or clause; \
    failed to evaluate 'FOR SYSTEM_TIME AS OF' expression for table 't'";

#[test]
fn create_table_like_adapts_a_query_to_the_source_schema() {
    assert!(resolved("CREATE TABLE d.t2 LIKE t AS SELECT 1, 'a'").contains("like_table: t"));
}

#[test]
fn like_clone_and_copy_refuse_the_clauses_they_cannot_carry() {
    assert_service_replies(&[
        (
            "CREATE TABLE d.t2 LIKE t CLONE t",
            "CLONE and LIKE cannot both be used for CREATE TABLE at [1:1]",
        ),
        (
            "CREATE TABLE d.t2 LIKE t COPY t",
            "COPY and LIKE cannot both be used for CREATE TABLE at [1:1]",
        ),
        (
            "CREATE TABLE d.t2 CLONE t COPY t",
            "COPY and CLONE cannot both be used for CREATE TABLE at [1:1]",
        ),
        (
            "CREATE TABLE d.t2 CLONE t AS SELECT 1",
            "CREATE TABLE CLONE cannot be used together with AS SELECT at [1:30]",
        ),
        (
            "CREATE TABLE d.t2 COPY t AS SELECT 1",
            "CREATE TABLE COPY cannot be used together with AS SELECT at [1:29]",
        ),
        (
            "CREATE TABLE d.t2 CLONE t PARTITION BY x",
            "CREATE TABLE CLONE cannot be used together with PARTITION BY at [1:27]",
        ),
        (
            "CREATE TABLE d.t2 COPY t PARTITION BY x",
            "CREATE TABLE COPY cannot be used together with PARTITION BY at [1:26]",
        ),
        (
            "CREATE TABLE d.t2 CLONE t CLUSTER BY x",
            "CREATE TABLE CLONE cannot be used together with CLUSTER BY at [1:27]",
        ),
        (
            "CREATE TABLE d.t2 COPY t CLUSTER BY x",
            "CREATE TABLE COPY cannot be used together with CLUSTER BY at [1:26]",
        ),
        (
            "CREATE TABLE d.t2 (a INT64) LIKE t",
            "Cannot have both column definition list and LIKE at [1:34]",
        ),
        (
            "CREATE TABLE d.t2 (a INT64) LIKE t AS SELECT 1",
            "Cannot have both column definition list and LIKE at [1:34]",
        ),
        (
            "CREATE TABLE d.t2 (a INT64) CLONE t",
            "CREATE TABLE CLONE cannot define column list at [1:19]",
        ),
        (
            "CREATE TABLE d.t2 (a INT64) COPY t",
            "CREATE TABLE COPY cannot define column list at [1:19]",
        ),
        (
            "CREATE TABLE d.t2 LIKE nosuch",
            "Table not found: nosuch at [1:24]",
        ),
        (
            "CREATE TABLE d.t2 CLONE nosuch",
            "Table not found: nosuch at [1:25]",
        ),
        (
            "CREATE TABLE d.t2 LIKE t AS SELECT 1",
            "The number of columns in the LIKE table does not match the number of columns \
             produced by the query at [1:24]",
        ),
        (
            "CREATE TABLE d.t2 LIKE t AS SELECT 'a' AS x, 'b' AS label",
            "t's column 'x' has type INT64 which cannot be coerced from query output type \
             STRING at [1:24]",
        ),
    ]);
}

#[test]
fn a_clone_where_clause_reads_the_source_columns() {
    assert_service_replies(&[
        (
            "CREATE TABLE d.t2 CLONE t WHERE nosuchcolumn = 1",
            "Unrecognized name: nosuchcolumn at [1:33]",
        ),
        (
            "CREATE TABLE d.t2 CLONE t WHERE x",
            "WHERE clause should return type BOOL, but returns INT64 at [1:33]",
        ),
    ]);
    assert_eq!(
        err("CREATE TABLE d.t2 CLONE t WHERE nosuchcolumn = 1").analysis_kind(),
        Some(AnalysisKind::NameNotFound)
    );
}

#[test]
fn a_partition_option_reads_the_partitioning_a_source_passes_on() {
    // A partition option is allowed exactly when the created table ends up partitioned, which a
    // LIKE, CLONE or COPY source decides; a written NULL unsets the option and is always allowed.
    assert_resolves(&[
        "CREATE TABLE d.t2 LIKE PartitionedTable OPTIONS(require_partition_filter=true)",
        "CREATE TABLE d.t2 CLONE PartitionedTable OPTIONS(require_partition_filter=true)",
        "CREATE TABLE d.t2 COPY PartitionedTable OPTIONS(partition_expiration_days=10)",
        "CREATE TABLE d.t2 LIKE t OPTIONS(require_partition_filter=NULL)",
        "CREATE TABLE d.t2 LIKE t OPTIONS(partition_expiration_days=NULL)",
        "CREATE TABLE d.t2 (a INT64) OPTIONS(require_partition_filter=NULL)",
        "CREATE TABLE d.t2 LIKE PartitionedTable OPTIONS(require_partition_filter=true) \
         AS SELECT DATE '2024-01-01' AS a",
    ]);
    const STATEMENT_SENTENCE: &str = "require_partition_filter value in table OPTIONS is only \
        supported for a CREATE TABLE statement with a PARTITION BY clause";
    // CLONE and COPY pass the analyzer and are refused at table creation, naming the source.
    assert_messages(&[
        (
            "CREATE TABLE d.t2 LIKE t OPTIONS(require_partition_filter=true)",
            STATEMENT_SENTENCE,
        ),
        (
            "CREATE TABLE d.t2 LIKE t OPTIONS(require_partition_filter=false)",
            STATEMENT_SENTENCE,
        ),
        (
            "CREATE TABLE d.t2 CLONE t OPTIONS(require_partition_filter=true)",
            "Cannot set the require_partition_filter option for table t, which is not \
             partitioned",
        ),
    ]);
}

#[test]
fn a_snapshot_resolves_in_an_empty_scope() {
    // The source table's columns are not in scope; the engine judges the value.
    assert_service_replies(&[
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF x",
            "Unrecognized name: x at [1:49]",
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF CURRENT_TIMESTAMP()",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE TABLE d.t2 COPY t FOR SYSTEM_TIME AS OF CURRENT_TIMESTAMP()",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF \
             TIMESTAMP_SUB(CURRENT_TIMESTAMP(), INTERVAL 1 HOUR)",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF '2026-01-01'",
            ACCEPTED_OUTRIGHT,
        ),
    ]);
}

#[test]
fn a_snapshot_must_be_constant_and_the_refusal_names_the_source() {
    assert_service_replies(&[
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF (SELECT CURRENT_TIMESTAMP())",
            CONSTANT,
        ),
        (
            "CREATE TABLE d.t2 COPY t FOR SYSTEM_TIME AS OF (SELECT CURRENT_TIMESTAMP())",
            CONSTANT,
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF TIMESTAMP_SECONDS((SELECT 1))",
            CONSTANT,
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF RAND()",
            "Found unsupported function call 'RAND'; failed to evaluate 'FOR SYSTEM_TIME AS \
                 OF' expression for table 't'",
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF GENERATE_UUID()",
            "Found unsupported function call 'GENERATE_UUID'; failed to evaluate 'FOR \
                 SYSTEM_TIME AS OF' expression for table 't'",
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF \
                 IF(TRUE,CURRENT_TIMESTAMP(),TIMESTAMP_SECONDS(CAST(RAND() AS INT64)))",
            "Found unsupported function call 'RAND'; failed to evaluate 'FOR SYSTEM_TIME AS \
                 OF' expression for table 't'",
        ),
    ]);
}

#[test]
fn a_snapshot_constness_refusal_outranks_the_statements_other_rules() {
    // Only a rejection raised inside the snapshot expression outranks it.
    assert_service_replies(&[
        (
            "CREATE TABLE d.t2 CLONE nosuch FOR SYSTEM_TIME AS OF (SELECT CURRENT_TIMESTAMP())",
            "Expected constant expression but found unsupported statement or clause; failed \
                 to evaluate 'FOR SYSTEM_TIME AS OF' expression for table 'nosuch'",
        ),
        (
            "CREATE TABLE d.t2 (x INT64) CLONE t FOR SYSTEM_TIME AS OF \
                 (SELECT CURRENT_TIMESTAMP())",
            CONSTANT,
        ),
        (
            "CREATE TABLE d.t2 LIKE t CLONE t FOR SYSTEM_TIME AS OF \
                 (SELECT CURRENT_TIMESTAMP())",
            CONSTANT,
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF (SELECT CURRENT_TIMESTAMP()) \
                 WHERE x = 1",
            CONSTANT,
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF (SELECT CURRENT_TIMESTAMP()) \
                 AS SELECT 1",
            CONSTANT,
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF (SELECT CURRENT_TIMESTAMP()) \
                 PARTITION BY x",
            CONSTANT,
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF (SELECT CURRENT_TIMESTAMP()) \
                 OPTIONS(zz_not_an_option=1)",
            CONSTANT,
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF (SELECT nosuchname)",
            "Unrecognized name: nosuchname at [1:57]",
        ),
    ]);
}

#[test]
fn a_snapshot_type_without_a_cast_to_timestamp_is_refused_unpositioned() {
    // Whether a cast to TIMESTAMP exists decides the sentence, not whether the expression is a
    // literal: a cast-less type answers the unpositioned cast sentence, DATETIME and STRING the
    // positioned type rule.
    const BYTES: &str = "'FOR SYSTEM_TIME AS OF' expression for table 't' cannot be evaluated to a \
        valid TIMESTAMP value: Unsupported cast from BYTES to TIMESTAMP";
    const TIME: &str = "'FOR SYSTEM_TIME AS OF' expression for table 't' cannot be evaluated to a \
        valid TIMESTAMP value: Unsupported cast from TIME to TIMESTAMP";
    const STRING: &str =
        "FOR SYSTEM_TIME AS OF must be of type TIMESTAMP but was of type STRING at [1:49]";
    assert_service_replies(&[
        ("CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF 1", INT64),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF IF(TRUE, 1, 2)",
            INT64,
        ),
        (
            "CREATE TABLE d.t2 COPY t FOR SYSTEM_TIME AS OF IF(TRUE, 1, 2)",
            INT64,
        ),
        ("CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF 1+1", INT64),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF 1.5",
            FLOAT64,
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF IF(TRUE, 1.5, 2.5)",
            FLOAT64,
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF NUMERIC '1'",
            NUMERIC,
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF \
                 IF(TRUE, NUMERIC '1', NUMERIC '2')",
            NUMERIC,
        ),
        ("CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF TRUE", BOOL),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF IF(TRUE, TRUE, FALSE)",
            BOOL,
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF b'x'",
            BYTES,
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF IF(TRUE, b'x', b'y')",
            BYTES,
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF TIME '12:00:00'",
            TIME,
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF CURRENT_TIME()",
            TIME,
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF BIGNUMERIC '1'",
            "'FOR SYSTEM_TIME AS OF' expression for table 't' cannot be evaluated to a valid \
                 TIMESTAMP value: Unsupported cast from BIGNUMERIC to TIMESTAMP",
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF INTERVAL 1 DAY",
            "'FOR SYSTEM_TIME AS OF' expression for table 't' cannot be evaluated to a valid \
                 TIMESTAMP value: Unsupported cast from INTERVAL to TIMESTAMP",
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF JSON '1'",
            "'FOR SYSTEM_TIME AS OF' expression for table 't' cannot be evaluated to a valid \
                 TIMESTAMP value: Unsupported cast from JSON to TIMESTAMP",
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF [1,2]",
            "'FOR SYSTEM_TIME AS OF' expression for table 't' cannot be evaluated to a valid \
                 TIMESTAMP value: Unsupported cast from ARRAY<INT64> to TIMESTAMP",
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF STRUCT(1 AS a)",
            "'FOR SYSTEM_TIME AS OF' expression for table 't' cannot be evaluated to a valid \
                 TIMESTAMP value: Unsupported cast from STRUCT<a INT64> to TIMESTAMP",
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF \
                 RANGE<DATE> '[2026-01-01, 2026-02-01)'",
            "'FOR SYSTEM_TIME AS OF' expression for table 't' cannot be evaluated to a valid \
                 TIMESTAMP value: Unsupported cast from RANGE<DATE> to TIMESTAMP",
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF CURRENT_DATETIME()",
            DATETIME,
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF \
                 IF(TRUE, CURRENT_DATETIME(), CURRENT_DATETIME())",
            DATETIME,
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF \
                 IF(TRUE, '2026-09-16', '2026-09-16')",
            STRING,
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF \
                 IF(TRUE, CURRENT_TIMESTAMP(), CURRENT_TIMESTAMP())",
            ACCEPTED_OUTRIGHT,
        ),
    ]);
}

#[test]
fn a_snapshots_missing_cast_outranks_the_statements_other_rules() {
    // Only the constness refusal and a rejection inside the snapshot expression outrank it.
    assert_service_replies(&[
        (
            "CREATE TABLE d.t2 CLONE nosuch FOR SYSTEM_TIME AS OF IF(TRUE, 1.5, 2.5)",
            "'FOR SYSTEM_TIME AS OF' expression for table 'nosuch' cannot be evaluated to a \
                 valid TIMESTAMP value: Unsupported cast from FLOAT64 to TIMESTAMP",
        ),
        (
            "CREATE TABLE d.t2 (x INT64) CLONE t FOR SYSTEM_TIME AS OF IF(TRUE, 1.5, 2.5)",
            FLOAT64,
        ),
        (
            "CREATE TABLE d.t2 LIKE t CLONE t FOR SYSTEM_TIME AS OF IF(TRUE, 1.5, 2.5)",
            FLOAT64,
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF IF(TRUE, 1.5, 2.5) WHERE x = 1",
            FLOAT64,
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF IF(TRUE, 1.5, 2.5) AS SELECT 1",
            FLOAT64,
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF IF(TRUE, 1.5, 2.5) \
                 OPTIONS(zz_not_an_option=1)",
            FLOAT64,
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF IF(TRUE, 1.5, RAND())",
            "Found unsupported function call 'RAND'; failed to evaluate 'FOR SYSTEM_TIME AS \
                 OF' expression for table 't'",
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF IF(TRUE, 1.5, nosuchname)",
            "Unrecognized name: nosuchname at [1:63]",
        ),
    ]);
}

#[test]
fn a_snapshot_with_a_cast_to_timestamp_must_be_a_string_literal() {
    // Refusing DATE statically answers the type sentence where BigQuery, which evaluates the
    // value first, answers an out-of-window value with its time-travel range sentence.
    const DATE: &str =
        "FOR SYSTEM_TIME AS OF must be of type TIMESTAMP but was of type DATE at [1:49]";
    assert_service_replies(&[
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF DATE '2026-09-16'",
            DATE,
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF CURRENT_DATE()",
            DATE,
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF \
                 IF(TRUE, CURRENT_DATE(), CURRENT_DATE())",
            DATE,
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF \
                 DATE_ADD(CURRENT_DATE(), INTERVAL -1 DAY)",
            DATE,
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF CAST('2026-09-16' AS DATE)",
            DATE,
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF DATETIME '2026-09-16'",
            DATETIME,
        ),
        (
            "CREATE TABLE d.t2 COPY t FOR SYSTEM_TIME AS OF DATETIME '2026-09-16'",
            "FOR SYSTEM_TIME AS OF must be of type TIMESTAMP but was of type DATETIME \
                 at [1:48]",
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF CONCAT('2026-', '09-15')",
            "FOR SYSTEM_TIME AS OF must be of type TIMESTAMP but was of type STRING \
                 at [1:49]",
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF '2026-09-16'",
            ACCEPTED_OUTRIGHT,
        ),
    ]);
}

#[test]
fn a_null_snapshot_is_refused_before_the_statements_other_rules() {
    // The NULL sentence outranks the cast rule and the TIMESTAMP acceptance.
    assert_service_replies(&[
        ("CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF NULL", NULL),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF CAST(NULL AS INT64)",
            NULL,
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF CAST(NULL AS STRING)",
            NULL,
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF CAST(NULL AS TIMESTAMP)",
            NULL,
        ),
        (
            "CREATE TABLE d.t2 CLONE nosuch FOR SYSTEM_TIME AS OF NULL",
            "'FOR SYSTEM_TIME AS OF' expression for table 'nosuch' is NULL.",
        ),
    ]);
}

#[test]
fn a_snapshots_positioned_type_rule_trails_the_statements_other_rules() {
    // Unlike the cast and NULL rules, the type rule is read at the source scan: it outranks only
    // the partition WHERE.
    assert_service_replies(&[
        (
            "CREATE TABLE d.t2 CLONE nosuch FOR SYSTEM_TIME AS OF CURRENT_DATETIME()",
            "Table not found: nosuch at [1:25]",
        ),
        (
            "CREATE TABLE d.t2 (x INT64) CLONE t FOR SYSTEM_TIME AS OF CURRENT_DATETIME()",
            "CREATE TABLE CLONE cannot define column list at [1:19]",
        ),
        (
            "CREATE TABLE d.t2 LIKE t CLONE t FOR SYSTEM_TIME AS OF CURRENT_DATETIME()",
            "CLONE and LIKE cannot both be used for CREATE TABLE at [1:1]",
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF CURRENT_DATETIME() \
                 OPTIONS(zz_not_an_option=1)",
            "Unknown option: zz_not_an_option at [1:76]",
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF CURRENT_DATETIME() AS SELECT 1",
            "CREATE TABLE CLONE cannot be used together with AS SELECT at [1:71]",
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF CURRENT_DATETIME() WHERE x = 1",
            DATETIME,
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF \
                 IF(RAND() > 0, CURRENT_DATETIME(), CURRENT_DATETIME())",
            "Found unsupported function call 'RAND'; failed to evaluate 'FOR SYSTEM_TIME AS \
                 OF' expression for table 't'",
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF \
                 IF(nosuchname, CURRENT_DATETIME(), CURRENT_DATETIME())",
            "Unrecognized name: nosuchname at [1:52]",
        ),
    ]);
}

#[test]
fn a_snapshot_left_unevaluated_answers_the_next_rule() {
    // BigQuery evaluates the snapshot before it reads its cast, NULL and type; evaluating is the
    // catalog's `read_table_snapshot`, which the fixture catalog does not answer. BigQuery's
    // evaluation failures also carry the `; failed to evaluate 'FOR SYSTEM_TIME AS OF'
    // expression for table ...` tail.
    assert_diverging_replies(&[
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF 1/0",
            FLOAT64,
            "division by zero: 1 / 0",
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF CAST('x' AS INT64)",
            INT64,
            "Bad int64 value: x",
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF CONCAT('bad','date')",
            "FOR SYSTEM_TIME AS OF must be of type TIMESTAMP but was of type STRING at [1:49]",
            "'FOR SYSTEM_TIME AS OF' expression for table 't' cannot be evaluated to a valid \
             TIMESTAMP value: Invalid timestamp: 'baddate'",
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF CAST('x' AS DATE)",
            "FOR SYSTEM_TIME AS OF must be of type TIMESTAMP but was of type DATE at [1:49]",
            "Invalid date: 'x'",
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF IF(TRUE, NULL, NULL)",
            INT64,
            NULL,
        ),
        (
            "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF CAST('x' AS TIMESTAMP)",
            ACCEPTED_OUTRIGHT,
            "Invalid timestamp: 'x'",
        ),
    ]);
}

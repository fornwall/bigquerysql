use super::time_travel::{BOOL, FLOAT64, INT64, NULL, NUMERIC};
use super::{
    ACCEPTED_OUTRIGHT, assert_service_replies, assert_service_replies_with_evidence, err, resolved,
};
use bigquerysql::AnalysisKind;

const DATETIME: &str =
    "FOR SYSTEM_TIME AS OF must be of type TIMESTAMP but was of type DATETIME at [1:49]";
const CONSTANT: &str = "Expected constant expression but found unsupported statement or clause; \
    failed to evaluate 'FOR SYSTEM_TIME AS OF' expression for table 't'";

#[test]
fn create_table_like_beside_a_query_adapts_the_query_to_the_source_schema() {
    assert!(
        resolved("CREATE TABLE d.t2 LIKE t AS SELECT 1, 'a'").contains("like_table: t"),
        "the LIKE columns are the declared ones and the query is adapted to them",
    );
}

#[test]
fn the_gates_upstream_raises_before_the_base_properties() {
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
fn a_clone_or_copy_source_resolves_its_where_clause_against_the_source_columns() {
    let error = err("CREATE TABLE d.t2 CLONE t WHERE nosuchcolumn = 1");
    assert_eq!(
        error.bigquery_string(),
        "Unrecognized name: nosuchcolumn at [1:33]",
    );
    assert_eq!(error.analysis_kind(), Some(AnalysisKind::NameNotFound));
    assert_eq!(
        err("CREATE TABLE d.t2 CLONE t WHERE x").bigquery_string(),
        "WHERE clause should return type BOOL, but returns INT64 at [1:33]",
    );
}

#[test]
fn a_partition_option_reads_the_partitioning_the_derived_table_inherits() {
    const WHY: &str = "`require_partition_filter` and `partition_expiration_days` are allowed \
        exactly when the created table ends up partitioned, and a LIKE, CLONE or COPY source is \
        one of the two ways it can -- so the rule is a catalog question, answered through \
        `catalog::Table::is_partitioned`, and not the statement-only one it was. All rows \
        measured on bigquerytest-503519 (free dry runs, 2026-08-14) and pinned with the service's \
        own replies in smallquery-spectests' testdata/ddl/create_table_like_clone_copy.yml";
    const STATEMENT_SENTENCE: &str = "require_partition_filter value in table OPTIONS is only \
        supported for a CREATE TABLE statement with a PARTITION BY clause";

    for sql in [
        "CREATE TABLE d.t2 LIKE PartitionedTable OPTIONS(require_partition_filter=true)",
        "CREATE TABLE d.t2 CLONE PartitionedTable OPTIONS(require_partition_filter=true)",
        "CREATE TABLE d.t2 COPY PartitionedTable OPTIONS(partition_expiration_days=10)",
        "CREATE TABLE d.t2 LIKE t OPTIONS(require_partition_filter=NULL)",
        "CREATE TABLE d.t2 LIKE t OPTIONS(partition_expiration_days=NULL)",
        "CREATE TABLE d.t2 (a INT64) OPTIONS(require_partition_filter=NULL)",
        "CREATE TABLE d.t2 LIKE PartitionedTable OPTIONS(require_partition_filter=true) \
         AS SELECT DATE '2024-01-01' AS a",
    ] {
        assert!(
            bigquerysql::analyze(sql, &super::catalog()).is_ok(),
            "{WHY}\nexpected `{sql}` to analyze"
        );
    }

    assert_eq!(
        err("CREATE TABLE d.t2 LIKE t OPTIONS(require_partition_filter=true)").message(),
        STATEMENT_SENTENCE,
        "{WHY}. A LIKE of an unpartitioned source draws the statement-level sentence, the same \
         one a table with no source at all draws",
    );
    assert_eq!(
        err("CREATE TABLE d.t2 LIKE t OPTIONS(require_partition_filter=false)").message(),
        STATEMENT_SENTENCE,
        "{WHY}. FALSE is a value and is refused as TRUE is; only a written NULL, which spells \
         *unset it*, is exempt",
    );
    assert_eq!(
        err("CREATE TABLE d.t2 CLONE t OPTIONS(require_partition_filter=true)").message(),
        "Cannot set the require_partition_filter option for table t, which is not partitioned",
        "{WHY}. CLONE and COPY are refused in a second sentence naming the *source* table, \
         because the service lets them past the analyzer -- upstream resolves `create table t1 \
         CLONE KeyValue OPTIONS (partition_expiration_days=10)` to a tree -- and refuses them at \
         table creation instead",
    );
}

#[test]
fn a_snapshot_expression_is_resolved_in_an_empty_scope_and_read_as_a_timestamp() {
    const WHY: &str = "BigQuery settles the whole clause while planning, and every reply below \
        came back from a free dry run on bigquerytest-503519 (2026-08-14, re-measured 2026-09-17 \
        over `sq_scratch.zz_lcc_plain`). The name resolution is positioned, so it is the \
        resolver's; the cast sentence is not, so it is the service's own validator's. The engine \
        finishes the job -- a snapshot older than the table, or in the future, is refused there, \
        where a clock and a creation time are. Pinned with the service's replies in \
        smallquery-spectests' testdata/ddl/create_table_like_clone_copy.yml";

    assert_eq!(
        err("CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF x").bigquery_string(),
        "Unrecognized name: x at [1:49]",
        "{WHY}. The source table's own columns are not in scope, so `x` is unresolvable although \
         `t` publishes it",
    );
    for sql in [
        "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF CURRENT_TIMESTAMP()",
        "CREATE TABLE d.t2 COPY t FOR SYSTEM_TIME AS OF CURRENT_TIMESTAMP()",
        "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF \
         TIMESTAMP_SUB(CURRENT_TIMESTAMP(), INTERVAL 1 HOUR)",
        "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF '2026-01-01'",
    ] {
        assert!(
            bigquerysql::analyze(sql, &super::catalog()).is_ok(),
            "{WHY}\nexpected `{sql}` to analyze, leaving the value to the engine"
        );
    }
}

#[test]
fn a_clone_or_copy_snapshot_is_read_for_constness_with_the_tail_naming_the_source() {
    assert_service_replies_with_evidence(
        &[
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
        ],
        "dry runs on bigquerytest-503519, 2026-09-17, over `sq_scratch.zz_lcc_plain`. Every \
         sentence is unpositioned and its tail names the source table as written, which is what \
         separates it from UNDROP SCHEMA, where the same offence stops after `clause`. The two \
         paths also read the expression in opposite orders: `UNDROP SCHEMA sq_scratch FOR \
         SYSTEM_TIME AS OF RAND()` answers `FOR SYSTEM_TIME AS OF must be of type TIMESTAMP but \
         was of type FLOAT64 at [1:48]`, where the CLONE above names the call, so a table \
         snapshot is evaluated before its type is read and an UNDROP after",
    );
}

#[test]
fn the_clone_snapshots_constant_evaluation_outranks_the_statements_other_rules() {
    assert_service_replies_with_evidence(
        &[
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
        ],
        "dry runs on bigquerytest-503519, 2026-09-17. Each spelling but the last answers one of \
         this statement's other rules when its snapshot is `CURRENT_TIMESTAMP()` -- the source \
         table's existence, the column list, CLONE beside LIKE, the partition WHERE, AS SELECT, \
         PARTITION BY and the option map -- and answers the evaluation instead when the snapshot \
         cannot be evaluated, the missing source still reaching the tail. So the snapshot is read \
         before the statement rather than as part of it, and only a rejection raised inside the \
         snapshot expression, which the last row pins, outranks it",
    );
}

#[test]
fn a_table_snapshot_is_refused_for_the_cast_it_lacks_before_its_literalness_is_read() {
    const BYTES: &str = "'FOR SYSTEM_TIME AS OF' expression for table 't' cannot be evaluated to a \
        valid TIMESTAMP value: Unsupported cast from BYTES to TIMESTAMP";
    const TIME: &str = "'FOR SYSTEM_TIME AS OF' expression for table 't' cannot be evaluated to a \
        valid TIMESTAMP value: Unsupported cast from TIME to TIMESTAMP";
    const STRING: &str =
        "FOR SYSTEM_TIME AS OF must be of type TIMESTAMP but was of type STRING at [1:49]";

    assert_service_replies_with_evidence(
        &[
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
        ],
        "dry runs on bigquerytest-503519, 2026-09-17, over `sq_scratch.zz_lcc_plain`, one literal \
         and one non-literal spelling per type where both spell the type. What decides the \
         sentence is whether GoogleSQL has a cast from the type to TIMESTAMP at all, not whether \
         the expression is a literal: INT64, FLOAT64, NUMERIC, BOOL, BYTES, TIME, BIGNUMERIC, \
         INTERVAL, JSON, ARRAY<INT64>, STRUCT<a INT64> and RANGE<DATE> have none and answer the \
         unpositioned cast sentence either way, while DATETIME and STRING have one and answer \
         the positioned type rule either way. A non-literal TIMESTAMP is accepted. The service \
         positions its type sentence at [1:85] for the longer written name it was measured with. \
         GEOGRAPHY is the one cast-less type not measured this way: GoogleSQL has no GEOGRAPHY \
         literal, and the one call measured in a snapshot's empty scope, `CREATE TABLE \
         sq_scratch.zz_scf7 CLONE sq_scratch.zz_lcc_plain FOR SYSTEM_TIME AS OF \
         ST_GEOGPOINT(0,0)`, answers `Found unsupported function call 'ST_GEOGPOINT'; failed to \
         evaluate 'FOR SYSTEM_TIME AS OF' expression for table 'sq_scratch.zz_lcc_plain'` before \
         any cast is read",
    );
    assert!(
        err("CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF IF(TRUE, 1.5, 2.5)")
            .span()
            .is_none(),
        "the cast sentence is the product validator's and carries no position, where the type \
         sentence beside it is the resolver's and carries one",
    );
}

#[test]
fn the_clone_snapshots_missing_cast_outranks_the_statements_other_rules() {
    assert_service_replies_with_evidence(
        &[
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
        ],
        "dry runs on bigquerytest-503519, 2026-09-17. The cast rule sits exactly where the \
         constness rule 2f784f315 measured sits: ahead of the missing source table, whose \
         written name still reaches the tail, and ahead of the column list, CLONE beside LIKE, \
         the partition WHERE, AS SELECT and the option map. Only the constness offence and a \
         rejection raised inside the snapshot expression outrank it, which the last two rows pin",
    );
}

#[test]
fn a_table_snapshot_whose_cast_exists_is_refused_for_its_type_unless_it_is_a_string_literal() {
    const DATE: &str =
        "FOR SYSTEM_TIME AS OF must be of type TIMESTAMP but was of type DATE at [1:49]";
    assert_service_replies_with_evidence(
        &[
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
            (
                "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF CURRENT_TIMESTAMP()",
                ACCEPTED_OUTRIGHT,
            ),
        ],
        "dry runs on bigquerytest-503519, 2026-09-17, over `sq_scratch.zz_lcc_plain`, which \
         positions the sentence at [1:85] for the longer written name. Where the cast to \
         TIMESTAMP exists the service refuses the snapshot for its type whatever the spelling, \
         and only a STRING literal is accepted: `CONCAT('2026-', '09-15')` is an in-window STRING \
         that converts and is still refused. Every DATE spelling above was measured, which \
         refutes the 2026-08-14 reading that a table snapshot coerces DATE to its midnight in \
         America/Los_Angeles -- that reading came from out-of-window values, where the service \
         reads the evaluated value's range first: `DATE '2026-01-01'` answers `Invalid time \
         travel timestamp 1767254400000 for table \
         bigquerytest-503519:sq_scratch.zz_lcc_plain@1767254400000. Cannot read before \
         1789029432361` and `DATETIME '2026-01-01'` the same. Refusing the type statically here \
         answers the type sentence where the service answers that range one, which is the price \
         of closing the acceptance",
    );
}

#[test]
fn a_table_snapshot_that_is_a_null_literal_is_refused_before_the_statements_other_rules() {
    assert_service_replies_with_evidence(
        &[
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
        ],
        "dry runs on bigquerytest-503519, 2026-09-17, over `sq_scratch.zz_lcc_plain`. The NULL \
         sentence outranks both the cast rule -- `CAST(NULL AS INT64)` answers it and not \
         `Unsupported cast from INT64 to TIMESTAMP` -- and the TIMESTAMP acceptance, since \
         `CAST(NULL AS TIMESTAMP)` answers it too. `CREATE TABLE sq_scratch.zz_sci8 CLONE \
         sq_scratch.zz_no_such_tbl FOR SYSTEM_TIME AS OF NULL` puts it ahead of the missing \
         source table, whose written name still reaches the sentence, which is where smallquery \
         raises it",
    );
    assert!(
        err("CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF NULL")
            .span()
            .is_none(),
        "the NULL sentence is the product validator's and carries no position",
    );
}

#[test]
fn the_clone_snapshots_positioned_type_rule_is_ordered_behind_the_statements_other_rules() {
    assert_service_replies_with_evidence(
        &[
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
        ],
        "dry runs on bigquerytest-503519, 2026-09-17. The positioned type rule sits where the \
         cast rule does not: behind the missing source table, the column list, CLONE beside \
         LIKE, the option map and AS SELECT, and ahead only of the partition WHERE. That is why \
         smallquery reads it at the source scan while it reads the cast and NULL rules before the \
         statement. `CREATE TABLE sq_scratch.zz_sci1 CLONE sq_scratch.zz_no_such_tbl FOR \
         SYSTEM_TIME AS OF CURRENT_DATETIME()` answers `Not found: Table \
         bigquerytest-503519:sq_scratch.zz_no_such_tbl@1789637385052 was not found in location \
         US`, whose wording smallquery does not carry, but the rank is the claim",
    );
}

#[test]
fn a_table_snapshot_no_catalog_evaluates_answers_with_the_next_rule_in_the_services_order() {
    assert_service_replies_with_evidence(
        &[
            (
                "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF 1/0",
                FLOAT64,
            ),
            (
                "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF CAST('x' AS INT64)",
                INT64,
            ),
            (
                "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF CONCAT('bad','date')",
                "FOR SYSTEM_TIME AS OF must be of type TIMESTAMP but was of type STRING at [1:49]",
            ),
            (
                "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF CAST('x' AS DATE)",
                "FOR SYSTEM_TIME AS OF must be of type TIMESTAMP but was of type DATE at [1:49]",
            ),
            (
                "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF IF(TRUE, NULL, NULL)",
                INT64,
            ),
            (
                "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF CAST('x' AS TIMESTAMP)",
                ACCEPTED_OUTRIGHT,
            ),
        ],
        "declared divergences of a catalog that does not read table snapshots, measured on \
         bigquerytest-503519 on 2026-09-17 over `sq_scratch.zz_lcc_plain`. The service \
         evaluates the snapshot expression before it reads the cast, the NULL and the type; \
         evaluating is the catalog's `read_table_snapshot`, which smallquery-engine answers, so \
         the frontend alone answers whichever of those rules comes next. The service answers, \
         in the same order: `division by zero: 1 / 0`, `Bad int64 value: x`, `'FOR \
         SYSTEM_TIME AS OF' expression for table 'sq_scratch.zz_lcc_plain' cannot be \
         evaluated to a valid TIMESTAMP value: Invalid timestamp: 'baddate'`, `Invalid date: \
         'x'`, `'FOR SYSTEM_TIME AS OF' expression for table 'sq_scratch.zz_lcc_plain' is \
         NULL.` and `Invalid timestamp: 'x'`, the evaluation failures carrying the `; failed to \
         evaluate 'FOR SYSTEM_TIME AS OF' expression for table ...` tail. The last row is the \
         one acceptance in the list: a TIMESTAMP-typed expression that does not evaluate is \
         accepted here and refused by smallquery-engine's catalog",
    );
}

use super::udf_stub::StubFunction;
use super::{catalog, err};
use bigquerysql::{
    AnalysisKind, AnalyzeOptions, Column, Error, QueryParameters, SimpleCatalog, SimpleTable, Type,
    UserDefinedFunctionSignature,
};
use bigquerysql::{analyze, analyze_with};

const PARTITION_SHAPE: &str = "PARTITION BY expression must be _PARTITIONDATE, \
    DATE(_PARTITIONTIME), DATE(<timestamp_column>), DATE(<datetime_column>), \
    DATETIME_TRUNC(<datetime_column>, DAY/HOUR/MONTH/YEAR), a DATE column, \
    TIMESTAMP_TRUNC(<timestamp_column>, DAY/HOUR/MONTH/YEAR), \
    DATE_TRUNC(<date_column>, MONTH/YEAR), or RANGE_BUCKET(<int64_column>, \
    GENERATE_ARRAY(<int64_value>, <int64_value>[, <int64_value>]))";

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
fn bigquerys_remaining_post_resolver_schema_rules_are_enforced() {
    const CTAS_PARTITION: &str = "PARTITION BY expression must be DATE(<timestamp_column>), \
        DATE(<datetime_column>), DATETIME_TRUNC(<datetime_column>, DAY/HOUR/MONTH/YEAR), a DATE \
        column, TIMESTAMP_TRUNC(<timestamp_column>, DAY/HOUR/MONTH/YEAR), \
        DATE_TRUNC(<date_column>, MONTH/YEAR), or RANGE_BUCKET(<int64_column>, \
        GENERATE_ARRAY(<int64_value>, <int64_value>[, <int64_value>]))";
    const INTEGER_RANGE_PARTITIONING: &str = "the RANGE_BUCKET rows match the live service. \
        `<int64_column>` is literally a column, except for a no-op CAST the resolver elides; \
        `<int64_value>` is a bound the service folds, and what stands in for that fold here is \
        `is_constant_expression` without user-defined calls, which is wider than the slot. The \
        three shapes it admits that the service refuses are pinned in \
        an_int64_value_bound_this_port_admits_is_one_the_service_will_not_fold, and what only a \
        folded *value* decides is pinned in \
        the_value_of_an_integer_range_partition_is_not_decided_by_this_port";

    let refused = |sql: &str, reply: &str| {
        let error = err(sql);
        assert_eq!(
            error.message(),
            reply,
            "{INTEGER_RANGE_PARTITIONING}\nfor `{sql}`"
        );
        assert_eq!(
            error.analysis_kind(),
            Some(AnalysisKind::ProductRestriction),
            "for `{sql}`"
        );
        assert_eq!(error.span(), None, "for `{sql}`");
    };

    for sql in [
        "CREATE TABLE t (a INT64, b STRING) PARTITION BY b",
        "CREATE TABLE sq_scratch.rb_probe (x INT64, y INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, y, 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64, y INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(y, 100, 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64, y INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, 100, y))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, (SELECT 100), 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, CAST(RAND() * 100 AS INT64), 10))",
        "CREATE TABLE sq_scratch.rb_probe (f FLOAT64) PARTITION BY \
         RANGE_BUCKET(f, GENERATE_ARRAY(0.0, 100.0, 10.0))",
        "CREATE TABLE sq_scratch.rb_probe (n NUMERIC) PARTITION BY \
         RANGE_BUCKET(n, GENERATE_ARRAY(NUMERIC '0', NUMERIC '100', NUMERIC '10'))",
        "CREATE TABLE sq_scratch.rb_probe (bn BIGNUMERIC) PARTITION BY \
         RANGE_BUCKET(bn, GENERATE_ARRAY(BIGNUMERIC '0', BIGNUMERIC '100', BIGNUMERIC '10'))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0.0, 100.0, 10.0))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, 100, 10.0))",
        "CREATE TABLE sq_scratch.rb_probe (d DATE) PARTITION BY \
         RANGE_BUCKET(d, GENERATE_DATE_ARRAY(DATE '2020-01-01', DATE '2020-12-31', \
         INTERVAL 1 MONTH))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY RANGE_BUCKET(x, [0, 10, 20])",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, ARRAY_CONCAT([0, 10], [20]))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, ARRAY_REVERSE([0, 10, 20]))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, ARRAY_CONCAT(GENERATE_ARRAY(0, 50, 10), GENERATE_ARRAY(60, 100, 10)))",
        "CREATE TABLE sq_scratch.rb_probe (s STRING) PARTITION BY RANGE_BUCKET(s, ['a', 'b'])",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x + 1, GENERATE_ARRAY(0, 100, 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(ABS(x), GENERATE_ARRAY(0, 100, 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(COALESCE(x), GENERATE_ARRAY(0, 100, 10))",
        "CREATE TABLE sq_scratch.rb_probe (f FLOAT64) PARTITION BY \
         RANGE_BUCKET(CAST(f AS INT64), GENERATE_ARRAY(0, 100, 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, 100, 10)) + 0",
    ] {
        refused(sql, PARTITION_SHAPE);
    }

    for sql in [
        "CREATE TABLE t PARTITION BY b AS SELECT 'x' AS b",
        "CREATE TABLE sq_scratch.rb_probe PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, y, 10)) AS SELECT 1 AS x, 2 AS y",
        "CREATE TABLE sq_scratch.rb_probe PARTITION BY \
         RANGE_BUCKET(x + 1, GENERATE_ARRAY(0, 100, 10)) AS SELECT 1 AS x",
        "CREATE MATERIALIZED VIEW sq_scratch.mv PARTITION BY \
         RANGE_BUCKET(id, GENERATE_ARRAY(0, id, 10)) AS SELECT id FROM sq_scratch.gt_person",
    ] {
        refused(sql, CTAS_PARTITION);
    }

    for (sql, reply) in [
        (
            "CREATE TABLE t (a DATE, b DATE) PARTITION BY a, b",
            "Only a single PARTITION BY expression is supported but found 2".to_string(),
        ),
        (
            "CREATE TABLE t (a INT64) OPTIONS(require_partition_filter=true)",
            "require_partition_filter value in table OPTIONS is only supported for a CREATE \
             TABLE statement with a PARTITION BY clause"
                .to_string(),
        ),
        (
            "CREATE TABLE t OPTIONS(partition_expiration_days=1) AS SELECT 1 AS a",
            "partition_expiration_days value in table OPTIONS is only supported for a CREATE \
             TABLE statement with a PARTITION BY clause"
                .to_string(),
        ),
        (
            "CREATE TABLE t (a ARRAY<INT64> NOT NULL)",
            "NOT NULL cannot be applied to ARRAY field 'a'. NULL arrays are always stored as an \
             empty array."
                .to_string(),
        ),
        (
            "CREATE TABLE t (s STRUCT<a ARRAY<INT64> NOT NULL>)",
            "NOT NULL cannot be applied to ARRAY field 's.a'. NULL arrays are always stored as \
             an empty array."
                .to_string(),
        ),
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
        (
            "CREATE TABLE t (`a.b` INT64)",
            "Illegal field name: a.b".to_string(),
        ),
        (
            "CREATE VIEW v AS SELECT 1 AS `a.b`",
            "Illegal field name: a.b".to_string(),
        ),
    ] {
        refused(sql, &reply);
    }

    for sql in [
        "CREATE TABLE t (d DATE) PARTITION BY d",
        "CREATE TABLE t (d DATE) PARTITION BY DATE_TRUNC(d, MONTH)",
        "CREATE TABLE t (ts TIMESTAMP) PARTITION BY TIMESTAMP_TRUNC(ts, DAY)",
        "CREATE TABLE t (dt DATETIME) PARTITION BY DATE(dt)",
        "CREATE TABLE t (d DATE) PARTITION BY d OPTIONS(require_partition_filter=true)",
        "CREATE TABLE t (s STRUCT<a INT64> NOT NULL)",
        "CREATE TABLE t (a ARRAY<INT64 NOT NULL>)",
        "SELECT 1 AS `_partitiontime`",
        "SELECT 1 AS `áb`",
        "SELECT 1 AS `a‿b`",
        "SELECT 1 AS `a—b`",
        "SELECT STRUCT(1 AS `a.b`) AS s",
        "CREATE TABLE sq_scratch.rb_probe (d DATE) PARTITION BY CAST(d AS DATE)",
        "CREATE TABLE sq_scratch.rb_probe (ts TIMESTAMP) PARTITION BY CAST(DATE(ts) AS DATE)",
        "CREATE TABLE sq_scratch.rb_probe (ts TIMESTAMP) PARTITION BY DATE(CAST(ts AS TIMESTAMP))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, 100, 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, 100))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(-100, 100, 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, +100, 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, 0x64, 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY((0), 100, 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, 50 + 50, 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, CAST(100 AS INT64), 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(CAST('0' AS INT64), 100, 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, LENGTH('abc') * 50, 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, ARRAY_LENGTH([1, 2, 3]) * 50, 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, IF(TRUE, 100, 200), 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, EXTRACT(YEAR FROM CURRENT_DATE()), 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET((x), GENERATE_ARRAY(0, 100, 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(CAST(x AS INT64), GENERATE_ARRAY(0, 100, 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(SAFE_CAST(x AS INT64), GENERATE_ARRAY(0, 100, 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64 NOT NULL) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, 100, 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64 DEFAULT 1) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, 100, 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64 OPTIONS(description = 'd')) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, 100, 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, 100, 10)) OPTIONS(require_partition_filter = true)",
        "CREATE OR REPLACE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, 100, 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, 100, 10)) AS SELECT 1 AS x",
        "CREATE TABLE sq_scratch.rb_probe PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, 100, 10)) AS SELECT 1 AS x",
        "CREATE TABLE sq_scratch.rb_probe PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, 100)) AS SELECT 1 AS x",
        "CREATE TABLE sq_scratch.rb_probe PARTITION BY \
         RANGE_BUCKET(id, GENERATE_ARRAY(0, 100, 10)) AS SELECT id FROM sq_scratch.gt_person",
    ] {
        analyze(sql, &catalog())
            .unwrap_or_else(|e| panic!("{INTEGER_RANGE_PARTITIONING}\nshould accept `{sql}`: {e}"));
    }

    for prefix in [
        "_PARTITION",
        "_TABLE_",
        "_FILE_",
        "_ROW_TIMESTAMP",
        "__ROOT__",
        "_COLIDENTIFIER",
        "__DREMEL_PK_MERGED_STRUCT_",
    ] {
        let sql = format!("CREATE TABLE t (`{prefix}x` INT64)");
        assert_eq!(
            err(&sql).message(),
            format!("Invalid field name \"{prefix}x\". {RESERVED}")
        );
    }
    for prefix in [
        "_CHANGE_TYPE",
        "_CHANGE_TIMESTAMP",
        "_ADJUSTED_CHANGE_TIMESTAMP",
        "_CHANGE_SEQUENCE_NUMBER",
    ] {
        let sql = format!("CREATE TABLE t (`{prefix}x` INT64)");
        assert_eq!(
            err(&sql).message(),
            format!("Invalid field name \"{prefix}x\". {CHANGE_HISTORY}")
        );
    }
}

#[test]
fn the_value_of_an_integer_range_partition_is_not_decided_by_this_port() {
    const KNOWN_WRONG_ACCEPTS: &str = "known wrong accepts, kept permissive rather than \
        guessed. The service folds an integer-range partition's GENERATE_ARRAY bounds and judges \
        the folded *values*; this port does not constant-fold, so partition_by_shape decides \
        shape only. Closing any of them means folding. `GENERATE_ARRAY(0, 100, 0)` is \
        deliberately absent: the service answers it with an internal error.";
    for (sql, reply) in [
        (
            "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
             RANGE_BUCKET(x, GENERATE_ARRAY(0, 100, -10))",
            "Interval must be larger than 0 for range partition.",
        ),
        (
            "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
             RANGE_BUCKET(x, GENERATE_ARRAY(100, 0, 10))",
            "End must be larger than start for range partition.",
        ),
        (
            "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
             RANGE_BUCKET(x, GENERATE_ARRAY(100, 0, -10))",
            "End must be larger than start for range partition.",
        ),
        (
            "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
             RANGE_BUCKET(x, GENERATE_ARRAY(0, 1000000, 1))",
            "The number of possible partitions for range partitioning is 1000000, exceeding the \
             limit of 10000.",
        ),
        (
            "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
             RANGE_BUCKET(x, GENERATE_ARRAY(0, 9223372036854775807, 1))",
            "The number of possible partitions for range partitioning is 9223372036854775807, \
             exceeding the limit of 10000.",
        ),
        (
            "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
             RANGE_BUCKET(x, GENERATE_ARRAY(0, NULL, 10))",
            PARTITION_SHAPE,
        ),
        (
            "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
             RANGE_BUCKET(x, GENERATE_ARRAY(0, CAST(NULL AS INT64), 10))",
            PARTITION_SHAPE,
        ),
        (
            "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
             RANGE_BUCKET(x, GENERATE_ARRAY(0, DIV(100, 0), 10))",
            PARTITION_SHAPE,
        ),
    ] {
        assert!(
            analyze(sql, &catalog()).is_ok(),
            "{KNOWN_WRONG_ACCEPTS}.\n`{sql}`\n  the service answers: {reply}",
        );
    }
}

#[test]
fn an_int64_value_bound_this_port_admits_is_one_the_service_will_not_fold() {
    const KNOWN_WRONG_ACCEPTS: &str = "known wrong accepts of the *shape* sentence, not the \
        folded-value residue the_value_of_an_integer_range_partition_is_not_decided_by_this_\
        port holds. `is_constant_expression` asks whether the bound reads no row and calls \
        nothing volatile; the service's `<int64_value>` slot asks the narrower question that \
        its own folder evaluate the bound at analysis time, and does not short-circuit. Every \
        row here is decidable from the resolved tree, but closing it needs the refused set \
        swept rather than read off these five.";
    for sql in [
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, LENGTH(SESSION_USER()), 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, ERROR('x'), 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, IF(FALSE, LENGTH(SESSION_USER()), 100), 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, IF(FALSE, ERROR('x'), 100), 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, 100 + 0 * LENGTH(SESSION_USER()), 10))",
    ] {
        assert!(
            analyze(sql, &catalog()).is_ok(),
            "{KNOWN_WRONG_ACCEPTS}.\n`{sql}`\n  the service answers: {PARTITION_SHAPE}",
        );
    }

    let declared = AnalyzeOptions::default()
        .with_query_parameters(QueryParameters::named([("p", Type::Int64)]));
    let parameterized = "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
                         RANGE_BUCKET(x, GENERATE_ARRAY(0, @p, 10))";
    assert!(
        analyze_with(parameterized, &catalog(), &declared).is_ok(),
        "{KNOWN_WRONG_ACCEPTS}.\n`{parameterized}`\n  the service answers: {PARTITION_SHAPE}\n\
         Undeclared, the resolver answers `Query parameter 'p' not found` first and the shape \
         rule is never consulted",
    );

    for sql in [
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, [100][OFFSET(0)], 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, INT64(JSON '100'), 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, STRUCT(100 AS a).a, 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, CASE WHEN TRUE THEN 100 ELSE 200 END, 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, BIT_COUNT(b'\\x01') * 50, 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, LENGTH(FORMAT('%d', 100)) * 50, 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, UNIX_DATE(CURRENT_DATE()), 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, EXTRACT(YEAR FROM CURRENT_TIMESTAMP()), 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, LENGTH(FORMAT('%T', CURRENT_DATE())) * 10, 10))",
    ] {
        analyze(sql, &catalog()).unwrap_or_else(|e| {
            panic!(
                "the service accepts this bound outright. The last three rows are the boundary: \
                 a bound reading the query's own clock folds and is accepted, where \
                 SESSION_USER() does not. `{sql}`: {e}"
            )
        });
    }

    assert!(
        analyze(
            "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
                 RANGE_BUCKET(x, GENERATE_ARRAY(0, LENGTH(GENERATE_UUID()), 10))",
            &catalog()
        )
        .is_err(),
        "the volatile half of the slot is the half this port already draws: GENERATE_UUID() is \
         `volatile: true` in builtins.rs, so is_constant_expression refuses it and the service \
         answers the same shape sentence"
    );
}

#[test]
fn a_function_call_is_constant_but_never_an_int64_value_bound() {
    let catalog = catalog().with_function(StubFunction::new(
        ["sq_bound"],
        vec![UserDefinedFunctionSignature {
            arguments: Vec::new(),
            result_type: Type::Int64,
        }],
    ));
    let reply = |sql: &str| {
        analyze(sql, &catalog)
            .map(|_| ())
            .map_err(|error| error.message().to_owned())
    };
    assert_eq!(
        reply("CREATE TABLE sq_scratch.rb_probe (x INT64) CLUSTER BY sq_bound()"),
        Err("CLUSTER BY expression must not be constant".to_owned()),
        "real_bigquery answered `CLUSTER BY sq_scratch.gbsf_p(1)` this way at [1:53] (dry run \
         2026-10-29, bigquerytest-503519): a function call over constants is constant"
    );
    assert_eq!(
        reply(
            "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
             RANGE_BUCKET(x, GENERATE_ARRAY(sq_bound(), 100, 10))"
        ),
        Err(PARTITION_SHAPE.to_owned()),
        "real_bigquery refused `GENERATE_ARRAY(sq_scratch.gbsf_p(0), 100, 10)` with the shape \
         sentence (dry run 2026-10-29, bigquerytest-503519): its bound slot does not fold a call"
    );
}

#[test]
fn a_range_partitioned_materialized_view_is_a_sentence_this_port_lacks() {
    const SQL: &str = "CREATE MATERIALIZED VIEW sq_scratch.mv PARTITION BY \
        RANGE_BUCKET(id, GENERATE_ARRAY(0, 100, 10)) AS SELECT id FROM sq_scratch.gt_person";
    assert!(
        analyze(SQL, &catalog()).is_ok(),
        "a known wrong accept. The service answers `Partitioned incremental materialized view \
         must be created on top of partitioned managed storage base table.`, unpositioned, and \
         this port has no such sentence: the rule turns on whether the *base table* is itself \
         partitioned, which no resolved tree carries and SimpleTable does not model"
    );
}

#[test]
fn partition_expiration_days_over_an_integer_range_partition_is_a_sentence_this_port_lacks() {
    const SQL: &str = "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
        RANGE_BUCKET(x, GENERATE_ARRAY(0, 100, 10)) OPTIONS(partition_expiration_days = 1)";
    assert!(
        analyze(SQL, &catalog()).is_ok(),
        "a known wrong accept. The service answers `partition_expiration_days in table OPTIONS \
         is only supported for time partitioned tables.` (dry run 2026-08-04 against \
         bigquerytest-503519), unpositioned, and this port has no such sentence -- \
         partition_only_table_options asks only whether a PARTITION BY clause is present, the \
         question the sibling sentence `partition_expiration_days value in table OPTIONS is only \
         supported for a CREATE TABLE statement with a PARTITION BY clause` asks"
    );
}

#[test]
fn an_alter_foreign_key_cannot_reference_its_own_target() {
    let catalog = SimpleCatalog::new()
        .with_table(
            SimpleTable::new("self_ref", vec![Column::new("x", Type::Int64)])
                .with_primary_key(vec![0]),
        )
        .with_table(SimpleTable::new(
            "no_stated_key",
            vec![Column::new("x", Type::Int64)],
        ));
    let sql = "ALTER TABLE self_ref ADD FOREIGN KEY (x) REFERENCES self_ref(x) NOT ENFORCED";
    let error = analyze(sql, &catalog).expect_err("the service refuses a self-reference");
    assert_eq!(
        error.message(),
        "Foreign key constraints cannot reference the table itself."
    );
    assert_eq!(
        error.analysis_kind(),
        Some(AnalysisKind::ProductRestriction)
    );
    assert_eq!(error.span(), None);

    for sql in [
        "ALTER TABLE self_ref \
         ADD FOREIGN KEY (x) REFERENCES no_stated_key(x) NOT ENFORCED, \
         ADD FOREIGN KEY (x) REFERENCES self_ref(x) NOT ENFORCED",
        "ALTER TABLE self_ref \
         ADD FOREIGN KEY (x) REFERENCES self_ref(x) NOT ENFORCED, \
         ADD FOREIGN KEY (x) REFERENCES no_stated_key(x) NOT ENFORCED",
    ] {
        analyze(sql, &catalog).unwrap_or_else(|e| panic!("must stand down for `{sql}`: {e}"));
    }

    analyze(
        "CREATE TABLE self_ref (x INT64, FOREIGN KEY (x) REFERENCES self_ref(x) NOT ENFORCED)",
        &catalog,
    )
    .expect("CREATE self-reference remains outside the resolved domain");
}

#[test]
fn a_duplicate_option_name_is_refused_the_way_the_service_refuses_it() {
    for (sql, reply) in [
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS (description='x', \
             description='y')",
            "'description' is specified more than once in table OPTIONS",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(DeScRiPtIoN='x', \
             DESCRIPTION='y')",
            "'description' is specified more than once in table OPTIONS",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(friendly_name='x', \
             description='p', friendly_name='y', description='q')",
            "'friendly_name' is specified more than once in table OPTIONS",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz OPTIONS(description='x', description='y') AS \
             SELECT 1 AS a",
            "'description' is specified more than once in table OPTIONS",
        ),
        (
            "ALTER TABLE t SET OPTIONS(description='x', description='y')",
            "'description' is specified more than once in table OPTIONS",
        ),
        (
            "CREATE VIEW sq_scratch.opt_probe_vzz OPTIONS(description='x', description='y') AS \
             SELECT 1 AS a",
            "'description' is specified more than once in table OPTIONS",
        ),
        (
            "CREATE SCHEMA sq_scratch_probe_zz OPTIONS(description='x', description='y')",
            "'description' is specified more than once in schema OPTIONS",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64 OPTIONS(description='x', \
             description='y'))",
            "'description' is specified more than once in OPTIONS for field a",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64, b INT64 OPTIONS(description='x', \
             description='y'))",
            "'description' is specified more than once in OPTIONS for field b",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a STRUCT<b INT64 OPTIONS(description='x', \
             description='y')>)",
            "'description' is specified more than once in OPTIONS for field a.b",
        ),
    ] {
        let error = err(sql);
        let Error::Analysis {
            span,
            kind,
            message,
            ..
        } = &error
        else {
            panic!("a duplicate option name should be an analysis error, for `{sql}`");
        };
        assert_eq!(message, reply, "for `{sql}`");
        assert_eq!(*kind, AnalysisKind::ProductRestriction, "for `{sql}`");
        assert_eq!(*span, None, "for `{sql}`");
        assert_eq!(error.bigquery_string(), reply, "for `{sql}`");
    }
}

#[test]
fn alter_schema_set_options_narrows_the_schema_option_scope_the_way_the_service_narrows_it() {
    const EVIDENCE: &str = "every name product::ddl_option's SCHEMA_OPTIONS admits was put to \
        `bigquerytest-503519` on 2026-08-22 as a dry-run `ALTER SCHEMA sq_scratch SET \
        OPTIONS(<name> = <value>)`. Thirteen are admitted at the ALTER site: \
        default_partition_expiration_days, default_rounding_mode, default_table_expiration_days, \
        description, friendly_name, is_case_insensitive, labels, max_time_travel_hours and \
        storage_billing_model answer nothing at all, while default_kms_key_name answers `KMS key \
        should be in the following format: ...`, failover_reservation `Not found: Reservation \
        bigquerytest-503519.r`, primary_replica `Not found: Replica r` and tags `Invalid tagKey. \
        Please use a valid tagKey.` -- four complaints about the value that only a site admitting \
        the name reaches. The remaining three are refused unpositioned, and the ALTER site is not \
        the CREATE one: failover_reservation and primary_replica, which `CREATE SCHEMA` refuses \
        with `CREATE SCHEMA does not support the option: <name>`, are accepted here, while \
        replica_kms_key answers `Unknown option: replica_kms_key` rather than that sentence";
    for (option, refusal) in [
        ("default_kms_key_name = 'k'", None),
        ("default_partition_expiration_days = 3.0", None),
        ("default_rounding_mode = 'ROUND_HALF_EVEN'", None),
        ("default_table_expiration_days = 3.0", None),
        ("description = 'x'", None),
        ("failover_reservation = 'r'", None),
        ("friendly_name = 'f'", None),
        ("is_case_insensitive = true", None),
        ("labels = [('k', 'v')]", None),
        ("location = 'EU'", Some("Unknown option: location")),
        ("max_time_travel_hours = 48", None),
        ("primary_replica = 'r'", None),
        (
            "replica_kms_key = 'k'",
            Some("Unknown option: replica_kms_key"),
        ),
        ("storage_billing_model = 'LOGICAL'", None),
        ("tags = [('k', 'v')]", None),
        (
            "use_longest_match = true",
            Some("Unsupported option 'use_longest_match' in schema OPTIONS"),
        ),
    ] {
        let sql = format!("ALTER SCHEMA sq_scratch SET OPTIONS({option})");
        match refusal {
            None => {
                analyze(&sql, &SimpleCatalog::new())
                    .unwrap_or_else(|e| panic!("`{sql}` must be admitted: {e}. {EVIDENCE}"));
            }
            Some(refusal) => {
                let error = err(&sql);
                assert_eq!(error.bigquery_string(), refusal, "for `{sql}`. {EVIDENCE}");
                assert_eq!(error.span(), None, "for `{sql}`. {EVIDENCE}");
                assert_eq!(
                    error.analysis_kind(),
                    Some(AnalysisKind::ProductRestriction),
                    "for `{sql}`. {EVIDENCE}",
                );
            }
        }
    }
}

#[test]
fn the_alter_schema_option_refusals_are_ordered_the_way_the_service_orders_them() {
    const EVIDENCE: &str = "dry runs against `bigquerytest-503519`, 2026-08-22, each an `ALTER \
        SCHEMA sq_scratch ...`. The rank is location, then a repeated name, then \
        use_longest_match, then replica_kms_key, then the one-SET-OPTIONS refusal. location even \
        beats the dataset lookup -- `ALTER SCHEMA sq_no_such_dataset_20260822 SET \
        OPTIONS(location = 'EU')` answers `Unknown option: location` rather than `Not found: \
        Dataset ...`, guarded by IF EXISTS or not";
    for (sql, refusal) in [
        (
            "ALTER SCHEMA s SET OPTIONS(location = 'EU'), SET OPTIONS(description = 'x')",
            "Unknown option: location",
        ),
        (
            "ALTER SCHEMA s SET OPTIONS(description = 'x'), SET OPTIONS(location = 'EU')",
            "Unknown option: location",
        ),
        (
            "ALTER SCHEMA s SET OPTIONS(location = 'EU'), SET DEFAULT COLLATE 'und:ci'",
            "Unknown option: location",
        ),
        (
            "ALTER SCHEMA s SET OPTIONS(use_longest_match = true, location = 'EU')",
            "Unknown option: location",
        ),
        (
            "ALTER SCHEMA s SET OPTIONS(replica_kms_key = 'k', location = 'EU')",
            "Unknown option: location",
        ),
        (
            "ALTER SCHEMA s SET OPTIONS(location = 'EU', location = 'US')",
            "Unknown option: location",
        ),
        (
            "ALTER SCHEMA s SET OPTIONS(description = 'x', description = 'y', location = 'EU')",
            "Unknown option: location",
        ),
        (
            "ALTER SCHEMA IF EXISTS s SET OPTIONS(location = 'EU')",
            "Unknown option: location",
        ),
        (
            "ALTER SCHEMA s SET OPTIONS(description = 'x', description = 'y', \
             use_longest_match = true)",
            "'description' is specified more than once in schema OPTIONS",
        ),
        (
            "ALTER SCHEMA s SET OPTIONS(description = 'x', description = 'y', \
             replica_kms_key = 'k')",
            "'description' is specified more than once in schema OPTIONS",
        ),
        (
            "ALTER SCHEMA s SET OPTIONS(replica_kms_key = 'k', use_longest_match = true)",
            "Unsupported option 'use_longest_match' in schema OPTIONS",
        ),
        (
            "ALTER SCHEMA s SET OPTIONS(use_longest_match = true), SET OPTIONS(description = 'x')",
            "Unsupported option 'use_longest_match' in schema OPTIONS",
        ),
        (
            "ALTER SCHEMA s SET OPTIONS(replica_kms_key = 'k'), SET OPTIONS(description = 'x')",
            "Unknown option: replica_kms_key",
        ),
        (
            "ALTER SCHEMA s SET OPTIONS(description = 'x'), SET OPTIONS(description = 'y')",
            "ALTER SCHEMA supports only one SET OPTIONS or SET DEFAULT COLLATE action",
        ),
    ] {
        let error = err(sql);
        assert_eq!(error.bigquery_string(), refusal, "for `{sql}`. {EVIDENCE}");
        assert_eq!(error.span(), None, "for `{sql}`. {EVIDENCE}");
    }
}

#[test]
fn a_schema_option_whose_computed_value_decides_a_refusal_is_refused_unported() {
    super::assert_unsupported(&[
        "CREATE SCHEMA s OPTIONS(labels = IF(TRUE, [('a', 'b')], NULL), max_time_travel_hours = 1)",
        "CREATE SCHEMA s OPTIONS(max_time_travel_hours = 1 + 0)",
        "CREATE SCHEMA s OPTIONS(default_table_expiration_days = 1 / 48)",
        "ALTER SCHEMA s SET OPTIONS(storage_billing_model = CONCAT('x', ''))",
    ]);
}

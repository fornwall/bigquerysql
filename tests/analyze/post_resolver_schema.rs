use super::{
    ACCEPTED_OUTRIGHT, assert_diverging_replies, assert_product_restrictions,
    assert_replies_against, assert_replies_with, assert_resolves, assert_service_replies, catalog,
    message, rejected_against, udf_stub::StubFunction,
};
use bigquerysql::{
    AnalysisKind, AnalyzeOptions, Column, Error, QueryParameters, SimpleCatalog, SimpleTable, Type,
    catalog::UserDefinedFunctionSignature,
};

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
fn partition_by_shape_is_refused() {
    const CTAS_PARTITION: &str = "PARTITION BY expression must be DATE(<timestamp_column>), \
        DATE(<datetime_column>), DATETIME_TRUNC(<datetime_column>, DAY/HOUR/MONTH/YEAR), a DATE \
        column, TIMESTAMP_TRUNC(<timestamp_column>, DAY/HOUR/MONTH/YEAR), \
        DATE_TRUNC(<date_column>, MONTH/YEAR), or RANGE_BUCKET(<int64_column>, \
        GENERATE_ARRAY(<int64_value>, <int64_value>[, <int64_value>]))";
    let shape = [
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
    ];
    assert_product_restrictions(&shape.map(|sql| (sql, PARTITION_SHAPE)));
    let ctas = [
        "CREATE TABLE t PARTITION BY b AS SELECT 'x' AS b",
        "CREATE TABLE sq_scratch.rb_probe PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, y, 10)) AS SELECT 1 AS x, 2 AS y",
        "CREATE TABLE sq_scratch.rb_probe PARTITION BY \
         RANGE_BUCKET(x + 1, GENERATE_ARRAY(0, 100, 10)) AS SELECT 1 AS x",
        "CREATE MATERIALIZED VIEW sq_scratch.mv PARTITION BY \
         RANGE_BUCKET(id, GENERATE_ARRAY(0, id, 10)) AS SELECT id FROM sq_scratch.gt_person",
    ];
    assert_product_restrictions(&ctas.map(|sql| (sql, CTAS_PARTITION)));
}

#[test]
fn supported_partition_shapes_resolve() {
    assert_resolves(&[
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
    ]);
}

#[test]
fn ddl_schema_rules_are_refused_unpositioned() {
    assert_product_restrictions(&[
        (
            "CREATE TABLE t (a DATE, b DATE) PARTITION BY a, b",
            "Only a single PARTITION BY expression is supported but found 2",
        ),
        (
            "CREATE TABLE t (a INT64) OPTIONS(require_partition_filter=true)",
            "require_partition_filter value in table OPTIONS is only supported for a CREATE \
             TABLE statement with a PARTITION BY clause",
        ),
        (
            "CREATE TABLE t OPTIONS(partition_expiration_days=1) AS SELECT 1 AS a",
            "partition_expiration_days value in table OPTIONS is only supported for a CREATE \
             TABLE statement with a PARTITION BY clause",
        ),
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

#[test]
fn range_partition_values_are_not_folded() {
    // BigQuery folds the GENERATE_ARRAY bounds and judges their values; this analyzer judges
    // their shape only. `GENERATE_ARRAY(0, 100, 0)` is absent: BigQuery answers it with an
    // internal error.
    assert_diverging_replies(&[
        (
            "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
             RANGE_BUCKET(x, GENERATE_ARRAY(0, 100, -10))",
            ACCEPTED_OUTRIGHT,
            "Interval must be larger than 0 for range partition.",
        ),
        (
            "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
             RANGE_BUCKET(x, GENERATE_ARRAY(100, 0, 10))",
            ACCEPTED_OUTRIGHT,
            "End must be larger than start for range partition.",
        ),
        (
            "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
             RANGE_BUCKET(x, GENERATE_ARRAY(100, 0, -10))",
            ACCEPTED_OUTRIGHT,
            "End must be larger than start for range partition.",
        ),
        (
            "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
             RANGE_BUCKET(x, GENERATE_ARRAY(0, 1000000, 1))",
            ACCEPTED_OUTRIGHT,
            "The number of possible partitions for range partitioning is 1000000, exceeding the \
             limit of 10000.",
        ),
        (
            "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
             RANGE_BUCKET(x, GENERATE_ARRAY(0, 9223372036854775807, 1))",
            ACCEPTED_OUTRIGHT,
            "The number of possible partitions for range partitioning is 9223372036854775807, \
             exceeding the limit of 10000.",
        ),
        (
            "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
             RANGE_BUCKET(x, GENERATE_ARRAY(0, NULL, 10))",
            ACCEPTED_OUTRIGHT,
            PARTITION_SHAPE,
        ),
        (
            "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
             RANGE_BUCKET(x, GENERATE_ARRAY(0, CAST(NULL AS INT64), 10))",
            ACCEPTED_OUTRIGHT,
            PARTITION_SHAPE,
        ),
        (
            "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
             RANGE_BUCKET(x, GENERATE_ARRAY(0, DIV(100, 0), 10))",
            ACCEPTED_OUTRIGHT,
            PARTITION_SHAPE,
        ),
    ]);
}

#[test]
fn range_partition_bounds_are_narrower_than_constant_expressions() {
    // BigQuery's bound slot admits only what its folder evaluates at analysis time, without
    // short-circuiting; this analyzer admits any non-volatile constant expression.
    assert_diverging_replies(&[
        (
            "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, LENGTH(SESSION_USER()), 10))",
            ACCEPTED_OUTRIGHT,
            PARTITION_SHAPE,
        ),
        (
            "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, ERROR('x'), 10))",
            ACCEPTED_OUTRIGHT,
            PARTITION_SHAPE,
        ),
        (
            "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, IF(FALSE, LENGTH(SESSION_USER()), 100), 10))",
            ACCEPTED_OUTRIGHT,
            PARTITION_SHAPE,
        ),
        (
            "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, IF(FALSE, ERROR('x'), 100), 10))",
            ACCEPTED_OUTRIGHT,
            PARTITION_SHAPE,
        ),
        (
            "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, 100 + 0 * LENGTH(SESSION_USER()), 10))",
            ACCEPTED_OUTRIGHT,
            PARTITION_SHAPE,
        ),
    ]);
    let declared = AnalyzeOptions::default()
        .with_query_parameters(QueryParameters::named([("p", Type::Int64)]));
    // BigQuery answers PARTITION_SHAPE.
    assert_replies_with(
        &catalog(),
        &declared,
        &[(
            "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
             RANGE_BUCKET(x, GENERATE_ARRAY(0, @p, 10))",
            ACCEPTED_OUTRIGHT,
        )],
        Error::bigquery_string,
    );
    // A bound reading the query's clock folds; one reading SESSION_USER() does not.
    assert_resolves(&[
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
    ]);
    assert_product_restrictions(&[(
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, LENGTH(GENERATE_UUID()), 10))",
        PARTITION_SHAPE,
    )]);
}

#[test]
fn a_function_call_is_constant_but_not_a_range_partition_bound() {
    let catalog = catalog().with_function(StubFunction::new(
        ["sq_bound"],
        vec![UserDefinedFunctionSignature {
            arguments: Vec::new(),
            result_type: Type::Int64,
        }],
    ));
    assert_replies_against(
        &catalog,
        &[
            (
                "CREATE TABLE sq_scratch.rb_probe (x INT64) CLUSTER BY sq_bound()",
                "CLUSTER BY expression must not be constant",
            ),
            (
                "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
                 RANGE_BUCKET(x, GENERATE_ARRAY(sq_bound(), 100, 10))",
                PARTITION_SHAPE,
            ),
        ],
        message,
    );
}

#[test]
fn unported_partition_refusals_are_accepted() {
    // The materialized view rule turns on whether the base table is partitioned, which
    // `SimpleTable` does not model.
    assert_diverging_replies(&[
        (
            "CREATE MATERIALIZED VIEW sq_scratch.mv PARTITION BY \
             RANGE_BUCKET(id, GENERATE_ARRAY(0, 100, 10)) AS SELECT id FROM sq_scratch.gt_person",
            ACCEPTED_OUTRIGHT,
            "Partitioned incremental materialized view must be created on top of partitioned \
             managed storage base table.",
        ),
        (
            "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
             RANGE_BUCKET(x, GENERATE_ARRAY(0, 100, 10)) OPTIONS(partition_expiration_days = 1)",
            ACCEPTED_OUTRIGHT,
            "partition_expiration_days in table OPTIONS is only supported for time partitioned \
             tables.",
        ),
    ]);
}

#[test]
fn an_alter_foreign_key_cannot_reference_its_own_table() {
    const SELF_REFERENCE: &str =
        "ALTER TABLE self_ref ADD FOREIGN KEY (x) REFERENCES self_ref(x) NOT ENFORCED";
    let catalog = SimpleCatalog::new()
        .with_table(
            SimpleTable::new("self_ref", vec![Column::new("x", Type::Int64)])
                .with_primary_key(vec![0]),
        )
        .with_table(SimpleTable::new(
            "no_stated_key",
            vec![Column::new("x", Type::Int64)],
        ));
    assert_eq!(
        rejected_against(&catalog, SELF_REFERENCE).analysis_kind(),
        Some(AnalysisKind::ProductRestriction)
    );
    // The rule stands down beside a foreign key it cannot judge, and CREATE is outside it.
    assert_replies_against(
        &catalog,
        &[
            (
                SELF_REFERENCE,
                "Foreign key constraints cannot reference the table itself.",
            ),
            (
                "ALTER TABLE self_ref \
                 ADD FOREIGN KEY (x) REFERENCES no_stated_key(x) NOT ENFORCED, \
                 ADD FOREIGN KEY (x) REFERENCES self_ref(x) NOT ENFORCED",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "ALTER TABLE self_ref \
                 ADD FOREIGN KEY (x) REFERENCES self_ref(x) NOT ENFORCED, \
                 ADD FOREIGN KEY (x) REFERENCES no_stated_key(x) NOT ENFORCED",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "CREATE TABLE self_ref (x INT64, FOREIGN KEY (x) REFERENCES self_ref(x) NOT \
                 ENFORCED)",
                ACCEPTED_OUTRIGHT,
            ),
        ],
        Error::bigquery_string,
    );
}

#[test]
fn duplicate_option_names_are_refused() {
    assert_product_restrictions(&[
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
    ]);
}

#[test]
fn alter_schema_admits_its_own_option_set() {
    // BigQuery answers four admitted names with a complaint about the value, which only a site
    // admitting the name reaches. Unlike CREATE SCHEMA, ALTER SCHEMA admits failover_reservation
    // and primary_replica and calls replica_kms_key an unknown option.
    assert_resolves(&[
        "ALTER SCHEMA sq_scratch SET OPTIONS(default_kms_key_name = 'k')",
        "ALTER SCHEMA sq_scratch SET OPTIONS(default_partition_expiration_days = 3.0)",
        "ALTER SCHEMA sq_scratch SET OPTIONS(default_rounding_mode = 'ROUND_HALF_EVEN')",
        "ALTER SCHEMA sq_scratch SET OPTIONS(default_table_expiration_days = 3.0)",
        "ALTER SCHEMA sq_scratch SET OPTIONS(description = 'x')",
        "ALTER SCHEMA sq_scratch SET OPTIONS(failover_reservation = 'r')",
        "ALTER SCHEMA sq_scratch SET OPTIONS(friendly_name = 'f')",
        "ALTER SCHEMA sq_scratch SET OPTIONS(is_case_insensitive = true)",
        "ALTER SCHEMA sq_scratch SET OPTIONS(labels = [('k', 'v')])",
        "ALTER SCHEMA sq_scratch SET OPTIONS(max_time_travel_hours = 48)",
        "ALTER SCHEMA sq_scratch SET OPTIONS(primary_replica = 'r')",
        "ALTER SCHEMA sq_scratch SET OPTIONS(storage_billing_model = 'LOGICAL')",
        "ALTER SCHEMA sq_scratch SET OPTIONS(tags = [('k', 'v')])",
    ]);
    assert_product_restrictions(&[
        (
            "ALTER SCHEMA sq_scratch SET OPTIONS(location = 'EU')",
            "Unknown option: location",
        ),
        (
            "ALTER SCHEMA sq_scratch SET OPTIONS(replica_kms_key = 'k')",
            "Unknown option: replica_kms_key",
        ),
        (
            "ALTER SCHEMA sq_scratch SET OPTIONS(use_longest_match = true)",
            "Unsupported option 'use_longest_match' in schema OPTIONS",
        ),
    ]);
}

#[test]
fn alter_schema_option_refusals_rank_location_first() {
    // Then a repeated name, use_longest_match, replica_kms_key and the one-action rule.
    // At BigQuery, location even outranks the dataset lookup.
    assert_service_replies(&[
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
    ]);
}

#[test]
fn computed_schema_option_values_are_unsupported() {
    super::assert_unsupported(&[
        "CREATE SCHEMA s OPTIONS(labels = IF(TRUE, [('a', 'b')], NULL), max_time_travel_hours = 1)",
        "CREATE SCHEMA s OPTIONS(max_time_travel_hours = 1 + 0)",
        "CREATE SCHEMA s OPTIONS(default_table_expiration_days = 1 / 48)",
        "ALTER SCHEMA s SET OPTIONS(storage_billing_model = CONCAT('x', ''))",
    ]);
}

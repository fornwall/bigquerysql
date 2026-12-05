use super::{
    assert_messages, assert_product_restrictions, assert_resolves, assert_service_replies, err,
};
use bigquerysql::AnalysisKind;

#[test]
fn table_option_rules_answer_in_one_left_to_right_scan() {
    assert_messages(&[
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(description='x', \
             description='y', use_longest_match=true)",
            "'description' is specified more than once in table OPTIONS",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(description='x', \
             use_longest_match=true, description='y')",
            "Unsupported option 'use_longest_match' in table OPTIONS",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(use_longest_match=true, \
             description='x', description='y')",
            "Unsupported option 'use_longest_match' in table OPTIONS",
        ),
        (
            "CREATE TABLE t1 (a INT64, FOREIGN KEY(a) REFERENCES t(x) NOT ENFORCED \
             OPTIONS(description='x'), PRIMARY KEY(a) NOT ENFORCED OPTIONS(description='x'))",
            "Primary key options are not supported",
        ),
        (
            "CREATE TABLE t1 (a INT64, FOREIGN KEY(a) REFERENCES t(x) NOT ENFORCED \
             OPTIONS(description='x')) OPTIONS(use_longest_match=true)",
            "Options are not supported for FOREIGN KEY",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64 OPTIONS(kms_key_name='x')) \
             OPTIONS(use_longest_match=true)",
            "Unsupported option 'use_longest_match' in table OPTIONS",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64 OPTIONS(kms_key_name='x')) \
             OPTIONS(description='x', description='y')",
            "'description' is specified more than once in table OPTIONS",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64 OPTIONS(kms_key_name='x'), b INT64, c \
             INT64 OPTIONS(labels=[('a','b')]))",
            "Unsupported option 'labels' in OPTIONS for field c",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64 OPTIONS(kms_key_name='x'), b INT64 \
             OPTIONS(labels=[('a','b')]), c INT64)",
            "Unsupported option 'labels' in OPTIONS for field b",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64 OPTIONS(labels=[('a','b')], \
             kms_key_name='x'))",
            "Unsupported option 'labels' in OPTIONS for field a",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a STRUCT<b INT64 \
             OPTIONS(labels=[('a','b')])> OPTIONS(kms_key_name='x'))",
            "Unsupported option 'kms_key_name' in OPTIONS for field a",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a STRUCT<b INT64 OPTIONS(kms_key_name='x'), c \
             INT64 OPTIONS(labels=[('a','b')])>)",
            "Unsupported option 'labels' in OPTIONS for field a.c",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a ARRAY<INT64>) CLUSTER BY a \
             OPTIONS(use_longest_match=true)",
            "CLUSTER BY columns may only have simple types, but column a has type ARRAY<INT64>",
        ),
    ]);
    assert_service_replies(&[(
        "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(zzz_nope = 1, zzz_nope = 2)",
        "Unknown option: zzz_nope at [1:56]",
    )]);
}

#[test]
fn create_or_replace_schema_is_refused() {
    assert_service_replies(&[
        (
            "CREATE OR REPLACE SCHEMA sq_scratch_probe_zz",
            "OR REPLACE is not allowed with CREATE SCHEMA. at [1:1]",
        ),
        (
            "  CREATE OR REPLACE SCHEMA sq_scratch_probe_zz",
            "OR REPLACE is not allowed with CREATE SCHEMA. at [1:3]",
        ),
        (
            "CREATE OR REPLACE SCHEMA IF NOT EXISTS sq_scratch_probe_zz",
            "OR REPLACE is not allowed with CREATE SCHEMA. at [1:1]",
        ),
        (
            "CREATE OR REPLACE SCHEMA sq_scratch_probe_zz OPTIONS(zzz_not_an_option = 1)",
            "OR REPLACE is not allowed with CREATE SCHEMA. at [1:1]",
        ),
    ]);
    assert_resolves(&[
        "CREATE SCHEMA IF NOT EXISTS sq_scratch_probe_zz",
        "CREATE OR REPLACE TABLE sq_scratch.opt_probe_zz (a INT64)",
        "CREATE OR REPLACE VIEW sq_scratch.opt_probe_vzz AS SELECT 1 AS a",
    ]);
}

#[test]
fn analytic_distinct_refusal_yields_to_an_unanswered_foreign_key() {
    assert_resolves(&[
        "CREATE TABLE t1 (x INT64, y INT64, a INT64, FOREIGN KEY (a) REFERENCES t(x) NOT \
         ENFORCED) AS SELECT 1 AS x, BIT_AND(DISTINCT n) OVER () AS y, 1 AS a FROM UNNEST([1,2]) \
         AS n",
        "CREATE TABLE t1 (x INT64, y INT64, a INT64 REFERENCES t(x) NOT ENFORCED) AS SELECT 1 AS \
         x, BIT_AND(DISTINCT n) OVER () AS y, 1 AS a FROM UNNEST([1,2]) AS n",
        "CREATE TABLE t1 (x INT64, y INT64, a INT64, b STRING, FOREIGN KEY (a, b) REFERENCES \
         `sq_scratch.pk_t`(id, sub) NOT ENFORCED, FOREIGN KEY (a) REFERENCES t(x) NOT ENFORCED) \
         AS SELECT 1 AS x, BIT_AND(DISTINCT n) OVER () AS y, 1 AS a, 'z' AS b FROM \
         UNNEST([1,2]) AS n",
    ]);
    assert_messages(&[
        (
            "CREATE TABLE t1 (x INT64, y INT64, a INT64, b STRING, FOREIGN KEY (a, b) REFERENCES \
             `sq_scratch.pk_t`(id, sub) NOT ENFORCED) AS SELECT 1 AS x, BIT_AND(DISTINCT n) OVER \
             () AS y, 1 AS a, 'z' AS b FROM UNNEST([1,2]) AS n",
            "Analytic function bit_and does not support DISTINCT.",
        ),
        (
            "CREATE TABLE t1 (x INT64, y INT64) AS SELECT 1 AS x, BIT_AND(DISTINCT n) OVER () AS \
             y FROM UNNEST([1,2]) AS n",
            "Analytic function bit_and does not support DISTINCT.",
        ),
        (
            "CREATE TABLE t1 (x INT64, y INT64, a INT64, FOREIGN KEY (a) REFERENCES \
             `sq_scratch.pk_t`(id) NOT ENFORCED) AS SELECT 1 AS x, BIT_AND(DISTINCT n) OVER () \
             AS y, 1 AS a FROM UNNEST([1,2]) AS n",
            "Foreign Key constraint references 1 column, but the referenced table \
             sq_scratch.pk_t has 2 primary keys",
        ),
        (
            "CREATE TABLE t1 (x INT64, y INT64, a INT64, FOREIGN KEY (a) REFERENCES t(x)) AS \
             SELECT 1 AS x, BIT_AND(DISTINCT n) OVER () AS y, 1 AS a FROM UNNEST([1,2]) AS n",
            "Enforcement of foreign keys is not supported yet",
        ),
    ]);
}

#[test]
fn aggregate_refusals_yield_to_an_unanswered_foreign_key() {
    assert_resolves(&[
        "CREATE TABLE t1 (x INT64, a INT64, FOREIGN KEY (a) REFERENCES t(x) NOT ENFORCED) AS \
         SELECT SAFE.SUM(n) AS x, 1 AS a FROM UNNEST([1,2]) AS n",
        "CREATE TABLE t1 (x INT64, a INT64, FOREIGN KEY (a) REFERENCES t(x) NOT ENFORCED) AS \
         SELECT COUNT(DISTINCT [n]) AS x, 1 AS a FROM UNNEST([1,2]) AS n",
    ]);
    assert_messages(&[
        (
            "CREATE TABLE t1 AS SELECT SAFE.SUM(n) AS x FROM UNNEST([1,2]) AS n",
            "SAFE is unsupported with aggregate function sum",
        ),
        (
            "CREATE TABLE t1 AS SELECT COUNT(DISTINCT [n]) AS x FROM UNNEST([1,2]) AS n",
            "Aggregate functions with DISTINCT cannot be used with arguments of type ARRAY",
        ),
    ]);
}

#[test]
fn analytic_distinct_is_refused_by_function_name() {
    let refused = [
        "BIT_AND(DISTINCT x)",
        "BIT_OR(DISTINCT x)",
        "BIT_XOR(DISTINCT x)",
        "COUNTIF(DISTINCT x > 1)",
        "LOGICAL_AND(DISTINCT x > 1)",
        "LOGICAL_OR(DISTINCT x > 1)",
        "STDDEV_POP(DISTINCT x)",
        "STDDEV_SAMP(DISTINCT x)",
        "VAR_POP(DISTINCT x)",
        "VAR_SAMP(DISTINCT x)",
        "STDDEV(DISTINCT x)",
        "VARIANCE(DISTINCT x)",
    ]
    .map(|call| {
        let name = call[..call.find('(').expect("a call")].to_lowercase();
        let sql = format!("SELECT {call} OVER () AS c FROM UNNEST([1,2,3]) AS x");
        (
            sql,
            format!("Analytic function {name} does not support DISTINCT."),
        )
    });
    assert_product_restrictions(&refused);
    assert_resolves(&refused.map(|(sql, _)| sql.replace("DISTINCT ", "")));
    let mut accepted = Vec::new();
    for call in [
        "ANY_VALUE(DISTINCT x)",
        "AVG(DISTINCT x)",
        "COUNT(DISTINCT x)",
        "MAX(DISTINCT x)",
        "MIN(DISTINCT x)",
        "SUM(DISTINCT x)",
    ] {
        for window in ["OVER ()", "OVER (PARTITION BY x)"] {
            accepted.push(format!(
                "SELECT {call} {window} AS c FROM UNNEST([1,2,3]) AS x"
            ));
        }
    }
    assert_resolves(&accepted);
    assert_service_replies(&[
        (
            "SELECT LEAD(DISTINCT x) OVER (ORDER BY x) AS c FROM UNNEST([1,2,3]) AS x",
            "DISTINCT is not allowed for analytic function lead at [1:8]",
        ),
        (
            "SELECT CORR(DISTINCT x, x) OVER () AS c FROM UNNEST([1.0,2.0]) AS x",
            "DISTINCT is not allowed for function CORR at [1:8]",
        ),
    ]);
}

#[test]
fn count_star_distinct_is_refused_in_aggregate_and_analytic_calls() {
    for sql in [
        "SELECT COUNT(DISTINCT *) FROM UNNEST([1])",
        "SELECT COUNT(DISTINCT *) OVER () FROM UNNEST([1])",
    ] {
        let error = err(sql);
        assert_eq!(
            error.bigquery_string(),
            "COUNT(*) cannot be used with DISTINCT at [1:8]",
            "for `{sql}`"
        );
        assert_eq!(
            error.analysis_kind(),
            Some(AnalysisKind::InvalidClause),
            "for `{sql}`"
        );
    }
}

#[test]
fn iceberg_format_options_are_refused_by_name() {
    // `file_format` answers whether it is written first or second.
    assert_product_restrictions(&[
        (
            "CREATE TABLE sq_scratch.ff_x (a INT64) OPTIONS(file_format = 'PARQUET')",
            "file_format is not supported",
        ),
        (
            "CREATE TABLE sq_scratch.ff_x (a INT64) OPTIONS(table_format = 'ICEBERG')",
            "table_format is not supported",
        ),
        (
            "CREATE TABLE sq_scratch.ff_x (a INT64) OPTIONS(file_format = 'PARQUET', \
             table_format = 'ICEBERG')",
            "file_format is not supported",
        ),
        (
            "CREATE TABLE sq_scratch.ff_x (a INT64) OPTIONS(table_format = 'ICEBERG', \
             file_format = 'PARQUET')",
            "file_format is not supported",
        ),
        (
            "CREATE TABLE sq_scratch.ff_x OPTIONS(file_format = 'PARQUET') AS SELECT 1 AS a",
            "file_format is not supported",
        ),
        (
            "CREATE TABLE sq_scratch.ff_x OPTIONS(table_format = 'ICEBERG') AS SELECT 1 AS a",
            "table_format is not supported",
        ),
        (
            "ALTER TABLE sq_scratch.ff_x SET OPTIONS(file_format = 'PARQUET')",
            "file_format is not supported",
        ),
        (
            "ALTER TABLE sq_scratch.ff_x SET OPTIONS(table_format = 'ICEBERG')",
            "table_format is not supported",
        ),
    ]);
}

#[test]
fn other_table_option_rules_outrank_the_iceberg_format_refusal() {
    // Each pair holds in both written orders.
    assert_service_replies(&[
        (
            "CREATE TABLE sq_scratch.ff_x (a INT64) OPTIONS(use_longest_match = true, \
                 file_format = 'PARQUET')",
            "Unsupported option 'use_longest_match' in table OPTIONS",
        ),
        (
            "CREATE TABLE sq_scratch.ff_x (a INT64) OPTIONS(file_format = 'PARQUET', \
                 use_longest_match = true)",
            "Unsupported option 'use_longest_match' in table OPTIONS",
        ),
        (
            "CREATE TABLE sq_scratch.ff_x (a INT64) OPTIONS(require_partition_filter = true, \
                 file_format = 'PARQUET')",
            "require_partition_filter value in table OPTIONS is only supported for a CREATE \
                 TABLE statement with a PARTITION BY clause",
        ),
        (
            "CREATE TABLE sq_scratch.ff_x (a INT64) OPTIONS(file_format = 'PARQUET', \
                 require_partition_filter = true)",
            "require_partition_filter value in table OPTIONS is only supported for a CREATE \
                 TABLE statement with a PARTITION BY clause",
        ),
        (
            "CREATE TABLE sq_scratch.ff_x (a INT64) OPTIONS(file_format = 'PARQUET', \
                 expiration_timestamp = (SELECT CURRENT_TIMESTAMP()))",
            "Expected constant expression but found unsupported statement or clause; failed to \
                 evaluate 'expiration_timestamp' in table OPTIONS",
        ),
        (
            "CREATE TABLE sq_scratch.ff_x (a INT64) OPTIONS(file_format = 1)",
            "Expected type STRING; found INT64; failed to set 'file_format' in OPTIONS() at \
                 [1:62]",
        ),
        (
            "CREATE TABLE sq_scratch.ff_x (a INT64) OPTIONS(file_format = 'PARQUET', \
                 nosuchtableoption = 1)",
            "Unknown option: nosuchtableoption at [1:73]",
        ),
        (
            "CREATE TABLE sq_scratch.ff_x (a STRING OPTIONS(file_format = 'x')) \
                 OPTIONS(table_format = 'ICEBERG')",
            "table_format is not supported",
        ),
    ]);
}

#[test]
fn with_connection_tables_admit_iceberg_format_options() {
    // WITH CONNECTION moves the table onto BigQuery's BigLake path, which refuses neither option.
    assert_resolves(&[
        "CREATE TABLE sq_scratch.ice (a INT64) WITH CONNECTION sq_scratch.conn \
         OPTIONS(file_format = 'PARQUET', table_format = 'ICEBERG', storage_uri = 'gs://b/')",
        "CREATE TABLE sq_scratch.ice (a INT64) WITH CONNECTION sq_scratch.conn \
         OPTIONS(file_format = 'PARQUET')",
        "CREATE TABLE sq_scratch.ice (a INT64) WITH CONNECTION sq_scratch.conn \
         OPTIONS(table_format = 'ICEBERG')",
        "CREATE TABLE sq_scratch.ice WITH CONNECTION sq_scratch.conn \
         OPTIONS(table_format = 'ICEBERG') AS SELECT 1 AS a",
    ]);
}

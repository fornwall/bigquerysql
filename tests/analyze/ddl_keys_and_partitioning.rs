use super::{assert_analysis_messages, err, resolved};
use bigquerysql::analyze;
use bigquerysql::{Column, Error, SimpleCatalog, SimpleTable, Type};

#[test]
fn create_table_resolves_its_primary_and_foreign_keys() {
    assert_eq!(
        err("CREATE TABLE t1 (c1 INT64, c2 STRING, PRIMARY KEY (C1))").message(),
        "Enforcement of primary keys is not supported",
        "the resolver builds the enforced primary key; BigQuery refuses it",
    );
    assert!(
        resolved(
            "CREATE TABLE t1 (a INT64, FOREIGN KEY (a) REFERENCES KeyValue (Key) NOT ENFORCED)"
        )
        .contains(
            "foreign_key: [a] REFERENCES KeyValue [0] MATCH SIMPLE ON UPDATE NO_ACTION ON \
                 DELETE NO_ACTION NOT ENFORCED"
        ),
        "an unenforced foreign key with defaulted match and actions is the shape BigQuery keeps",
    );
    assert_eq!(
        err("CREATE TABLE t1 (a INT64, FOREIGN KEY (a) REFERENCES KeyValue (Key))").message(),
        "Enforcement of foreign keys is not supported yet",
        "a foreign key defaults to ENFORCED, which BigQuery has no support for",
    );
    assert_eq!(
        err("CREATE TABLE t1 (x INT64, PRIMARY KEY() NOT ENFORCED)").message(),
        "Primary key constraints must at least have one column.",
        "the resolver builds an empty column_offset_list; BigQuery refuses it",
    );
    assert!(
        resolved("CREATE TABLE t1 (x INT64, PRIMARY KEY(x) NOT ENFORCED)")
            .contains("primary_key: [x] NOT ENFORCED"),
    );
    assert_eq!(
        err(
            "CREATE TABLE t1 (a INT64, b STRING, FOREIGN KEY (a, b) REFERENCES KeyValue \
             (Key, Value) MATCH FULL ON UPDATE CASCADE NOT ENFORCED)"
        )
        .message(),
        "MATCH is not supported for FOREIGN KEY",
        "MATCH and ON UPDATE resolve into the foreign key, and BigQuery refuses MATCH first",
    );
}

#[test]
fn a_foreign_key_over_a_type_without_equality_names_the_referencing_column() {
    let at = |sql: &str| err(sql).upstream_string();
    for (sql, column) in [
        (
            "CREATE TABLE tt (x GEOGRAPHY, FOREIGN KEY (x) REFERENCES GeographyTable (geo1))",
            44,
        ),
        (
            "CREATE TABLE tt (x GEOGRAPHY REFERENCES GeographyTable (geo1))",
            18,
        ),
        (
            "CREATE TABLE tt (x JSON, FOREIGN KEY (x) REFERENCES JSONTable (json_col))",
            39,
        ),
    ] {
        assert_eq!(
            at(sql),
            format!(
                "ERROR: The type of the referencing column x does not support equality ('=') and \
                 therefore is not compatible with foreign keys [at 1:{column}]"
            ),
            "for `{sql}`"
        );
    }
    assert_eq!(
        at("CREATE TABLE tt (x STRING, FOREIGN KEY (x) REFERENCES KeyValue (Key))"),
        "ERROR: Referenced column Key from KeyValue is not compatible with the referencing \
         column x [at 1:65]"
    );
    let narrow = SimpleCatalog::new().with_table(SimpleTable::new(
        "narrow",
        vec![Column::new("u64", Type::Uint64)],
    ));
    let dump = analyze(
        "CREATE TABLE tt (x INT64, FOREIGN KEY (x) REFERENCES narrow (u64) NOT ENFORCED)",
        &narrow,
    )
    .expect("INT64 and UINT64 are compatible per type, having no common supertype")
    .into_statement()
    .debug_string();
    assert!(
        dump.contains("foreign_key: [x] REFERENCES narrow [0]"),
        "{dump}"
    );
    assert!(
        resolved(
            "CREATE TABLE tt (x FLOAT64, FOREIGN KEY (x) REFERENCES KeyValue (Key) NOT ENFORCED)"
        )
        .contains("foreign_key: [x] REFERENCES KeyValue [0]")
    );
    assert!(
        err("CREATE TABLE tt (x GEOGRAPHY, FOREIGN KEY (x) REFERENCES GeographyTable (geo2))")
            .to_string()
            .contains("does not support equality")
    );
}

#[test]
fn a_volatile_call_is_not_a_constant_partitioning_expression() {
    let volatile_partition = err("CREATE TABLE tt (x INT64) PARTITION BY CAST(RAND() AS INT64)");
    assert!(
        volatile_partition
            .message()
            .starts_with("PARTITION BY expression must be _PARTITIONDATE"),
        "a volatile call never folds to a constant, so it clears the must-not-be-constant \
         gate and BigQuery's partitioning shape rule is what refuses it: {volatile_partition:?}"
    );
    let volatile = err("CREATE TABLE tt (x INT64) CLUSTER BY CAST(RAND() + 1 AS INT64)");
    assert_eq!(
        volatile.message(),
        "Entries in the CLUSTER BY clause must be column names"
    );
    assert_eq!(volatile.span(), None);
}

#[test]
fn a_bare_identifier_option_value_becomes_a_string_literal() {
    for (sql, at_position) in [
        (
            "CREATE TABLE tt (x INT64) OPTIONS (description = (abc))",
            51,
        ),
        (
            "CREATE TABLE tt (x INT64) OPTIONS (description = abc.def)",
            50,
        ),
    ] {
        assert_eq!(
            err(sql).upstream_string(),
            format!("ERROR: Unrecognized name: abc [at 1:{at_position}]"),
            "for `{sql}`"
        );
    }
    assert!(
        resolved("CREATE TABLE tt (x INT64 OPTIONS(description = abc))")
            .contains("description := Literal(String(\"abc\")) [STRING]")
    );
}

#[test]
fn a_keyword_statement_type_keeps_its_case_mid_sentence() {
    for (sql, word) in [
        (
            "CREATE TABLE tt (PRIMARY KEY (x)) AS SELECT 1 AS x",
            "Primary key",
        ),
        (
            "CREATE TABLE tt (FOREIGN KEY (x) REFERENCES KeyValue (Key)) AS SELECT 1 AS x",
            "Foreign key",
        ),
    ] {
        assert_eq!(
            err(sql).upstream_string(),
            format!(
                "ERROR: {word} definition is only allowed with explicit column definitions in \
                 CREATE TABLE AS SELECT [at 1:1]"
            ),
            "for `{sql}`"
        );
    }
}

#[test]
fn a_partitioning_expression_may_not_read_a_table() {
    assert_analysis_messages(&[
        (
            "CREATE TABLE t1 (c1 INT64) PARTITION BY (SELECT Key FROM KeyValue)",
            "PARTITION BY expression cannot contain a table scan",
        ),
        (
            "CREATE TABLE t1 (c1 INT64) CLUSTER BY (SELECT Key FROM KeyValue)",
            "CLUSTER BY expression cannot contain a table scan",
        ),
        (
            "CREATE TABLE t1 (c1 INT64) PARTITION BY (SELECT c1 FROM t1)",
            "PARTITION BY expression cannot contain a table scan",
        ),
        (
            "CREATE TABLE t1 (c1 INT64) PARTITION BY c1 + (SELECT Key FROM KeyValue)",
            "PARTITION BY expression cannot contain a table scan",
        ),
        (
            "CREATE TABLE t1 (c1 INT64) PARTITION BY (SELECT (SELECT Key FROM KeyValue))",
            "PARTITION BY expression cannot contain a table scan",
        ),
        (
            "CREATE TABLE t1 PARTITION BY (SELECT k FROM q) \
             AS (WITH q AS (SELECT 1 AS k) SELECT k AS c1 FROM q)",
            "PARTITION BY expression cannot contain a table scan",
        ),
    ]);
    assert!(
        err("CREATE TABLE t1 (c1 INT64) PARTITION BY (WITH q AS (SELECT 1 AS k) SELECT k FROM q)")
            .upstream_string()
            .contains("PARTITION BY expression must be"),
        "a scan-free subquery is still not one of the shapes BigQuery lists",
    );
}

#[test]
fn leaving_a_nested_partitioning_scope_restores_the_enclosing_one() {
    const INTERNAL: &str = "An internal error occurred and the request could not be completed. \
                            ... Error: 80038528";
    for (sql, message, service) in [
        (
            "CREATE TABLE t1 (c1 INT64) PARTITION BY (SELECT s.z FROM (SELECT 2 AS z) AS s \
             TABLESAMPLE RESERVOIR (1 ROWS), KeyValue)",
            "PARTITION BY expression cannot contain a table scan",
            "PARTITION BY expression cannot contain a table scan at [1:151]",
        ),
        (
            "CREATE TABLE t1 (c1 INT64) PARTITION BY (SELECT s.z FROM (SELECT 2 AS z) AS s \
             TABLESAMPLE RESERVOIR (1 ROWS PARTITION BY s.z), KeyValue)",
            "PARTITION BY expression cannot contain a table scan",
            INTERNAL,
        ),
        (
            "CREATE TABLE t1 (c1 INT64) CLUSTER BY (SELECT s.z FROM (SELECT 2 AS z) AS s \
             TABLESAMPLE RESERVOIR (1 ROWS PARTITION BY s.z), KeyValue)",
            "CLUSTER BY expression cannot contain a table scan",
            INTERNAL,
        ),
    ] {
        let Error::Analysis { message: got, .. } = err(sql) else {
            panic!("expected an analysis error for `{sql}`");
        };
        assert_eq!(
            got, message,
            "`TABLESAMPLE ... PARTITION BY` is a second partitioning scope nested inside an \
             enclosing one; row one is row two with the inner PARTITION BY removed, so the two \
             must answer identically. Clearing the enclosing clause name loses the sentence in \
             row two, and restoring the inner clause rather than the enclosing one loses \
             `CLUSTER BY` in row three. The live service answers this row `{service}` (dry run \
             2026-07-31, asked with `t1` and `KeyValue` replaced by \
             `bigquerytest-503519.sq_scratch.{{h35_probe,pk_t}}`). For `{sql}`"
        );
    }
    let sibling_of_a_sampled_scan = "SELECT * FROM (SELECT 1 AS z) AS s \
                                     TABLESAMPLE RESERVOIR (1 ROWS PARTITION BY s.z), KeyValue";
    let Error::Analysis { message, .. } = err(sibling_of_a_sampled_scan) else {
        panic!("expected an analysis error for `{sibling_of_a_sampled_scan}`");
    };
    assert!(
        !message.contains("cannot contain a table scan"),
        "`KeyValue` is a sibling FROM operand of the sampled scan, outside the TABLESAMPLE \
         PARTITION BY expression, so no partitioning rule reaches it; a version that kept the \
         clause set would refuse this scan. The service answers `Unsupported sampling method \
         RESERVOIR for TABLESAMPLE.` (dry run 2026-07-31, asked with `KeyValue` replaced by \
         `bigquerytest-503519.sq_scratch.pk_t`). Got `{message}`"
    );
}

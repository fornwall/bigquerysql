use super::{
    assert_analysis_messages, assert_resolves, assert_service_replies,
    assert_service_replies_with_evidence, assert_upstream_replies, catalog, err, resolved,
};
use bigquerysql::AnalysisKind;
use bigquerysql::analyze;

#[test]
fn a_declared_type_the_query_only_coerces_to_gets_a_create_as_cast_projection() {
    assert_eq!(
        resolved("CREATE TABLE t1 (x FLOAT64) AS SELECT 1 AS x"),
        "\
CreateTableAsSelectStmt
  name_path: t1
  ColumnDefinition x [FLOAT64] := t1.x#1
  output_columns:
    x := $create_as_cast.x#3 [FLOAT64]
  query:
    ProjectScan [$create_as_cast.x#3]
      x#3 := Literal(Float64(1.0)) [FLOAT64]
      ProjectScan [$create_as.x#2]
        x#2 := Literal(Int64(1)) [INT64]
        SingleRowScan
",
        "the wrapper column takes the query column's name and a fresh id spent after the \
         query's, and a literal is converted in place rather than wrapped in a Cast. Real \
         BigQuery accepts this (dry run 2026-08-02 as `CREATE TABLE sq_scratch.cac_a \
         (x FLOAT64) AS SELECT 1 AS x`)",
    );
    assert_eq!(
        resolved("CREATE TABLE t1 (x STRING) AS SELECT NULL AS x"),
        "\
CreateTableAsSelectStmt
  name_path: t1
  ColumnDefinition x [STRING] := t1.x#1
  output_columns:
    x := $create_as_cast.x#3 [STRING]
  query:
    ProjectScan [$create_as_cast.x#3]
      x#3 := Literal(Null) [STRING]
      ProjectScan [$create_as.x#2]
        x#2 := Literal(Null) [INT64]
        SingleRowScan
",
        "an untyped NULL reaches the wrapper as an INT64 literal and is retyped rather than \
         cast. Real BigQuery accepts it (dry run 2026-08-02 as `CREATE TABLE \
         sq_scratch.cac_am (x STRING) AS SELECT NULL AS x`)",
    );
    assert_eq!(
        resolved("CREATE TABLE t1 (x STRUCT<a INT64>) AS SELECT STRUCT(1 AS b) AS x"),
        "\
CreateTableAsSelectStmt
  name_path: t1
  ColumnDefinition x [STRUCT<a INT64>] := t1.x#1
  output_columns:
    x := $create_as_cast.x#3 [STRUCT<a INT64>]
  query:
    ProjectScan [$create_as_cast.x#3]
      x#3 := Literal(Struct([Int64(1)])) [STRUCT<a INT64>]
      ProjectScan [$create_as.x#2]
        x#2 := Literal(Struct([Int64(1)])) [STRUCT<b INT64>]
        SingleRowScan
",
        "field names alone make two STRUCTs unequal, so a rename is a coercion and gets the \
         wrapper. Real BigQuery accepts it (dry run 2026-08-02 as \
         `CREATE TABLE sq_scratch.cac_r (x STRUCT<a INT64>) AS SELECT STRUCT(1 AS b) AS x`)",
    );
}

#[test]
fn the_create_as_cast_wrapper_applies_declared_collation() {
    assert_resolves(&[
        "CREATE TABLE t1 (x ARRAY<STRING COLLATE 'und:ci'>) AS SELECT [] AS x",
        "CREATE TABLE t1 (x STRING COLLATE 'und:ci', y FLOAT64) AS SELECT 'a' AS x, 1 AS y",
        "CREATE TABLE t1 (x STRING, y FLOAT64) AS SELECT COLLATE('a', 'und:ci') AS x, 1 AS y",
    ]);
}

#[test]
fn identifier_comparison_folds_ascii_only_the_way_the_service_does() {
    assert_upstream_replies(&[
        (
            "CREATE TABLE t1 (`ôA` INT64, `ôa` INT64)",
            "ERROR: Duplicate column name ôa in CREATE TABLE [at 1:30]",
        ),
        (
            "CREATE TABLE t1 (a INT64, A INT64)",
            "ERROR: Duplicate column name A in CREATE TABLE [at 1:27]",
        ),
        (
            "WITH t AS (SELECT 1 AS `Ô`) SELECT `ô` FROM t",
            "ERROR: Unrecognized name: `ô` [at 1:36]",
        ),
        (
            "SELECT s.`ô` FROM (SELECT STRUCT(1 AS `Ô`) AS s)",
            "ERROR: Field name `ô` does not exist in STRUCT<`Ô` INT64> [at 1:10]",
        ),
    ]);

    assert_service_replies_with_evidence(
        &[
            (
                "CREATE TABLE t1 (`Ô` INT64, `ô` INT64)",
                "Field ô already exists in schema",
            ),
            (
                "CREATE TABLE t1 (`Ôa` INT64, `ôa` INT64)",
                "Field ôa already exists in schema",
            ),
        ],
        "the analyzer's positioned duplicate-column rule folds ASCII only and passes the pair, \
         and the stored schema's own rule, folding Unicode case, refuses it unpositioned (a dry \
         run of `CREATE TABLE sq_scratch.b_cl_probe (`Ô` INT64, `ô` INT64)`)",
    );
    assert_resolves(&[
        "SELECT 1 AS `Ô`, 2 AS `ô`",
        "WITH t AS (SELECT 1 AS `Ô`) SELECT `Ô` FROM t",
        "WITH t AS (SELECT 1 AS `ôA`) SELECT `ôa` FROM t",
    ]);
}

#[test]
fn create_table_analysis_errors_are_upstreams() {
    assert_analysis_messages(&[
        ("CREATE TABLE t1", "No column definitions in CREATE TABLE"),
        (
            "CREATE TABLE t1 (aaA INT64, Aaa STRING)",
            "Duplicate column name Aaa in CREATE TABLE",
        ),
        ("CREATE TABLE t1 (a, b STRING)", "Column must have a type"),
        (
            "CREATE TABLE t1 (a INT64, PRIMARY KEY(nope))",
            "Unsupported primary key column nope either does not exist or is a pseudocolumn",
        ),
        (
            "CREATE TABLE t1 (a INT64, PRIMARY KEY(a, a))",
            "Duplicate column a specified in PRIMARY KEY of CREATE TABLE",
        ),
        (
            "CREATE TABLE t1 (a INT64, b INT64, PRIMARY KEY(a), PRIMARY KEY(b))",
            "Multiple PRIMARY KEY definitions found in CREATE TABLE",
        ),
        (
            "CREATE TABLE t1 (a INT64, FOREIGN KEY (nope) REFERENCES KeyValue (Key))",
            "Unsupported foreign key column nope either does not exist or is a pseudocolumn",
        ),
        (
            "CREATE TABLE t1 (a INT64, FOREIGN KEY (a) REFERENCES KeyValue (nope))",
            "Column name nope not found in KeyValue",
        ),
        (
            "CREATE TABLE t1 (a STRING, FOREIGN KEY (a) REFERENCES KeyValue (Key))",
            "Referenced column Key from KeyValue is not compatible with the referencing column a",
        ),
        (
            "CREATE OR REPLACE TABLE IF NOT EXISTS t1 (a INT64)",
            "CREATE TABLE cannot have both OR REPLACE and IF NOT EXISTS",
        ),
        (
            "CREATE PUBLIC TABLE t1 (a INT64)",
            "CREATE TABLE with PUBLIC or PRIVATE modifiers is not supported",
        ),
        (
            "CREATE TABLE t1 (x INT64, y INT64) AS SELECT 1 AS x",
            "The number of columns in the column definition list does not match the number of \
             columns produced by the query",
        ),
        (
            "CREATE TABLE t1 AS SELECT 1",
            "CREATE TABLE columns must be named, but column 1 has no name",
        ),
        (
            "CREATE TABLE t1 AS SELECT 1 AS x, 2 AS x",
            "CREATE TABLE has columns with duplicate name x",
        ),
        (
            "CREATE TABLE t1 (x INT64) PARTITION BY 1",
            "PARTITION BY expression must not be constant",
        ),
        (
            "CREATE TABLE t1 (x FLOAT64) PARTITION BY x",
            "PARTITION BY expression may not be a floating point type",
        ),
        (
            "CREATE TABLE t1 (x INT64) PARTITION BY nope",
            "Unrecognized name: nope",
        ),
        (
            "CREATE TABLE t1 (x INT64) OPTIONS(description += 'a')",
            "Operators '+=' and '-=' are not allowed for option description",
        ),
    ]);
}

#[test]
fn every_options_site_validates_the_name_and_the_value_type() {
    assert_service_replies(&[
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(nosuchoption = 1)",
            "Unknown option: nosuchoption at [1:56]",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(description = 1)",
            "Option description value has type INT64 which cannot be coerced to expected type \
             STRING at [1:70]",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(labels = 'x')",
            "Option labels value has type STRING which cannot be coerced to expected type \
             ARRAY<STRUCT<STRING, STRING>> at [1:65]",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(require_partition_filter = \
             'x')",
            "Option require_partition_filter value has type STRING which cannot be coerced to \
             expected type BOOL at [1:83]",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(partition_expiration_days = \
             'x')",
            "Option partition_expiration_days value has type STRING which cannot be coerced to \
             expected type FLOAT64 at [1:84]",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(max_staleness = 1)",
            "Option max_staleness value has type INT64 which cannot be coerced to expected type \
             INTERVAL at [1:72]",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(kms_key_name = 1)",
            "Expected type STRING; found INT64; failed to set 'kms_key_name' in OPTIONS() at \
             [1:71]",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(storage_uri = 1)",
            "Expected type STRING; found INT64; failed to set 'storage_uri' in OPTIONS() at [1:70]",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz OPTIONS(zzz_not_an_option = 1) AS SELECT \
             zzz_no_such_column",
            "Unknown option: zzz_not_an_option at [1:46]",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64 OPTIONS(nosuchoption = 1))",
            "Unknown option: nosuchoption at [1:55]",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64 OPTIONS(description = 1))",
            "Option description value has type INT64 which cannot be coerced to expected type \
             STRING at [1:69]",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64 OPTIONS(kms_key_name = 1))",
            "Option kms_key_name value has type INT64 which cannot be coerced to expected type \
             STRING at [1:70]",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64, PRIMARY KEY(a) NOT ENFORCED \
             OPTIONS(zzz_not_an_option = 1))",
            "Unknown option: zzz_not_an_option at [1:84]",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64, PRIMARY KEY(a) NOT ENFORCED \
             OPTIONS(kms_key_name = 1))",
            "Option kms_key_name value has type INT64 which cannot be coerced to expected type \
             STRING at [1:99]",
        ),
        (
            "CREATE TABLE tt (a INT64, FOREIGN KEY(a) REFERENCES t(x) NOT ENFORCED \
             OPTIONS(zzz_not_an_option = 1))",
            "Unknown option: zzz_not_an_option at [1:79]",
        ),
        (
            "ALTER TABLE sq_scratch.sweep SET OPTIONS(zzz_not_an_option = 1)",
            "Unknown option: zzz_not_an_option at [1:42]",
        ),
        (
            "ALTER TABLE sq_scratch.sweep SET OPTIONS(description = 1)",
            "Option description value has type INT64 which cannot be coerced to expected type \
             STRING at [1:56]",
        ),
        (
            "ALTER TABLE sq_scratch.sweep SET OPTIONS(expiration_timestamp = 1)",
            "Expected type TIMESTAMP; found INT64; failed to set 'expiration_timestamp' in \
             OPTIONS() at [1:65]",
        ),
        (
            "ALTER TABLE sq_scratch.sweep SET OPTIONS(partition_expiration_days = 'x')",
            "Expected type FLOAT64; found STRING; failed to set 'partition_expiration_days' in \
             OPTIONS() at [1:70]",
        ),
        (
            "CREATE VIEW sq_scratch.opt_probe_vzz OPTIONS(nosuchoption = 1) AS SELECT 1 AS a",
            "Unknown option: nosuchoption at [1:46]",
        ),
        (
            "CREATE VIEW sq_scratch.opt_probe_vzz OPTIONS(kms_key_name = 1) AS SELECT 1 AS a",
            "Unknown option: kms_key_name at [1:46]",
        ),
        (
            "CREATE VIEW sq_scratch.opt_probe_vzz OPTIONS(privacy_policy = 1) AS SELECT 1 AS a",
            "Option privacy_policy value has type INT64 which cannot be coerced to expected type \
             STRING at [1:63]",
        ),
        (
            "CREATE SCHEMA sq_scratch_probe_zz OPTIONS(nosuchoption = 1)",
            "Unknown option: nosuchoption at [1:43]",
        ),
        (
            "CREATE SCHEMA sq_scratch_probe_zz OPTIONS(rounding_mode = 1)",
            "Unknown option: rounding_mode at [1:43]",
        ),
        (
            "CREATE SCHEMA sq_scratch_probe_zz OPTIONS(description = 1)",
            "Option description value has type INT64 which cannot be coerced to expected type \
             STRING at [1:57]",
        ),
        (
            "CREATE SCHEMA sq_scratch_probe_zz OPTIONS(max_time_travel_hours = 'x')",
            "Option max_time_travel_hours value has type STRING which cannot be coerced to \
             expected type INT64 at [1:67]",
        ),
        (
            "CREATE SCHEMA sq_scratch_probe_zz OPTIONS(location = 1)",
            "Expected type STRING; found INT64; failed to set 'location' in OPTIONS() at [1:54]",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(use_longest_match = 1)",
            "Option use_longest_match value has type INT64 which cannot be coerced to expected \
             type BOOL at [1:76]",
        ),
        (
            "CREATE VIEW sq_scratch.opt_probe_vzz OPTIONS(use_longest_match = 1) AS SELECT 1 AS a",
            "Option use_longest_match value has type INT64 which cannot be coerced to expected \
             type BOOL at [1:66]",
        ),
        (
            "CREATE SCHEMA sq_scratch_probe_zz OPTIONS(use_longest_match = 1)",
            "Option use_longest_match value has type INT64 which cannot be coerced to expected \
             type BOOL at [1:63]",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(`no such option` = 1)",
            "Unknown option: `no such option` at [1:56]",
        ),
    ]);
}

#[test]
fn an_option_name_no_site_declares_is_refused_as_an_invalid_clause_argument() {
    for sql in [
        "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(nosuchoption = 1)",
        "CREATE TABLE sq_scratch.opt_probe_zz (a INT64 OPTIONS(nosuchoption = 1))",
        "CREATE VIEW sq_scratch.opt_probe_vzz OPTIONS(nosuchoption = 1) AS SELECT 1 AS a",
        "CREATE SCHEMA sq_scratch_probe_zz OPTIONS(nosuchoption = 1)",
        "ALTER TABLE sq_scratch.sweep SET OPTIONS(zzz_not_an_option = 1)",
    ] {
        assert_eq!(
            err(sql).analysis_kind(),
            Some(AnalysisKind::InvalidClauseArgument),
            "the kind reaches a caller through the public `Error::analysis_kind`: for `{sql}`",
        );
    }
}

#[test]
fn parentheses_turn_a_bare_option_value_from_a_string_into_an_expression() {
    assert!(
        analyze(
            "ALTER TABLE sq_scratch.pk_t SET OPTIONS (description = foo)",
            &catalog()
        )
        .is_ok(),
        "an unparenthesized one-name path is stored as the string \"foo\"; accepted outright \
         (dry run 2026-07-31 against bigquerytest-503519)",
    );
    assert_eq!(
        err("ALTER TABLE sq_scratch.pk_t SET OPTIONS (description = (foo))").bigquery_string(),
        "Unrecognized name: foo at [1:57]",
        "parentheses take the value out of the string reading and into name resolution. The \
         service answered `ALTER TABLE sq_scratch.pk_t SET OPTIONS (description = (foo))` with \
         `Unrecognized name: foo at [1:57]` (dry run 2026-07-31)",
    );
}

#[test]
fn an_option_value_names_its_clause_the_way_upstream_spells_it() {
    assert_service_replies_with_evidence(
        &[
            (
                "ALTER TABLE sq_scratch.pk_t SET OPTIONS (description = CAST(COUNT(*) AS STRING))",
                "Aggregate function COUNT(*) not allowed in option at [1:61]",
            ),
            (
                "ALTER TABLE sq_scratch.pk_t SET OPTIONS (description = \
                 CAST(ROW_NUMBER() OVER () AS STRING))",
                "Analytic function not allowed in option at [1:61]",
            ),
        ],
        "the clause word is `option` in lower case (`hint` for a hint), not `OPTIONS`. \
         The service answered exactly these two sentences (dry runs 2026-07-31 against \
         bigquerytest-503519). For",
    );
}

#[test]
fn a_declared_options_value_of_the_right_type_still_resolves() {
    for sql in [
        "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(description = 'x')",
        "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(description = NULL)",
        "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(description = nosuchname)",
        "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(labels = [('k','v')])",
        "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS()",
        "CREATE TABLE sq_scratch.opt_probe_zz (a NUMERIC OPTIONS(rounding_mode = 'ROUND_HALF_EVEN'))",
        "ALTER TABLE sq_scratch.sweep SET OPTIONS(tags += [('a','b')])",
        "ALTER TABLE sq_scratch.sweep SET OPTIONS(tags -= [('a','b')])",
    ] {
        assert!(
            analyze(sql, &catalog()).is_ok(),
            "should resolve: `{sql}` — every row was answered `ACCEPTS` by the service (dry \
             runs against bigquerytest-503519), the `-=` row asked separately on 2026-07-31"
        );
    }
}

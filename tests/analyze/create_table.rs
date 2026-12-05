use super::{
    ACCEPTED_OUTRIGHT, analyzed, assert_messages, assert_resolves, assert_service_replies,
    assert_upstream_replies, err, resolved,
};
use bigquerysql::AnalysisKind;
use bigquerysql::resolved::Statement;

#[test]
fn a_declared_type_the_query_coerces_to_gets_a_create_as_cast_projection() {
    assert_service_replies(&[
        (
            "CREATE TABLE t1 (x FLOAT64) AS SELECT 1 AS x",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE TABLE t1 (x STRING) AS SELECT NULL AS x",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE TABLE t1 (x STRUCT<a INT64>) AS SELECT STRUCT(1 AS b) AS x",
            ACCEPTED_OUTRIGHT,
        ),
    ]);
    // The wrapper column keeps the query column's name and takes a fresh id; a literal is
    // converted in place rather than wrapped in a Cast.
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
    );
    // An untyped NULL reaches the wrapper as an INT64 literal and is retyped.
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
    );
    // Field names alone make two STRUCTs unequal, so a rename is a coercion.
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
    );
}

#[test]
fn the_create_as_cast_projection_applies_declared_collation() {
    assert_resolves(&[
        "CREATE TABLE t1 (x ARRAY<STRING COLLATE 'und:ci'>) AS SELECT [] AS x",
        "CREATE TABLE t1 (x STRING COLLATE 'und:ci', y FLOAT64) AS SELECT 'a' AS x, 1 AS y",
        "CREATE TABLE t1 (x STRING, y FLOAT64) AS SELECT COLLATE('a', 'und:ci') AS x, 1 AS y",
    ]);
}

#[test]
fn identifiers_compare_folding_ascii_case_only() {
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
    // The stored schema's own rule folds Unicode case and refuses the pair unpositioned.
    assert_service_replies(&[
        (
            "CREATE TABLE t1 (`Ô` INT64, `ô` INT64)",
            "Field ô already exists in schema",
        ),
        (
            "CREATE TABLE t1 (`Ôa` INT64, `ôa` INT64)",
            "Field ôa already exists in schema",
        ),
    ]);
    assert_resolves(&[
        "SELECT 1 AS `Ô`, 2 AS `ô`",
        "WITH t AS (SELECT 1 AS `Ô`) SELECT `Ô` FROM t",
        "WITH t AS (SELECT 1 AS `ôA`) SELECT `ôa` FROM t",
    ]);
}

#[test]
fn create_table_refuses_what_upstream_refuses() {
    assert_messages(&[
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
fn create_table_resolves_its_column_definitions() {
    assert!(resolved("CREATE TABLE a.b.t (x INT64)").contains("a.b.t.x#1"));
    assert!(!resolved("CREATE TABLE t1 (x INT64)").contains("not_null"));
}

#[test]
fn a_column_carries_the_type_parameters_of_itself_and_its_subfields() {
    let accepted = [
        "CREATE TABLE sq_scratch.tp10 (s BIGNUMERIC(5, 2))",
        "CREATE TABLE sq_scratch.tp18 (n BIGNUMERIC(5))",
        "CREATE TABLE sq_scratch.s21 (n NUMERIC(29, 0))",
        "CREATE TABLE sq_scratch.s23 (n NUMERIC(38, 9))",
        "CREATE TABLE sq_scratch.t6 (s STRING(0x5))",
        "CREATE TABLE sq_scratch.q17 (s STRING(10)) AS (SELECT 'abcdefghijklmn' AS s)",
        "CREATE TABLE sq_scratch.rm (n NUMERIC(5, 2) OPTIONS(rounding_mode = 'ROUND_HALF_EVEN'))",
    ];
    assert_service_replies(&accepted.map(|sql| (sql, ACCEPTED_OUTRIGHT)));
    for sql in accepted {
        assert!(resolved(sql).contains("type_parameters: ("), "for `{sql}`");
    }
    // The precision ceiling is the maximum precision plus the scale.
    assert!(
        resolved("CREATE TABLE sq_scratch.s22 (n NUMERIC(35, 9))")
            .contains("(precision=35,scale=9)")
    );
    assert!(!resolved("CREATE TABLE t1 (x STRING)").contains("type_parameters"));
}

#[test]
fn an_external_table_accepts_the_default_connection() {
    // A table-valued function's connection argument refuses `DEFAULT`.
    assert!(
        resolved("CREATE EXTERNAL TABLE et WITH CONNECTION DEFAULT OPTIONS(uris=['gs://b/y'])")
            .contains("connection: $connection_default")
    );
}

#[test]
fn an_external_table_keeps_unmodelled_options_for_execution() {
    for option in ["no_such_option", "skip_leading_rows"] {
        let Statement::CreateExternalTable(create) =
            analyzed(&format!("CREATE EXTERNAL TABLE et OPTIONS({option}=5)"))
        else {
            panic!("expected an external table statement");
        };
        assert_eq!(create.base.option_list.len(), 1);
        assert_eq!(create.base.option_list[0].name, option);
    }
}

#[test]
fn an_external_table_refuses_what_upstream_refuses() {
    assert_messages(&[
        (
            "CREATE EXTERNAL TABLE et LIKE t OPTIONS(uris=['gs://b/y'])",
            "CREATE EXTERNAL TABLE LIKE is not supported",
        ),
        (
            "CREATE OR REPLACE EXTERNAL TABLE IF NOT EXISTS et OPTIONS()",
            "CREATE EXTERNAL TABLE cannot have both OR REPLACE and IF NOT EXISTS",
        ),
        (
            "CREATE PUBLIC EXTERNAL TABLE et OPTIONS()",
            "CREATE EXTERNAL TABLE with PUBLIC or PRIVATE modifiers is not supported",
        ),
        (
            "CREATE EXTERNAL TABLE et (x INT64, x STRING) OPTIONS()",
            "Duplicate column name x in CREATE EXTERNAL TABLE",
        ),
        (
            "CREATE EXTERNAL TABLE et (x INT64) WITH PARTITION COLUMNS (x INT64) OPTIONS()",
            "Duplicate column name x in CREATE EXTERNAL TABLE",
        ),
        (
            "CREATE EXTERNAL TABLE et (x INT64) WITH PARTITION COLUMNS (p INT64 NOT NULL) \
             OPTIONS()",
            "column attributes are unsupported for columns in WITH PARTITION COLUMNS clause",
        ),
        (
            "CREATE EXTERNAL TABLE et (x INT64) WITH PARTITION COLUMNS (p INT64 OPTIONS(d=1)) \
             OPTIONS()",
            "column options are unsupported for columns in WITH PARTITION COLUMNS clause",
        ),
        (
            "CREATE EXTERNAL TABLE et (x INT64) WITH PARTITION COLUMNS (p INT64, PRIMARY KEY (p)) \
             OPTIONS()",
            "PrimaryKey is unsupported",
        ),
        (
            "CREATE EXTERNAL TABLE et (PRIMARY KEY (x)) OPTIONS()",
            "Primary key definition is only allowed with explicit column definitions in CREATE \
             EXTERNAL TABLE",
        ),
        (
            "CREATE EXTERNAL TABLE et WITH CONNECTION nosuch.conn OPTIONS()",
            "Connection not found: nosuch.conn",
        ),
    ]);
}

#[test]
fn a_temp_external_table_is_refused_before_anything_resolves() {
    let cases = [
        "CREATE TEMP EXTERNAL TABLE et OPTIONS(uris=['gs://b/y'])",
        "CREATE TEMPORARY EXTERNAL TABLE a.b.et (x INT64) OPTIONS(uris=['gs://b/y'])",
        "CREATE OR REPLACE TEMP EXTERNAL TABLE IF NOT EXISTS et OPTIONS(uris=['gs://b/y'])",
        "CREATE TEMP EXTERNAL TABLE et LIKE t OPTIONS(uris=['gs://b/y'])",
        "CREATE TEMP EXTERNAL TABLE et (x INT64, x STRING) OPTIONS(uris=['gs://b/y'])",
        "CREATE TEMP EXTERNAL TABLE et (x INT64, PRIMARY KEY(x)) OPTIONS(uris=['gs://b/y'])",
    ];
    assert_service_replies(
        &cases.map(|sql| (sql, "CREATE TEMP EXTERNAL TABLE is not supported at [1:1]")),
    );
    for sql in cases {
        assert_eq!(
            err(sql).analysis_kind(),
            Some(AnalysisKind::ProductRestriction),
            "for `{sql}`"
        );
    }
}

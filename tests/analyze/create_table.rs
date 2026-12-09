use super::{ACCEPTED, analyzed, assert_outcomes, assert_resolves, rejected, resolved};
use bigquerysql::AnalysisKind;
use bigquerysql::ErrorKind;
use bigquerysql::resolved::Statement;

#[test]
fn a_declared_type_the_query_coerces_to_gets_a_create_as_cast_projection() {
    assert_outcomes(&[
        ("CREATE TABLE t1 (x FLOAT64) AS SELECT 1 AS x", ACCEPTED),
        ("CREATE TABLE t1 (x STRING) AS SELECT NULL AS x", ACCEPTED),
        (
            "CREATE TABLE t1 (x STRUCT<a INT64>) AS SELECT STRUCT(1 AS b) AS x",
            ACCEPTED,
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
    assert_outcomes(&[
        (
            "CREATE TABLE t1 (`ôA` INT64, `ôa` INT64)",
            "Duplicate column name ôa in CREATE TABLE at [1:30]",
        ),
        (
            "CREATE TABLE t1 (a INT64, A INT64)",
            "Duplicate column name A in CREATE TABLE at [1:27]",
        ),
        (
            "WITH t AS (SELECT 1 AS `Ô`) SELECT `ô` FROM t",
            "Unrecognized name: `ô` at [1:36]",
        ),
        (
            "SELECT s.`ô` FROM (SELECT STRUCT(1 AS `Ô`) AS s)",
            "Field name `ô` does not exist in STRUCT<`Ô` INT64> at [1:10]",
        ),
    ]);
    // The stored schema's own rule folds Unicode case and refuses the pair unpositioned.
    assert_outcomes(&[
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
fn invalid_table_definitions_are_rejected() {
    assert_outcomes(&[
        (
            "CREATE TABLE t1",
            "No column definitions in CREATE TABLE at [1:1]",
        ),
        (
            "CREATE TABLE t1 (aaA INT64, Aaa STRING)",
            "Duplicate column name Aaa in CREATE TABLE at [1:29]",
        ),
        (
            "CREATE TABLE t1 (a, b STRING)",
            "Column must have a type at [1:19]",
        ),
        (
            "CREATE TABLE t1 (a INT64, PRIMARY KEY(nope))",
            "Unsupported primary key column nope either does not exist or is a pseudocolumn at [1:39]",
        ),
        (
            "CREATE TABLE t1 (a INT64, PRIMARY KEY(a, a))",
            "Duplicate column a specified in PRIMARY KEY of CREATE TABLE at [1:42]",
        ),
        (
            "CREATE TABLE t1 (a INT64, b INT64, PRIMARY KEY(a), PRIMARY KEY(b))",
            "Multiple PRIMARY KEY definitions found in CREATE TABLE at [1:52]",
        ),
        (
            "CREATE TABLE t1 (a INT64, FOREIGN KEY (nope) REFERENCES KeyValue (Key))",
            "Unsupported foreign key column nope either does not exist or is a pseudocolumn at [1:40]",
        ),
        (
            "CREATE TABLE t1 (a INT64, FOREIGN KEY (a) REFERENCES KeyValue (nope))",
            "Column name nope not found in KeyValue at [1:64]",
        ),
        (
            "CREATE TABLE t1 (a STRING, FOREIGN KEY (a) REFERENCES KeyValue (Key))",
            "Referenced column Key from KeyValue is not compatible with the referencing column a at [1:65]",
        ),
        (
            "CREATE OR REPLACE TABLE IF NOT EXISTS t1 (a INT64)",
            "CREATE TABLE cannot have both OR REPLACE and IF NOT EXISTS at [1:1]",
        ),
        (
            "CREATE PUBLIC TABLE t1 (a INT64)",
            "CREATE TABLE with PUBLIC or PRIVATE modifiers is not supported at [1:1]",
        ),
        (
            "CREATE TABLE t1 (x INT64, y INT64) AS SELECT 1 AS x",
            "The number of columns in the column definition list does not match the number of \
             columns produced by the query at [1:17]",
        ),
        (
            "CREATE TABLE t1 AS SELECT 1",
            "CREATE TABLE columns must be named, but column 1 has no name at [1:20]",
        ),
        (
            "CREATE TABLE t1 AS SELECT 1 AS x, 2 AS x",
            "CREATE TABLE has columns with duplicate name x at [1:20]",
        ),
        (
            "CREATE TABLE t1 (x INT64) PARTITION BY 1",
            "PARTITION BY expression must not be constant at [1:40]",
        ),
        (
            "CREATE TABLE t1 (x FLOAT64) PARTITION BY x",
            "PARTITION BY expression may not be a floating point type at [1:42]",
        ),
        (
            "CREATE TABLE t1 (x INT64) PARTITION BY nope",
            "Unrecognized name: nope at [1:40]",
        ),
        (
            "CREATE TABLE t1 (x INT64) OPTIONS(description += 'a')",
            "Operators '+=' and '-=' are not allowed for option description at [1:35]",
        ),
    ]);
}

#[test]
fn a_map_column_is_refused_at_the_map_ahead_of_its_key_and_value_types() {
    // Measured 2026-12-09 by dry runs; `MAP<STRING, MissingType>` measured undated.
    assert_outcomes(&[
        (
            "CREATE TABLE sq_scratch.zz_m4 (x MAP<STRING, INT64> NOT NULL)",
            "MAP type is not supported at [1:34]",
        ),
        (
            "CREATE TABLE sq_scratch.zz_m7 (x MAP<STRING, INT64> COLLATE 'und:ci')",
            "MAP type is not supported at [1:34]",
        ),
        (
            "CREATE TABLE sq_scratch.zz_m2 (s STRUCT<m MAP<STRING, INT64>>)",
            "MAP type is not supported at [1:43]",
        ),
        (
            "CREATE TABLE sq_scratch.zz_m3 (a ARRAY<MAP<STRING, INT64>>)",
            "MAP type is not supported at [1:40]",
        ),
        (
            "CREATE TABLE sq_scratch.sq_completion_map_type (m MAP<STRING, MissingType>)",
            "MAP type is not supported at [1:51]",
        ),
        (
            "CREATE TABLE sq_scratch.zz_m11 (y MAP<STRING, INT64>, x MissingType)",
            "MAP type is not supported at [1:35]",
        ),
        (
            "CREATE TABLE sq_scratch.zz_m10 (x MissingType, y MAP<STRING, INT64>)",
            "Type not found: MissingType at [1:35]",
        ),
        (
            "CREATE EXTERNAL TABLE sq_scratch.zz_e (m MAP<STRING,INT64>) \
             OPTIONS(format='CSV', uris=['gs://x/y.csv'])",
            "MAP type is not supported at [1:42]",
        ),
        (
            "ALTER TABLE KeyValue ADD COLUMN zm MAP<STRING, INT64>",
            "MAP type is not supported at [1:36]",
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
    assert_outcomes(&accepted.map(|sql| (sql, ACCEPTED)));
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
        resolved(
            "CREATE EXTERNAL TABLE et WITH CONNECTION DEFAULT \
             OPTIONS(format='CSV', uris=['gs://b/y'])"
        )
        .contains("connection: $connection_default")
    );
}

#[test]
fn an_external_table_keeps_its_options_for_execution() {
    for option in ["skip_leading_rows", "SKIP_LEADING_ROWS"] {
        let Statement::CreateExternalTable(create) = analyzed(&format!(
            "CREATE EXTERNAL TABLE et OPTIONS(format='CSV', uris=['gs://b/y'], {option}=5)"
        )) else {
            panic!("expected an external table statement");
        };
        assert_eq!(create.base.option_list.len(), 3);
        assert_eq!(create.base.option_list[2].name, option);
    }
}

#[test]
fn invalid_external_tables_are_rejected() {
    assert_outcomes(&[
        (
            "CREATE EXTERNAL TABLE et LIKE t OPTIONS(uris=['gs://b/y'])",
            "CREATE EXTERNAL TABLE LIKE is not supported at [1:31]",
        ),
        (
            "CREATE OR REPLACE EXTERNAL TABLE IF NOT EXISTS et OPTIONS()",
            "CREATE EXTERNAL TABLE cannot have both OR REPLACE and IF NOT EXISTS at [1:1]",
        ),
        (
            "CREATE PUBLIC EXTERNAL TABLE et OPTIONS()",
            "CREATE EXTERNAL TABLE with PUBLIC or PRIVATE modifiers is not supported at [1:1]",
        ),
        (
            "CREATE EXTERNAL TABLE et (x INT64, x STRING) OPTIONS()",
            "Duplicate column name x in CREATE EXTERNAL TABLE at [1:36]",
        ),
        (
            "CREATE EXTERNAL TABLE et (x INT64) WITH PARTITION COLUMNS (x INT64) OPTIONS()",
            "Duplicate column name x in CREATE EXTERNAL TABLE at [1:60]",
        ),
        (
            "CREATE EXTERNAL TABLE et (x INT64) WITH PARTITION COLUMNS (p INT64 NOT NULL) \
             OPTIONS()",
            "column attributes are unsupported for columns in WITH PARTITION COLUMNS clause at [1:60]",
        ),
        (
            "CREATE EXTERNAL TABLE et (x INT64) WITH PARTITION COLUMNS (p INT64 OPTIONS(d=1)) \
             OPTIONS()",
            "column options are unsupported for columns in WITH PARTITION COLUMNS clause at [1:60]",
        ),
        (
            "CREATE EXTERNAL TABLE et (x INT64) WITH PARTITION COLUMNS (p INT64, PRIMARY KEY (p)) \
             OPTIONS()",
            "PrimaryKey is unsupported at [1:69]",
        ),
        (
            "CREATE EXTERNAL TABLE et (PRIMARY KEY (x)) OPTIONS()",
            "Primary key definition is only allowed with explicit column definitions in CREATE \
             EXTERNAL TABLE at [1:1]",
        ),
        (
            "CREATE EXTERNAL TABLE et WITH CONNECTION nosuch.conn OPTIONS()",
            "Connection not found: nosuch.conn at [1:42]",
        ),
    ]);
}

#[test]
fn an_external_table_column_takes_only_a_description_from_its_tables_options() {
    // BigQuery dry runs on 2026-12-09.
    let table = "OPTIONS (format = 'CSV', uris = ['gs://sq-probe-bucket/b.csv'])";
    let cases = [
        ("(a INT64 OPTIONS(description = 'd'))", ACCEPTED),
        (
            "(a INT64 OPTIONS(description = CONCAT('a', 'b')))",
            ACCEPTED,
        ),
        ("(a INT64 NOT NULL OPTIONS(description = 'd'))", ACCEPTED),
        // A name from the table's own list is known at a column, but refused there.
        (
            "(a INT64 OPTIONS(tags = [('a', 'b')]))",
            "Unsupported option 'tags' in OPTIONS for field a",
        ),
        (
            "(a INT64 OPTIONS(Tags = [('a', 'b')]))",
            "Unsupported option 'Tags' in OPTIONS for field a",
        ),
        (
            "(a INT64 OPTIONS(uris = NULL))",
            "Unsupported option 'uris' in OPTIONS for field a",
        ),
        (
            "(a INT64 OPTIONS(format = 'CSV', tags = [('a', 'b')]))",
            "Unsupported option 'format' in OPTIONS for field a",
        ),
        (
            "(a INT64 OPTIONS(tags = [('a', 'b')], tags = [('a', 'b')]))",
            "Unsupported option 'tags' in OPTIONS for field a",
        ),
        (
            "(a INT64 OPTIONS(tags = [(CAST(CURRENT_DATE() AS STRING), 'b')]))",
            "Unsupported option 'tags' in OPTIONS for field a",
        ),
        (
            "(a STRUCT<x INT64 OPTIONS(tags = [('a', 'b')])>)",
            "Unsupported option 'tags' in OPTIONS for field a.x",
        ),
        // Columns are checked last to first.
        (
            "(a INT64 OPTIONS(tags = [('a', 'b')]), b INT64 OPTIONS(format = 'CSV'))",
            "Unsupported option 'format' in OPTIONS for field b",
        ),
        // A name only a native table's list holds is unknown, which is reported first.
        (
            "(a NUMERIC OPTIONS(rounding_mode = 'ROUND_HALF_EVEN'))",
            "Unknown option: rounding_mode at [1:61]",
        ),
        (
            "(a INT64 OPTIONS(tags = [('a', 'b')], nope = 1))",
            "Unknown option: nope at [1:80]",
        ),
        (
            "(a INT64 OPTIONS(format = 1))",
            "Option format value has type INT64 which cannot be coerced to expected type STRING \
             at [1:68]",
        ),
        (
            "(a INT64 OPTIONS(description = 'a', description = 'b'))",
            "'description' is specified more than once in OPTIONS for field a",
        ),
        (
            "(a INT64 OPTIONS(description = (SELECT 'x')))",
            "Expected constant expression but found unsupported statement or clause; failed to \
             evaluate 'description' in OPTIONS for field a",
        ),
        // The checks every created column gets apply too, in the same order.
        (
            "(a STRING(MAX) OPTIONS(tags = [('a', 'b')]))",
            "Field 'a' has unsupported type parameter MAX",
        ),
        (
            "(a ARRAY<INT64 OPTIONS(description = 'd')>)",
            "OPTIONS cannot be applied to the ARRAY element in field 'a'; please move it to \
             after ARRAY<>.",
        ),
        (
            "(a ARRAY<INT64> NOT NULL)",
            "NOT NULL cannot be applied to ARRAY field 'a'. NULL arrays are always stored as an \
             empty array.",
        ),
        (
            "(a STRING COLLATE 'binary')",
            "Collation 'binary' is unsupported.",
        ),
    ];
    let statements = cases.map(|(columns, outcome)| {
        (
            format!("CREATE EXTERNAL TABLE sq_scratch.probe_t {columns} {table}"),
            outcome,
        )
    });
    assert_outcomes(
        &statements
            .each_ref()
            .map(|(sql, outcome)| (sql.as_str(), *outcome)),
    );
}

#[test]
fn an_external_table_checks_its_collation_options_and_schema_in_bigquerys_order() {
    // BigQuery dry runs on 2026-12-09. BigQuery checks the source URIs after the columns;
    // these all name a valid one.
    assert_outcomes(&[
        // DEFAULT COLLATE comes before every option value.
        (
            "CREATE EXTERNAL TABLE sq_scratch.probe_t (a INT64) DEFAULT COLLATE 'und:ci' OPTIONS (uris = ['gs://sq-probe-bucket/b.csv'])",
            "DEFAULT COLLATE is unsupported on external tables.",
        ),
        (
            "CREATE EXTERNAL TABLE sq_scratch.probe_t (a INT64) DEFAULT COLLATE 'und:ci' OPTIONS (format = 'CSV', uris = ['gs://sq-probe-bucket/b.csv'], description = (SELECT 'x'))",
            "DEFAULT COLLATE is unsupported on external tables.",
        ),
        (
            "CREATE EXTERNAL TABLE sq_scratch.probe_t (a INT64) DEFAULT COLLATE '' OPTIONS (format = 'CSV', uris = ['gs://sq-probe-bucket/b.csv'])",
            "DEFAULT COLLATE is unsupported on external tables.",
        ),
        (
            "CREATE EXTERNAL TABLE sq_scratch.probe_t (a INT64) DEFAULT COLLATE 'und:ci' OPTIONS (format = 'CSV', uris = ['gs://sq-probe-bucket/b.csv'], nope = 1)",
            "Unknown option: nope at [1:141]",
        ),
        // `format` and the lists of strings are checked as each option is set, in order.
        (
            "CREATE EXTERNAL TABLE sq_scratch.probe_t (a INT64) OPTIONS (format = 'csv', uris = ['gs://sq-probe-bucket/b.csv'])",
            ACCEPTED,
        ),
        (
            "CREATE EXTERNAL TABLE sq_scratch.probe_t (a INT64) OPTIONS (format = 'Parquet', uris = ['gs://sq-probe-bucket/b.csv'])",
            ACCEPTED,
        ),
        (
            "CREATE EXTERNAL TABLE sq_scratch.probe_t (a INT64) OPTIONS (format = 'BIGTABLE', uris = ['gs://sq-probe-bucket/b.csv'])",
            "'BIGTABLE' is not a valid value; failed to set 'format' in external table OPTIONS",
        ),
        (
            "CREATE EXTERNAL TABLE sq_scratch.probe_t (a INT64) OPTIONS (format = ' CSV', uris = ['gs://sq-probe-bucket/b.csv'])",
            "' CSV' is not a valid value; failed to set 'format' in external table OPTIONS",
        ),
        (
            "CREATE EXTERNAL TABLE sq_scratch.probe_t (a INT64) OPTIONS (FORMAT = 'nope', uris = ['gs://sq-probe-bucket/b.csv'])",
            "'nope' is not a valid value; failed to set 'FORMAT' in external table OPTIONS",
        ),
        (
            "CREATE EXTERNAL TABLE sq_scratch.probe_t (a INT64) OPTIONS (skip_leading_rows = (SELECT 1), format = 'nope', uris = ['gs://sq-probe-bucket/b.csv'])",
            "Expected constant expression but found unsupported statement or clause; failed to evaluate 'skip_leading_rows' in external table OPTIONS",
        ),
        (
            "CREATE EXTERNAL TABLE sq_scratch.probe_t (a INT64) OPTIONS (format = 'nope', uris = ['gs://sq-probe-bucket/b.csv'], skip_leading_rows = (SELECT 1))",
            "'nope' is not a valid value; failed to set 'format' in external table OPTIONS",
        ),
        (
            "CREATE EXTERNAL TABLE sq_scratch.probe_t (a INT64) OPTIONS (format = 'nope', format = 'CSV', uris = ['gs://sq-probe-bucket/b.csv'])",
            "'nope' is not a valid value; failed to set 'format' in external table OPTIONS",
        ),
        (
            "CREATE EXTERNAL TABLE sq_scratch.probe_t (a INT64) OPTIONS (format = 'CSV', format = 'nope', uris = ['gs://sq-probe-bucket/b.csv'])",
            "'format' is specified more than once in external table OPTIONS",
        ),
        (
            "CREATE EXTERNAL TABLE sq_scratch.probe_t (a INT64 OPTIONS(description = (SELECT 'x'))) OPTIONS (format = 'nope', uris = ['gs://sq-probe-bucket/b.csv'])",
            "'nope' is not a valid value; failed to set 'format' in external table OPTIONS",
        ),
        (
            "CREATE EXTERNAL TABLE sq_scratch.probe_t (a INT64) OPTIONS (format = 'CSV', URIS = ['gs://sq-probe-bucket/b.csv', NULL])",
            "NULL elements are not allowed; failed to set 'URIS' in external table OPTIONS",
        ),
        (
            "CREATE EXTERNAL TABLE sq_scratch.probe_t (a INT64) OPTIONS (format = 'CSV', uris = ['gs://sq-probe-bucket/b.csv'], null_markers = ['x', NULL])",
            "NULL elements are not allowed; failed to set 'null_markers' in external table OPTIONS",
        ),
        (
            "CREATE EXTERNAL TABLE sq_scratch.probe_t (a INT64) OPTIONS (format = 'CSV', uris = ['gs://sq-probe-bucket/b.csv'], decimal_target_types = ['NUMERIC', NULL])",
            ACCEPTED,
        ),
        (
            "CREATE EXTERNAL TABLE sq_scratch.probe_t (a INT64) OPTIONS (uris = ['gs://sq-probe-bucket/b.csv', NULL], format = 'nope')",
            "NULL elements are not allowed; failed to set 'uris' in external table OPTIONS",
        ),
        // Then `uris` and `format` must be set, before any column is checked.
        (
            "CREATE EXTERNAL TABLE sq_scratch.probe_t (a INT64) OPTIONS (description = 'd')",
            "required option uris missing",
        ),
        (
            "CREATE EXTERNAL TABLE sq_scratch.probe_t (a INT64) OPTIONS (format = 'CSV', uris = [])",
            "required option uris missing",
        ),
        (
            "CREATE EXTERNAL TABLE sq_scratch.probe_t (a INT64) OPTIONS (format = 'CSV', uris = NULL)",
            "required option uris missing",
        ),
        (
            "CREATE EXTERNAL TABLE sq_scratch.probe_t (a INT64) OPTIONS (uris = ['gs://sq-probe-bucket/b.csv'])",
            "required option format missing",
        ),
        (
            "CREATE EXTERNAL TABLE sq_scratch.probe_t (a INT64) OPTIONS (format = NULL, uris = ['gs://sq-probe-bucket/b.csv'])",
            "required option format missing",
        ),
        (
            "CREATE EXTERNAL TABLE sq_scratch.probe_t (a INT64 OPTIONS(tags = [('a', 'b')])) OPTIONS (uris = ['gs://sq-probe-bucket/b.csv'])",
            "required option format missing",
        ),
        (
            "CREATE EXTERNAL TABLE sq_scratch.probe_t (a INT64) OPTIONS (format = NULL, description = (SELECT 'x'), uris = ['gs://sq-probe-bucket/b.csv'])",
            "Expected constant expression but found unsupported statement or clause; failed to evaluate 'description' in external table OPTIONS",
        ),
        (
            "CREATE EXTERNAL TABLE sq_scratch.probe_t OPTIONS (object_metadata = 'SIMPLE', uris = ['gs://sq-probe-bucket/b.csv'])",
            ACCEPTED,
        ),
        (
            "CREATE EXTERNAL TABLE sq_scratch.probe_t OPTIONS (object_metadata = 'SIMPLE', format = NULL, uris = ['gs://sq-probe-bucket/b.csv'])",
            ACCEPTED,
        ),
        (
            "CREATE EXTERNAL TABLE sq_scratch.probe_t OPTIONS (object_metadata = NULL, uris = ['gs://sq-probe-bucket/b.csv'])",
            "required option format missing",
        ),
        // After the columns, a format that carries its own schema refuses declared ones.
        (
            "CREATE EXTERNAL TABLE sq_scratch.probe_t OPTIONS (format = 'ICEBERG', uris = ['gs://sq-probe-bucket/b.csv'])",
            ACCEPTED,
        ),
        (
            "CREATE EXTERNAL TABLE sq_scratch.probe_t (a INT64) OPTIONS (format = 'ICEBERG', uris = ['gs://sq-probe-bucket/b.csv'])",
            "Specifying a schema is disallowed for STORAGE_FORMAT_ICEBERG",
        ),
        (
            "CREATE EXTERNAL TABLE sq_scratch.probe_t (a INT64) OPTIONS (format = 'Delta_Lake', uris = ['gs://sq-probe-bucket/b.csv'])",
            "Specifying a schema is disallowed for STORAGE_FORMAT_DELTA_LAKE",
        ),
        (
            "CREATE EXTERNAL TABLE sq_scratch.probe_t (a INT64) OPTIONS (format = 'DATASTORE_BACKUP', uris = ['gs://sq-probe-bucket/b.csv'])",
            "Specifying a schema is disallowed for STORAGE_FORMAT_DATASTORE_BACKUP",
        ),
        (
            "CREATE EXTERNAL TABLE sq_scratch.probe_t (a INT64 OPTIONS(tags = [('a', 'b')])) OPTIONS (format = 'DELTA_LAKE', uris = ['gs://sq-probe-bucket/b.csv'])",
            "Unsupported option 'tags' in OPTIONS for field a",
        ),
        (
            "CREATE EXTERNAL TABLE sq_scratch.probe_t (a STRING COLLATE 'und:ci') OPTIONS (format = 'DELTA_LAKE', uris = ['gs://sq-probe-bucket/b.csv'])",
            "Specifying a schema is disallowed for STORAGE_FORMAT_DELTA_LAKE",
        ),
        // Last, the first collated field, in column and field order.
        (
            "CREATE EXTERNAL TABLE sq_scratch.probe_t (a STRING COLLATE '') OPTIONS (format = 'CSV', uris = ['gs://sq-probe-bucket/b.csv'])",
            "Field a has collation, but it is not allowed to be specified.",
        ),
        (
            "CREATE EXTERNAL TABLE sq_scratch.probe_t (a ARRAY<STRING COLLATE 'und:ci'>) OPTIONS (format = 'CSV', uris = ['gs://sq-probe-bucket/b.csv'])",
            "Field a has collation, but it is not allowed to be specified.",
        ),
        (
            "CREATE EXTERNAL TABLE sq_scratch.probe_t (a STRUCT<x STRUCT<z STRING COLLATE 'und:ci'>>) OPTIONS (format = 'CSV', uris = ['gs://sq-probe-bucket/b.csv'])",
            "Field z has collation, but it is not allowed to be specified.",
        ),
        (
            "CREATE EXTERNAL TABLE sq_scratch.probe_t (a STRUCT<x STRING COLLATE 'und:ci', y STRING COLLATE 'und:ci'>) OPTIONS (format = 'CSV', uris = ['gs://sq-probe-bucket/b.csv'])",
            "Field x has collation, but it is not allowed to be specified.",
        ),
        (
            "CREATE EXTERNAL TABLE sq_scratch.probe_t (a STRUCT<x INT64, y STRING COLLATE 'und:ci'>, b STRING COLLATE 'und:ci') OPTIONS (format = 'CSV', uris = ['gs://sq-probe-bucket/b.csv'])",
            "Field y has collation, but it is not allowed to be specified.",
        ),
        (
            "CREATE EXTERNAL TABLE sq_scratch.probe_t (`A b` STRING COLLATE 'und:ci') OPTIONS (format = 'CSV', uris = ['gs://sq-probe-bucket/b.csv'])",
            "Field A b has collation, but it is not allowed to be specified.",
        ),
        (
            "CREATE EXTERNAL TABLE sq_scratch.probe_t (a STRING COLLATE 'und:ci', b INT64 OPTIONS(tags = [('a', 'b')])) OPTIONS (format = 'CSV', uris = ['gs://sq-probe-bucket/b.csv'])",
            "Unsupported option 'tags' in OPTIONS for field b",
        ),
        (
            "CREATE EXTERNAL TABLE sq_scratch.probe_t (a STRING COLLATE 'und:ci', b STRING COLLATE 'binary') OPTIONS (format = 'CSV', uris = ['gs://sq-probe-bucket/b.csv'])",
            "Collation 'binary' is unsupported.",
        ),
        (
            "CREATE EXTERNAL TABLE sq_scratch.probe_t (a STRING COLLATE 'und:ci') OPTIONS (format = 'nope', uris = ['gs://sq-probe-bucket/b.csv'])",
            "'nope' is not a valid value; failed to set 'format' in external table OPTIONS",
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
    assert_outcomes(
        &cases.map(|sql| (sql, "CREATE TEMP EXTERNAL TABLE is not supported at [1:1]")),
    );
    for sql in cases {
        assert_eq!(
            rejected(sql).kind(),
            ErrorKind::Analysis(AnalysisKind::ProductRestriction),
            "for `{sql}`"
        );
    }
}

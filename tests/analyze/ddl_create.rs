use super::{assert_messages, assert_unsupported, err, resolved};
use bigquerysql::{AnalysisKind, Error};

#[test]
fn create_external_table_resolves_its_columns_partition_columns_and_connection() {
    assert!(
        resolved("CREATE EXTERNAL TABLE et WITH CONNECTION DEFAULT OPTIONS(uris=['gs://b/y'])")
            .contains("connection: $connection_default"),
        "`WITH CONNECTION DEFAULT` is allowed here, where a TVF connection argument refuses it",
    );
}

#[test]
fn create_external_table_preserves_unmodelled_options_for_execution_to_refuse() {
    for option in ["no_such_option", "skip_leading_rows"] {
        let bigquerysql::resolved::Statement::CreateExternalTable(create) =
            super::analyzed(&format!("CREATE EXTERNAL TABLE et OPTIONS({option}=5)"))
        else {
            panic!("expected external table statement");
        };
        assert_eq!(create.base.option_list.len(), 1);
        assert_eq!(create.base.option_list[0].name, option);
    }
}

#[test]
fn create_external_table_refuses_the_clauses_upstream_refuses_before_the_base_properties() {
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
fn create_model_refuses_the_clause_combinations_upstream_refuses() {
    assert_messages(&[
        (
            "CREATE MODEL m REMOTE OPTIONS(model_type='linear_reg') AS (d AS (SELECT 1 a))",
            "The aliased query cannot be used with REMOTE",
        ),
        (
            "CREATE MODEL m INPUT (a INT64) OUTPUT (b BOOL) OPTIONS(model_type='linear_reg') AS SELECT 1 AS c",
            "The AS SELECT clause cannot be used with INPUT and OUTPUT",
        ),
        (
            "CREATE MODEL m INPUT (a INT64) OUTPUT (b BOOL) OPTIONS(model_type='linear_reg') AS (d AS (SELECT 1 a))",
            "The aliased query cannot be used with INPUT and OUTPUT",
        ),
        (
            "CREATE MODEL m WITH CONNECTION sq_scratch.conn OPTIONS(model_type='linear_reg') AS SELECT 1 AS c",
            "WITH CONNECTION clause can be specified only for remote models",
        ),
        (
            "CREATE MODEL m TRANSFORM (a) OPTIONS(model_type='linear_reg')",
            "The TRANSFORM clause cannot be used without AS SELECT clause",
        ),
        (
            "CREATE MODEL m TRANSFORM (a) OPTIONS(model_type='linear_reg') AS (d AS (SELECT 1 a))",
            "The TRANSFORM clause cannot be used with aliased query list",
        ),
        (
            "CREATE MODEL m OPTIONS(model_type='linear_reg') AS (d AS (SELECT 1 a), d AS (SELECT 2 b))",
            "Duplicate alias d for aliased query list",
        ),
        (
            "CREATE OR REPLACE MODEL IF NOT EXISTS m OPTIONS(model_type='linear_reg') AS SELECT 1 AS c",
            "CREATE MODEL cannot have both OR REPLACE and IF NOT EXISTS",
        ),
        (
            "CREATE PUBLIC MODEL m OPTIONS(model_type='linear_reg') AS SELECT 1 AS c",
            "CREATE MODEL with PUBLIC or PRIVATE modifiers is not supported",
        ),
        (
            "CREATE MODEL m OPTIONS(model_type='linear_reg') AS SELECT 1 AS c, 2 AS c",
            "CREATE MODEL has columns with duplicate name c",
        ),
        (
            "CREATE MODEL m OPTIONS(model_type='linear_reg') AS SELECT 1",
            "CREATE MODEL columns must be named, but column 1 has no name",
        ),
    ]);
    assert_unsupported(&[
        "CREATE MODEL m TRANSFORM (a) OPTIONS(model_type='linear_reg') AS SELECT 1 AS a",
    ]);
}

#[test]
fn create_model_without_training_options_is_refused_after_its_table_lookups() {
    for sql in [
        "CREATE MODEL m AS SELECT 1 AS x",
        "CREATE MODEL m",
        "CREATE MODEL m OPTIONS()",
        "CREATE OR REPLACE MODEL m OPTIONS() AS SELECT nosuchcol FROM t",
        "@{a=1} CREATE MODEL m AS SELECT @nosuch_param AS x",
        "CREATE MODEL m AS SELECT 1 AS c, 2 AS c",
        "CREATE MODEL m INPUT (a INT64) OUTPUT (b BOOL) AS SELECT 1 AS c",
        "CREATE MODEL m INPUT (a INT64) OUTPUT (b BOOL)",
        "CREATE MODEL m WITH CONNECTION sq_scratch.conn AS SELECT 1 AS c",
        "CREATE MODEL m REMOTE AS SELECT 1 AS c",
        "CREATE MODEL m TRANSFORM (a)",
        "CREATE MODEL m TRANSFORM (a) AS SELECT 1 AS a",
        "CREATE MODEL m AS (training_data AS (SELECT x FROM t))",
        "CREATE MODEL m AS (training_data AS (SELECT 1 AS x) WITH DEPTH)",
        "CREATE MODEL m TRANSFORM (c, 1 AS d) AS SELECT 1 AS c",
        "CREATE OR REPLACE MODEL IF NOT EXISTS m AS SELECT 1 AS x",
        "CREATE PUBLIC MODEL m AS SELECT 1 AS x",
        "CREATE MODEL m AS GRAPH g MATCH (a) RETURN a.nosuch AS x",
    ] {
        assert_eq!(
            err(sql).upstream_string(),
            "ERROR: training options cannot be empty",
            "{sql}"
        );
    }
    assert_messages(&[
        (
            "CREATE MODEL m AS (d AS (SELECT 1 a), d AS (SELECT 2 b))",
            "Duplicate alias d for aliased query list",
        ),
        (
            "CREATE OR REPLACE MODEL IF NOT EXISTS m AS (d AS (SELECT 1 a), d AS (SELECT 2 b))",
            "Duplicate alias d for aliased query list",
        ),
        (
            "CREATE MODEL m AS SELECT * FROM NoSuchTable",
            "Table not found: NoSuchTable",
        ),
        (
            "CREATE MODEL m OPTIONS() AS (a AS (SELECT 1 AS x), b AS (SELECT * FROM NoSuchTable))",
            "Table not found: NoSuchTable",
        ),
        (
            "CREATE MODEL m REMOTE WITH CONNECTION nosuch.conn",
            "Connection not found: nosuch.conn",
        ),
        (
            "CREATE MODEL m AS GRAPH nosuch MATCH (a) RETURN 1 AS x",
            "Not found: Property graph nosuch",
        ),
        (
            "CREATE MODEL m AS SELECT * FROM GRAPH_TABLE(nosuch MATCH (a) COLUMNS (1 AS x))",
            "Not found: Property graph nosuch",
        ),
    ]);
    assert!(
        resolved("CREATE MODEL m OPTIONS(model_type='linear_reg') AS SELECT 1 AS x")
            .starts_with("CreateModelStmt")
    );
}

#[test]
fn a_transform_calling_a_function_or_repeating_a_name_is_declined_before_the_training_check() {
    assert_unsupported(&[
        "CREATE MODEL m TRANSFORM (SUM(c) AS t) AS SELECT 1 AS c",
        "CREATE MODEL m TRANSFORM (SUM(c) OVER (ORDER BY c) AS t) AS SELECT 1 AS c",
        "CREATE MODEL m TRANSFORM (SUM(c) AS t) AS SELECT * FROM NoSuchTable",
        "CREATE MODEL m TRANSFORM (c a, 2 A) AS SELECT 1 AS c",
        "CREATE MODEL m TRANSFORM (c, c) AS SELECT 1 AS c",
        "CREATE OR REPLACE MODEL IF NOT EXISTS m TRANSFORM (SUM(c) AS t) AS SELECT 1 AS c",
    ]);
    assert_eq!(
        err("CREATE MODEL m TRANSFORM (CONCAT(c, 'x') AS t) AS SELECT 'a' AS c").message(),
        err("CREATE MODEL m TRANSFORM (c) OPTIONS(model_type='linear_reg') AS SELECT 1 AS c")
            .message(),
        "a scalar call is declined with the rest, where `CREATE MODEL sq_scratch.m \
         TRANSFORM(CONCAT(a, 'x') AS t) AS SELECT 'a' AS a` dry-runs to `training options \
         cannot be empty` (2026-11-08): the port tells the service's refused aggregate and \
         analytic calls apart from its accepted scalar ones by no rule it has measured",
    );
}

#[test]
fn a_duplicate_aliased_query_is_refused_before_any_of_the_queries_resolve() {
    assert_eq!(
        err("CREATE MODEL m OPTIONS(model_type='linear_reg') AS (a AS (SELECT nosuchcol), a AS (SELECT 1 AS x))")
            .upstream_string(),
        "ERROR: Duplicate alias a for aliased query list [at 1:78]",
        "the whole alias list is scanned before the first query is, a declared divergence from \
         `googlesql-frontend`'s `Unrecognized name: nosuchcol`: `CREATE OR REPLACE MODEL \
         sq_scratch.m OPTIONS(model_type='linear_reg') AS (a AS (SELECT nosuchcol), a AS \
         (SELECT 1 AS x))` dry-runs to `Duplicate alias a for aliased query list at [1:100]` \
         (2026-08-02)",
    );
    assert_unsupported(&[
        "CREATE MODEL m OPTIONS(model_type='linear_reg') AS (a AS (SELECT 1 AS x) WITH DEPTH)",
    ]);
    assert_eq!(
        err("CREATE MODEL m OPTIONS(model_type='linear_reg') AS (a AS (SELECT 1 AS x) WITH DEPTH)")
            .message(),
        "an aliased query modifier on a `CREATE MODEL` query (upstream's \
         `ResolveCreateModelAliasedQueryList` resolves the query alone, and \
         `ResolvedCreateModelAliasedQuery` has no field the modifier could reach)",
        "the service resolves the modifier away rather than refuse it — the same statement \
         dry-runs to BQML's own `Invalid query alias: a.` (2026-08-02); this refusal is the \
         port declining to drop a clause silently",
    );
}

#[test]
fn create_table_resolves_its_column_definitions() {
    assert!(resolved("CREATE TABLE a.b.t (x INT64)").contains("a.b.t.x#1"));
    assert!(!resolved("CREATE TABLE t1 (x INT64)").contains("not_null"));
}

#[test]
fn create_table_carries_the_type_parameters_of_a_column_and_of_its_subfields() {
    for sql in [
        "CREATE TABLE sq_scratch.tp10 (s BIGNUMERIC(5, 2))",
        "CREATE TABLE sq_scratch.tp18 (n BIGNUMERIC(5))",
        "CREATE TABLE sq_scratch.s21 (n NUMERIC(29, 0))",
        "CREATE TABLE sq_scratch.s23 (n NUMERIC(38, 9))",
        "CREATE TABLE sq_scratch.t6 (s STRING(0x5))",
        "CREATE TABLE sq_scratch.q17 (s STRING(10)) AS (SELECT 'abcdefghijklmn' AS s)",
        "CREATE TABLE sq_scratch.rm (n NUMERIC(5, 2) OPTIONS(rounding_mode = 'ROUND_HALF_EVEN'))",
    ] {
        assert!(
            resolved(sql).contains("type_parameters: ("),
            "the live service accepted this statement outright (dry run 2026-08-01): {sql}"
        );
    }
    assert!(
        resolved("CREATE TABLE sq_scratch.s22 (n NUMERIC(35, 9))")
            .contains("(precision=35,scale=9)"),
        "the precision ceiling is max_precision + scale, not max_precision"
    );
    assert!(
        !resolved("CREATE TABLE t1 (x STRING)").contains("type_parameters"),
        "an unparameterized column carries no annotations at all"
    );
}

#[test]
fn a_materialized_view_resolves_like_a_view_with_a_partitioning_list() {
    assert_eq!(
        resolved(
            "CREATE OR REPLACE MATERIALIZED VIEW mv OPTIONS(description = 'd') \
             AS SELECT Key AS k FROM KeyValue"
        ),
        "\
CreateMaterializedViewStmt
  name_path: mv
  create_mode: CREATE_OR_REPLACE
  option_list:
    description := Literal(String(\"d\")) [STRING]
  output_columns:
    k := KeyValue.Key#1 [INT64]
  ColumnDefinition k [INT64] := mv.k#3
  sql: SELECT Key AS k FROM KeyValue
  query:
    ProjectScan [KeyValue.Key#1]
      TableScan(KeyValue) [KeyValue.Key#1] column_index_list=[0]
",
    );
}

#[test]
fn a_recursive_view_resolves_its_qualified_self_reference_as_a_recursive_scan() {
    assert!(
        resolved(
            "CREATE MATERIALIZED RECURSIVE VIEW a.b AS \
             SELECT 1 AS n UNION ALL SELECT n + 1 FROM a.b WHERE n < 3"
        )
        .contains("RecursiveRefScan"),
        "the materialized form registers the same self-reference",
    );
}

#[test]
fn a_recursive_view_that_never_references_itself_still_resolves_and_marks_recursive() {
    let dump = resolved("CREATE RECURSIVE VIEW a.b AS SELECT 1 AS n");
    assert!(dump.contains("\n  recursive\n"), "{dump}");
    assert!(!dump.contains("RecursiveScan"), "{dump}");

    let dump = resolved(
        "CREATE RECURSIVE VIEW a AS \
         (WITH RECURSIVE a AS (SELECT 1 AS n UNION ALL SELECT n + 1 FROM a) \
          SELECT n AS view_n FROM a)",
    );
    assert!(dump.contains("WithScan(recursive)"), "{dump}");
    assert!(
        !dump.contains("Recursive query does not have the form"),
        "{dump}"
    );
}

#[test]
fn create_approx_view_is_refused_with_the_services_own_sentence_before_resolution() {
    for sql in [
        "CREATE APPROX VIEW v AS SELECT 1 AS a",
        "CREATE OR REPLACE APPROX VIEW IF NOT EXISTS v AS SELECT 1 AS a",
        "CREATE APPROX VIEW v AS SELECT no_such_column FROM KeyValue",
        "CREATE APPROX VIEW v (a) AS SELECT 1",
    ] {
        let e = err(sql);
        assert_eq!(
            e.upstream_string(),
            "ERROR: CREATE APPROX VIEW is not supported",
            "`{sql}`: the service answers this unpositioned sentence for every one of these, \
             including the shapes whose resolution would error first, so it is decided before \
             name resolution (dry runs 2026-08-02)",
        );
        assert!(
            matches!(&e, Error::Analysis { kind, .. } if *kind == AnalysisKind::ProductRestriction),
            "{sql}: {e:?}",
        );
        assert_eq!(
            e.message(),
            bigquerysql::CREATE_APPROX_VIEW_IS_NOT_SUPPORTED,
            "{sql}: bigquerysql-compliance's analyzer tier keys its statement-form witness on \
             this exported constant",
        );
    }
}

#[test]
fn create_temp_external_table_is_refused_with_the_services_own_sentence_before_resolution() {
    for sql in [
        "CREATE TEMP EXTERNAL TABLE et OPTIONS(uris=['gs://b/y'])",
        "CREATE TEMPORARY EXTERNAL TABLE a.b.et (x INT64) OPTIONS(uris=['gs://b/y'])",
        "CREATE OR REPLACE TEMP EXTERNAL TABLE IF NOT EXISTS et OPTIONS(uris=['gs://b/y'])",
        "CREATE TEMP EXTERNAL TABLE et LIKE t OPTIONS(uris=['gs://b/y'])",
        "CREATE TEMP EXTERNAL TABLE et (x INT64, x STRING) OPTIONS(uris=['gs://b/y'])",
        "CREATE TEMP EXTERNAL TABLE et (x INT64, PRIMARY KEY(x)) OPTIONS(uris=['gs://b/y'])",
    ] {
        let e = err(sql);
        assert_eq!(
            e.upstream_string(),
            "ERROR: CREATE TEMP EXTERNAL TABLE is not supported [at 1:1]",
            "`{sql}`: the service answers this one positioned sentence for every one of these, \
             including the shapes it otherwise refuses elsewhere, so it is decided before \
             anything in the statement resolves (dry runs 2026-08-02, six shapes on \
             `sq_scratch.et`)",
        );
        assert!(
            matches!(&e, Error::Analysis { kind, .. } if *kind == AnalysisKind::ProductRestriction),
            "{sql}: {e:?}",
        );
        assert_eq!(
            e.message(),
            bigquerysql::CREATE_TEMP_EXTERNAL_TABLE_IS_NOT_SUPPORTED,
            "{sql}: bigquerysql-compliance's analyzer tier keys its statement-form witness on \
             this exported constant",
        );
    }
    assert_eq!(
        err("CREATE PUBLIC EXTERNAL TABLE et OPTIONS()").message(),
        "CREATE EXTERNAL TABLE with PUBLIC or PRIVATE modifiers is not supported",
        "`CREATE PUBLIC TEMP EXTERNAL TABLE` is a syntax error, so the two never meet \
         (dry runs 2026-08-02)",
    );
}

#[test]
fn a_generic_entity_option_name_is_unmeasured_so_the_name_shape_answers_in_its_place() {
    for (sql, service) in [
        (
            "CREATE DATA_POLICY dp OPTIONS(x=1)",
            "Unknown option: x at [1:31]",
        ),
        (
            "ALTER DATA_POLICY x SET OPTIONS(a=1)",
            "Unknown option: a at [1:33]",
        ),
    ] {
        assert_eq!(
            err(sql).bigquery_string(),
            "Data policy name must be in the format: \
             [<project_id>.]region-<location>.<data_policy_id>",
            "{sql}: the service answers `{service}` (dry runs 2026-09-16), positioned at the \
             option name and raised before the name shape is read. This port resolves a \
             generic entity option list without checking its names, because no entity's \
             accepted option set has been measured, so the unpositioned name-shape refusal \
             answers instead",
        );
    }
    assert_eq!(
        err("DROP DATA_POLICY x").bigquery_string(),
        "Data policy name must be in the format: \
         [<project_id>.]region-<location>.<data_policy_id>",
    );
}

#[test]
fn a_generic_entity_option_noun_is_measured_for_two_statements_and_unmeasured_for_the_rest() {
    assert_eq!(
        err("CREATE RESERVATION `p.region-us.r` OPTIONS(slot_capacity=(SELECT 100))")
            .bigquery_string(),
        "Expected constant expression but found unsupported statement or clause; failed to \
         evaluate 'slot_capacity' in Create Reservation OPTIONS",
    );
    assert_eq!(
        err("ALTER PROJECT SET OPTIONS(`region-us.default_time_zone`=(SELECT 'America/Chicago'))")
            .bigquery_string(),
        "Expected constant expression but found unsupported statement or clause; failed to \
         evaluate 'region-us.default_time_zone' in project OPTIONS",
    );
    for sql in [
        "ALTER RESERVATION `p.region-us.r` SET OPTIONS(slot_capacity=(SELECT 100))",
        "CREATE DATA_POLICY `p.region-us.dp` OPTIONS(x=(SELECT 1))",
    ] {
        assert!(
            resolved(sql).contains("EntityStmt"),
            "{sql}: the service refuses a non-constant option value here too, but the noun its \
             sentence puts before ` OPTIONS` has been measured for CREATE RESERVATION \
             (`Create Reservation`) and for ALTER PROJECT (`project`) alone (dry runs \
             2026-09-16). Every other entity and verb keeps resolving one rather than being \
             given an invented noun, and that is a gap",
        );
    }
}

#[test]
fn an_alter_project_name_is_resolved_without_reading_it_as_a_project_id() {
    let sql = "ALTER PROJECT `smallquery-nonexistent-xyz` \
               SET OPTIONS (`region-us.default_time_zone` = 'America/Chicago')";
    assert!(
        resolved(sql).starts_with("AlterEntityStmt smallquery-nonexistent-xyz"),
        "{sql}: the service answers `Unknown project ID: smallquery-nonexistent-xyz` (dry run \
         2026-09-16), unpositioned. This front end holds no project identity to compare the \
         name against, so it resolves the statement and that refusal is a gap",
    );
}

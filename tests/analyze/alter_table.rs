use super::{catalog, tree};
use crate::schema::table;
use bigquerysql::service::alter_statement_error;
use bigquerysql::{SimpleCatalog, parse};

pub(crate) fn catalog_with_parameterized_columns() -> SimpleCatalog {
    let parameterized = "s STRUCT<a INT64, b STRING(5)>, a ARRAY<STRING(5)>, \
                         u STRUCT<a INT64, b STRING>, r STRUCT<x BIGNUMERIC>, \
                         deep STRUCT<deep STRUCT<i INT64>>, ar ARRAY<STRUCT<b STRING(5)>>";
    let widen = "i INT64, n NUMERIC, bn BIGNUMERIC, d DATE, a ARRAY<INT64>, \
                 s STRUCT<i INT64, n NUMERIC>";
    let params = "s STRING(10), b BYTES(10), n NUMERIC(10, 6), un NUMERIC";
    catalog()
        .with_table(table("parameterized", parameterized))
        .with_table(table("widen", widen))
        .with_table(table("params", params))
}

#[test]
fn a_refused_data_type_names_the_table_as_written() {
    let sql = "ALTER TABLE project.dataset.params ALTER COLUMN un SET DATA TYPE NUMERIC(12,8)";
    let error = tree(&catalog_with_parameterized_columns(), sql).unwrap_err();
    let path = ["project", "dataset", "params"].map(Box::from);
    assert_eq!(error.object_path(), Some(path.as_slice()));
}

#[test]
fn the_service_returns_the_alter_errors_analysis_reports_before_names() {
    for (sql, is_early) in [
        ("ALTER TABLE IF EXISTS nope DROP COLUMN c", true),
        ("ALTER VIEW nope ADD COLUMN c INT64", true),
        ("ALTER TABLE nope DROP COLUMN c", false),
        (
            "ALTER SEQUENCE IF EXISTS s SET OPTIONS(description = 'x')",
            false,
        ),
        ("SELECT nope", false),
    ] {
        let error = alter_statement_error(&parse(sql).unwrap(), sql);
        let analyzed = tree(&catalog(), sql).unwrap_err();
        assert_eq!(error, is_early.then_some(analyzed), "for `{sql}`");
    }
}

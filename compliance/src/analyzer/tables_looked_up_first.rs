use super::corpus::{Case, Mode};
use super::outcome::Reason;
use crate::reference::catalog::{Blocker, UNMODELLED_TABLES};
use bigquerysql::Catalog;
use bigquerysql::ast::Identifier;

/// Why BigQuery cannot pose a case that reads a fixture table BigQuery cannot have, where it looks
/// the statement's tables up before analyzing it. On bigquerytest-503519 (2026-11-08), `SELECT WITH
/// ANONYMIZATION x FROM sq_scratch.no_such_table_zz_review` answers `Not found: Table ...`, while
/// the same query over a missing table-valued function answers the SELECT WITH mode refusal;
/// smallquery's spectest query/missing-tables-before-analysis.yml pins both. A missing table as a
/// table-valued function's TABLE argument (HOP and TUMBLE included, and under a missing function),
/// a TABLE statement, or in a hint, a SELECT WITH OPTIONS subquery, a FOR SYSTEM_TIME read, a LIKE
/// ANY subquery or a braced constructor answers `Not found: Table` first too. So such a case
/// reaches no analysis answer there, whatever its recording or ours. It reads the case's parse and
/// the fixture only. A case whose recording the syntax ledger displaces is posable: BigQuery's
/// parser answers it before any lookup.
pub(super) fn bigquery_cannot_pose(
    case: &Case,
    catalog: &dyn Catalog,
    syntax_verdict_in_force: bool,
) -> Option<(Reason, String)> {
    if syntax_verdict_in_force || case.mode != Mode::Statement || case.config.parse_multiple {
        return None;
    }
    let statement = bigquerysql::parse(&case.sql).ok()?;
    bigquerysql::tables_looked_up_before_analysis(&statement)
        .into_iter()
        .find_map(|path| {
            let names: Vec<&str> = path.names.iter().map(Identifier::as_str).collect();
            let [name] = names[..] else {
                return None;
            };
            if catalog.find_table(&names).is_ok() {
                return None;
            }
            let omission = UNMODELLED_TABLES
                .iter()
                .find(|omission| omission.name.eq_ignore_ascii_case(name))?;
            let reason = match omission.blocker {
                Blocker::BigQueryLacksTheType => Reason::CatalogObjectTypeBigQueryLacks,
                Blocker::BigQueryLacksTheCapability => Reason::CatalogObjectCapabilityBigQueryLacks,
                Blocker::StillToBuild => return None,
            };
            Some((reason, format!("table {}", omission.name)))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analyzer::corpus::{Config, Expected};

    fn case(sql: &str) -> Case {
        Case {
            file: "tables_looked_up_first.test".into(),
            sql: sql.into(),
            substitution: None,
            occurrence: 0,
            mode: Mode::Statement,
            config: Config::default(),
            expected: Some(Expected::Tree("QueryStmt".into())),
            recorded_group: true,
        }
    }

    #[test]
    fn a_read_of_a_table_bigquery_cannot_have_is_not_posable_where_tables_are_looked_up_first() {
        let catalog = crate::reference::catalog::sample_catalog();
        let pose = |sql: &str| bigquery_cannot_pose(&case(sql), &catalog, false);
        for (sql, reason, table) in [
            (
                "select with anonymization anon_count(*) from ProtoAnonymizationUid",
                Reason::CatalogObjectTypeBigQueryLacks,
                "table ProtoAnonymizationUid",
            ),
            (
                "SELECT 1 FROM KeyValue, (SELECT 1 FROM testwithprotouidvaluetable)",
                Reason::CatalogObjectTypeBigQueryLacks,
                "table TestWithProtoUidValueTable",
            ),
            (
                "CREATE TABLE t AS SELECT * FROM KeyValueLazy",
                Reason::CatalogObjectCapabilityBigQueryLacks,
                "table KeyValueLazy",
            ),
            (
                "CREATE VIEW v AS SELECT 1 FROM KeyValue JOIN ProtoAnonymizationUid ON TRUE",
                Reason::CatalogObjectTypeBigQueryLacks,
                "table ProtoAnonymizationUid",
            ),
            (
                "SELECT * FROM tvf_one_relation_arg_with_fixed_output(TABLE EnumTable)",
                Reason::CatalogObjectTypeBigQueryLacks,
                "table EnumTable",
            ),
            (
                "SELECT @{ key1=1 } 1 FROM TestTable",
                Reason::CatalogObjectTypeBigQueryLacks,
                "table TestTable",
            ),
        ] {
            assert_eq!(pose(sql), Some((reason, table.to_string())), "{sql}");
        }
        for sql in [
            "select with anonymization anon_count(*) from KeyValue",
            "select 1 from TestStructWithUidValueTable",
            "WITH ProtoAnonymizationUid AS (SELECT 1 AS x) SELECT x FROM ProtoAnonymizationUid",
            "select 1 from no_such_catalog_table",
            "select 1 from nested_catalog.ProtoAnonymizationUid",
            "INSERT INTO KeyValue SELECT * FROM ProtoAnonymizationUid",
        ] {
            assert_eq!(pose(sql), None, "{sql}");
        }
        let sql = "select 1 from ProtoAnonymizationUid";
        assert_eq!(bigquery_cannot_pose(&case(sql), &catalog, true), None);
        let mut expression = case(sql);
        expression.mode = Mode::Expression;
        assert_eq!(bigquery_cannot_pose(&expression, &catalog, false), None);
    }
}

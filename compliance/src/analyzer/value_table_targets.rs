use super::corpus::{Case, Mode};
use bigquerysql::Catalog;
use bigquerysql::ast::{Identifier, PathExpression, StatementKind};

const NO_STORED_VALUE_TABLE: &str = "BigQuery stores no value table (`CREATE TABLE AS SELECT AS \
    [VALUE|STRUCT] is unsupported`); its value tables are WITH tables and stored table-function \
    results, which no table path in this clause names";

struct Role {
    clause: &'static str,
    measured: &'static str,
}

const ROW_ACCESS_POLICY_TARGET: Role = Role {
    clause: "the target of CREATE ROW ACCESS POLICY",
    measured: "`CREATE ROW ACCESS POLICY p ON sq_scratch.no_such_vt_target_review GRANT TO \
        (\"foo@google.com\") FILTER USING (TRUE)` answers `Not found: Table \
        bigquerytest-503519:sq_scratch.no_such_vt_target_review was not found in location US`",
};

const CLONE_SOURCE: Role = Role {
    clause: "the source of CREATE TABLE CLONE",
    measured: "`CREATE TABLE sq_scratch.vt_clone_dst CLONE sq_scratch.no_such_vt_source_review` \
        answers `Not found: Table bigquerytest-503519:sq_scratch.no_such_vt_source_review was not \
        found in location US`",
};

const COPY_SOURCE: Role = Role {
    clause: "the source of CREATE TABLE COPY",
    measured: "`CREATE TABLE sq_scratch.vt_copy_dst COPY sq_scratch.no_such_vt_source_review` \
        answers `Not found: Table bigquerytest-503519:sq_scratch.no_such_vt_source_review was not \
        found in location US`",
};

/// Why BigQuery cannot pose a case whose DDL statement needs a stored table and names one of
/// the fixture's catalog value tables there. It reads the case's parse and the fixture only.
/// A case whose recording the syntax ledger displaces is posable: BigQuery's parser answers it
/// before any lookup.
pub(super) fn bigquery_cannot_pose(
    case: &Case,
    catalog: &dyn Catalog,
    syntax_verdict_in_force: bool,
) -> Option<String> {
    if syntax_verdict_in_force || case.mode != Mode::Statement || case.config.parse_multiple {
        return None;
    }
    let statement = bigquerysql::parse(&case.sql).ok()?;
    let (role, path): (Role, &PathExpression) = match &statement.kind {
        StatementKind::CreateRowAccessPolicy(policy) if policy.has_access_keyword => {
            (ROW_ACCESS_POLICY_TARGET, &policy.target)
        }
        StatementKind::CreateTable(create) => match (&create.clone_from, &create.copy_from) {
            (Some(source), None) => (CLONE_SOURCE, &source.path),
            (None, Some(source)) => (COPY_SOURCE, &source.path),
            _ => return None,
        },
        _ => return None,
    };
    let names: Vec<&str> = path.names.iter().map(Identifier::as_str).collect();
    let table = catalog.find_table(&names).ok()?;
    table.is_value_table().then(|| {
        format!(
            "table {} as {}: BigQuery looks that table up before anything else ({}; dry run on \
             bigquerytest-503519, 2026-11-07), and {NO_STORED_VALUE_TABLE}",
            table.name(),
            role.clause,
            role.measured,
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analyzer::corpus::Config;

    fn case(sql: &str) -> Case {
        Case {
            file: "value_table_targets.test".into(),
            sql: sql.into(),
            substitution: None,
            occurrence: 0,
            mode: Mode::Statement,
            config: Config::default(),
            expected: None,
            recorded_group: true,
        }
    }

    fn fires(sql: &str) -> bool {
        let catalog = crate::reference::catalog::sample_catalog();
        bigquery_cannot_pose(&case(sql), &catalog, false).is_some()
    }

    #[test]
    fn a_catalog_value_table_cannot_be_a_policy_target_or_a_clone_or_copy_source() {
        for sql in [
            "create row access policy on Int32ValueTable grant to (\"foo@google.com\")\n\
             filter using(Int32ValueTable = 321);",
            "create row access policy on TestStructValueTable grant to (\"foo@google.com\")\n\
             filter using(a = 321 and TestStructValueTable.b = 'abc');",
            "create table t1 CLONE Int64ValueTable;",
            "create table t1 COPY Int64ValueTable;",
        ] {
            assert!(fires(sql), "{sql}");
        }
    }

    #[test]
    fn only_the_stored_table_a_statement_names_decides_it() {
        for (sql, why) in [
            (
                "create row access policy on KeyValue grant to (\"foo@google.com\")\n\
                 filter using(key = 321);",
                "an ordinary target",
            ),
            (
                "create table t1 CLONE KeyValue;",
                "an ordinary CLONE source",
            ),
            (
                "create row access policy p1 on KeyValue grant to (\"foo@google.com\")\n\
                 filter using(key in (SELECT Int32ValueTable FROM Int32ValueTable));",
                "a value table the filter only reads, as a WITH table can be read",
            ),
            (
                "create row policy on Int32ValueTable to \"foo@google.com\"\n\
                 using(Int32ValueTable = 321);",
                "the legacy CREATE ROW POLICY spelling, whose refusal precedes the lookup",
            ),
            (
                "ALTER TABLE TestStructValueTable ALTER COLUMN Value SET DATA TYPE \
                 STRUCT<a INT64 NOT NULL, b STRING>",
                "ALTER TABLE, whose SET DATA TYPE refusals the service gives over any table",
            ),
            (
                "CLONE DATA INTO Int64ValueTable FROM KeyValue",
                "CLONE DATA, which BigQuery refuses as a statement: `Statement not supported: \
                 CloneDataStatement at [1:1]`",
            ),
            (
                "create table t1 LIKE Int64ValueTable;",
                "CREATE TABLE LIKE, not measured",
            ),
            (
                "SELECT * FROM Int64ValueTable",
                "a query, which a WITH value table poses",
            ),
        ] {
            assert!(!fires(sql), "{why}: {sql}");
        }
    }

    #[test]
    fn a_syntax_verdict_in_force_keeps_the_case_posable() {
        let catalog = crate::reference::catalog::sample_catalog();
        let case = case("create table t1 CLONE Int64ValueTable;");
        assert!(bigquery_cannot_pose(&case, &catalog, false).is_some());
        assert!(bigquery_cannot_pose(&case, &catalog, true).is_none());
    }
}

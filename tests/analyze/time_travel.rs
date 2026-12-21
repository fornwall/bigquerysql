use super::{ACCEPTED, analyzed, assert_outcomes_against, assert_outcomes_with, catalog};
use bigquerysql::resolved::visit::{Node, Visitable};
use bigquerysql::{
    AnalyzeOptions, Column, NamedParameters, QueryParameters, SimpleTable, Type, resolved as r,
};

pub(super) const INT64: &str = "'FOR SYSTEM_TIME AS OF' expression for table 't' cannot be \
    evaluated to a valid TIMESTAMP value: Unsupported cast from INT64 to TIMESTAMP";
pub(super) const FLOAT64: &str = "'FOR SYSTEM_TIME AS OF' expression for table 't' cannot be \
    evaluated to a valid TIMESTAMP value: Unsupported cast from FLOAT64 to TIMESTAMP";
const DATE: &str = "FOR SYSTEM_TIME AS OF must be of type TIMESTAMP but was of type DATE at [1:39]";

// Matching catalog tables must not override lexical CTE, array-alias, or TABLE-argument scope.
#[test]
fn snapshot_scope_follows_ctes_arrays_and_table_arguments() {
    let catalog = catalog()
        .with_table(SimpleTable::new(
            "lcc_plain",
            vec![Column::new("x", Type::Int64)],
        ))
        .with_table(SimpleTable::new(
            "p.arr",
            vec![Column::new("x", Type::Int64)],
        ))
        .with_table(SimpleTable::new("tab", vec![Column::new("x", Type::Int64)]));
    assert_outcomes_against(
        &catalog,
        &[
            (
                "CREATE TABLE FUNCTION sq_scratch.tt_cte_named() AS WITH t AS (SELECT 1 x) SELECT * FROM t FOR SYSTEM_TIME AS OF @Missing",
                "Query parameter is not allowed in the body of SQL function 'sq_scratch.tt_cte_named': @Missing at [1:113]",
            ),
            (
                "CREATE TABLE FUNCTION sq_scratch.tt_array_named() AS SELECT * FROM UNNEST([1]) FOR SYSTEM_TIME AS OF @Missing",
                "Query parameter is not allowed in the body of SQL function 'sq_scratch.tt_array_named': @Missing at [1:102]",
            ),
            (
                "CREATE FUNCTION sq_scratch.tt_udf_cte_named() AS ((WITH t AS (SELECT 1 x) SELECT COUNT(*) FROM t FOR SYSTEM_TIME AS OF @Missing))",
                "Query parameter is not allowed in the body of SQL function 'sq_scratch.tt_udf_cte_named': @Missing at [1:120]",
            ),
            (
                "CREATE TABLE FUNCTION sq_scratch.tt_table_arg_named(tab TABLE<x INT64>) AS SELECT * FROM tab FOR SYSTEM_TIME AS OF @Missing",
                "Query parameter is not allowed in the body of SQL function 'sq_scratch.tt_table_arg_named': @Missing at [1:116]",
            ),
            (
                "CREATE TABLE FUNCTION sq_scratch.tt_forward_scope() AS WITH q AS (SELECT * FROM lcc_plain FOR SYSTEM_TIME AS OF @Missing), lcc_plain AS (SELECT 1 x) SELECT * FROM q",
                "Query parameter 'Missing' not found at [1:113]",
            ),
            (
                "CREATE TABLE FUNCTION sq_scratch.tt_sibling_scope() AS WITH q AS (WITH lcc_plain AS (SELECT 1 x) SELECT * FROM lcc_plain) SELECT * FROM lcc_plain FOR SYSTEM_TIME AS OF @Missing",
                "Query parameter 'Missing' not found at [1:169]",
            ),
            (
                "CREATE TABLE FUNCTION sq_scratch.tt_nested_scope() AS WITH LCC_PLAIN AS (SELECT 1 x) SELECT * FROM (SELECT * FROM lcc_plain FOR SYSTEM_TIME AS OF @Missing)",
                "Query parameter is not allowed in the body of SQL function 'sq_scratch.tt_nested_scope': @Missing at [1:147]",
            ),
            (
                "CREATE TABLE FUNCTION sq_scratch.tt_array_path() AS SELECT * FROM (SELECT [1] arr) p, p.arr FOR SYSTEM_TIME AS OF @Missing",
                "Query parameter is not allowed in the body of SQL function 'sq_scratch.tt_array_path': @Missing at [1:115]",
            ),
            (
                "CREATE TABLE FUNCTION sq_scratch.tt_any_table(tab ANY TABLE) AS SELECT * FROM tab FOR SYSTEM_TIME AS OF @Missing",
                "Query parameter is not allowed in the body of SQL function 'sq_scratch.tt_any_table': @Missing at [1:105]",
            ),
            (
                "CREATE TABLE FUNCTION sq_scratch.tt_struct_arg(p STRUCT<arr ARRAY<INT64>>) AS SELECT * FROM p.arr FOR SYSTEM_TIME AS OF @Missing",
                "Query parameter 'Missing' not found at [1:121]",
            ),
        ],
    );
}

#[test]
fn a_snapshot_stays_on_its_catalog_scan() {
    for sql in [
        "SELECT x FROM t FOR SYSTEM_TIME AS OF CURRENT_TIMESTAMP()",
        "SELECT x FROM t AS historical FOR SYSTEM TIME AS OF TIMESTAMP '2026-09-15 00:00:00+00'",
        "SELECT x FROM t FOR SYSTEM_TIME AS OF '2026-09-15 00:00:00+00'",
        "SELECT x FROM t FOR SYSTEM_TIME AS OF CURRENT_TIMESTAMP() TABLESAMPLE SYSTEM (10 PERCENT)",
        "WITH historical AS (SELECT x FROM t FOR SYSTEM_TIME AS OF CURRENT_TIMESTAMP()) SELECT * FROM historical",
        "SELECT (SELECT x FROM t FOR SYSTEM_TIME AS OF CURRENT_TIMESTAMP())",
    ] {
        let statement = analyzed(sql);
        let snapshots: Vec<_> = statement
            .descendants()
            .filter_map(|node| match node {
                Node::Scan(r::Scan::Table(table)) => table.for_system_time_expr.as_deref(),
                _ => None,
            })
            .collect();
        assert_eq!(snapshots.len(), 1, "{sql}");
        assert_eq!(snapshots[0].ty(), &Type::Timestamp, "{sql}");
    }
}

// A parameter is not a literal, so it takes the same branch a call does.
#[test]
fn snapshots_require_declared_timestamp_parameters() {
    let sql = "SELECT x FROM t FOR SYSTEM_TIME AS OF @snapshot";
    let declared = |ty| {
        AnalyzeOptions::default().with_query_parameters(QueryParameters::named([("snapshot", ty)]))
    };
    for (ty, reply) in [
        (Type::Timestamp, ACCEPTED),
        (
            Type::String,
            "FOR SYSTEM_TIME AS OF must be of type TIMESTAMP but was of type STRING at [1:39]",
        ),
        (Type::Date, DATE),
        (
            Type::Datetime,
            "FOR SYSTEM_TIME AS OF must be of type TIMESTAMP but was of type DATETIME at [1:39]",
        ),
        (Type::Int64, INT64),
    ] {
        assert_outcomes_with(&catalog(), &declared(ty), &[(sql, reply)]);
    }

    let undeclared = AnalyzeOptions::default()
        .with_query_parameters(QueryParameters::UndeclaredNamed(NamedParameters::default()));
    assert_outcomes_with(
        &catalog(),
        &undeclared,
        &[
            (sql, "Query parameter 'snapshot' not found at [1:39]"),
            (
                "SELECT x FROM t FOR SYSTEM_TIME AS OF @Missing + DATE '2026-09-15'",
                "Query parameter 'Missing' not found at [1:39]",
            ),
        ],
    );

    let positional = "SELECT x FROM t FOR SYSTEM_TIME AS OF ?";
    assert_outcomes_with(
        &catalog(),
        &AnalyzeOptions::default().with_query_parameters(QueryParameters::UndeclaredPositional),
        &[(
            positional,
            "Positional parameters are not supported at [1:39]",
        )],
    );
    assert_outcomes_with(
        &catalog(),
        &AnalyzeOptions::default()
            .with_query_parameters(QueryParameters::Positional(vec![Type::Timestamp])),
        &[(positional, ACCEPTED)],
    );
}

#[test]
fn snapshots_hide_routine_arguments_but_see_constants() {
    let catalog = catalog().with_constant(bigquerysql::catalog::SimpleConstant::new(
        ["ts"],
        Type::Timestamp,
        r::Value::Timestamp(1_789_430_400_000_000_000_000),
    ));
    assert_outcomes_against(
        &catalog,
        &[("SELECT * FROM t FOR SYSTEM_TIME AS OF ts", ACCEPTED)],
    );
}

struct SnapshotReadingCatalog {
    table: std::sync::Arc<dyn bigquerysql::catalog::Table>,
    reading: Result<bigquerysql::catalog::SnapshotEvaluation, bigquerysql::catalog::CatalogError>,
    read: std::cell::RefCell<Vec<(String, Type, Option<Type>)>>,
}

impl SnapshotReadingCatalog {
    fn answering(
        reading: Result<
            bigquerysql::catalog::SnapshotEvaluation,
            bigquerysql::catalog::CatalogError,
        >,
    ) -> super::catalog_stub::StubCatalog<Self> {
        super::catalog_stub::StubCatalog(SnapshotReadingCatalog {
            table: std::sync::Arc::new(SimpleTable::new("t", vec![Column::new("x", Type::Int64)])),
            reading,
            read: std::cell::RefCell::new(Vec::new()),
        })
    }
}

impl super::catalog_stub::CatalogAnswers for SnapshotReadingCatalog {
    fn unanswered(&self, _path: &[&str]) -> bigquerysql::catalog::CatalogError {
        bigquerysql::catalog::CatalogError::NotFound
    }

    fn find_table(
        &self,
        path: &[&str],
    ) -> Result<std::sync::Arc<dyn bigquerysql::catalog::Table>, bigquerysql::catalog::CatalogError>
    {
        match path {
            ["t"] => Ok(std::sync::Arc::clone(&self.table)),
            _ => Err(bigquerysql::catalog::CatalogError::NotFound),
        }
    }

    fn read_table_snapshot(
        &self,
        snapshot: &bigquerysql::catalog::TableSnapshot<'_>,
    ) -> Result<bigquerysql::catalog::SnapshotEvaluation, bigquerysql::catalog::CatalogError> {
        assert_eq!(snapshot.table_path, [snapshot.written_path]);
        self.read.borrow_mut().push((
            snapshot.written_path.to_owned(),
            snapshot.expression.ty().clone(),
            snapshot.as_timestamp.map(|cast| cast.ty().clone()),
        ));
        self.reading.clone()
    }
}

#[test]
fn a_catalog_reads_a_snapshot_before_the_type_rules() {
    use bigquerysql::catalog::{CatalogError, SnapshotEvaluation};

    // The catalog's refusal is unpositioned and outranks every rule after it.
    let refused = "the value the catalog refused";
    let refusing = SnapshotReadingCatalog::answering(Err(CatalogError::Failed(refused.into())));
    assert_outcomes_against(
        &refusing,
        &[
            (
                "SELECT * FROM t FOR SYSTEM_TIME AS OF CAST('x' AS DATE)",
                refused,
            ),
            ("SELECT * FROM t FOR SYSTEM_TIME AS OF 1/0", refused),
            (
                "SELECT * FROM t FOR SYSTEM_TIME AS OF CURRENT_TIMESTAMP()",
                refused,
            ),
            (
                "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF CAST('x' AS DATE)",
                refused,
            ),
        ],
    );
    // The catalog is handed the cast to TIMESTAMP exactly when one exists.
    assert_eq!(
        *refusing.0.read.borrow(),
        [
            ("t".to_owned(), Type::Date, Some(Type::Timestamp)),
            ("t".to_owned(), Type::Float64, None),
            ("t".to_owned(), Type::Timestamp, Some(Type::Timestamp)),
            ("t".to_owned(), Type::Date, Some(Type::Timestamp)),
        ],
    );

    // A catalog that evaluated the snapshot owns the NULL rule, leaving the missing cast and the
    // type rule.
    let evaluated = SnapshotReadingCatalog::answering(Ok(SnapshotEvaluation::Evaluated));
    assert_outcomes_against(
        &evaluated,
        &[
            (
                "SELECT * FROM t FOR SYSTEM_TIME AS OF CAST('x' AS DATE)",
                DATE,
            ),
            ("SELECT * FROM t FOR SYSTEM_TIME AS OF NULL", INT64),
            ("SELECT * FROM t FOR SYSTEM_TIME AS OF 1/0", FLOAT64),
            (
                "SELECT * FROM t FOR SYSTEM_TIME AS OF CURRENT_TIMESTAMP()",
                ACCEPTED,
            ),
        ],
    );

    // A catalog that finds no table leaves the lookup to the scan, after the missing cast and the
    // type rule.
    let missing = SnapshotReadingCatalog::answering(Err(CatalogError::NotFound));
    assert_outcomes_against(
        &missing,
        &[
            (
                "SELECT * FROM u FOR SYSTEM_TIME AS OF CURRENT_TIMESTAMP()",
                "Table not found: u at [1:15]",
            ),
            (
                "SELECT * FROM u FOR SYSTEM_TIME AS OF CAST('x' AS DATE)",
                DATE,
            ),
            (
                "SELECT * FROM u FOR SYSTEM_TIME AS OF NULL",
                "'FOR SYSTEM_TIME AS OF' expression for table 'u' cannot be evaluated to a valid \
                 TIMESTAMP value: Unsupported cast from INT64 to TIMESTAMP",
            ),
        ],
    );
}

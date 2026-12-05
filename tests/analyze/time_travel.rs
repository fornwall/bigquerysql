use super::{
    ACCEPTED_OUTRIGHT, analyzed, assert_diverging_replies, assert_replies_against,
    assert_replies_with, assert_service_replies, assert_unsupported, catalog,
};
use bigquerysql::resolved::visit::{Node, Visitable};
use bigquerysql::{
    AnalyzeOptions, Column, Error, NamedParameters, QueryParameters, SimpleTable, Type,
    resolved as r,
};

pub(super) const INT64: &str = "'FOR SYSTEM_TIME AS OF' expression for table 't' cannot be \
    evaluated to a valid TIMESTAMP value: Unsupported cast from INT64 to TIMESTAMP";
pub(super) const FLOAT64: &str = "'FOR SYSTEM_TIME AS OF' expression for table 't' cannot be \
    evaluated to a valid TIMESTAMP value: Unsupported cast from FLOAT64 to TIMESTAMP";
pub(super) const NUMERIC: &str = "'FOR SYSTEM_TIME AS OF' expression for table 't' cannot be \
    evaluated to a valid TIMESTAMP value: Unsupported cast from NUMERIC to TIMESTAMP";
pub(super) const BOOL: &str = "'FOR SYSTEM_TIME AS OF' expression for table 't' cannot be \
    evaluated to a valid TIMESTAMP value: Unsupported cast from BOOL to TIMESTAMP";
pub(super) const NULL: &str = "'FOR SYSTEM_TIME AS OF' expression for table 't' is NULL.";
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
    assert_replies_against(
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
        Error::bigquery_string,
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
        (Type::Timestamp, ACCEPTED_OUTRIGHT),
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
        assert_replies_with(
            &catalog(),
            &declared(ty),
            &[(sql, reply)],
            Error::bigquery_string,
        );
    }

    let undeclared = AnalyzeOptions::default()
        .with_query_parameters(QueryParameters::UndeclaredNamed(NamedParameters::default()));
    assert_replies_with(
        &catalog(),
        &undeclared,
        &[
            (sql, "Query parameter 'snapshot' not found at [1:39]"),
            (
                "SELECT x FROM t FOR SYSTEM_TIME AS OF @Missing + DATE '2026-09-15'",
                "Query parameter 'Missing' not found at [1:39]",
            ),
        ],
        Error::bigquery_string,
    );

    let positional = "SELECT x FROM t FOR SYSTEM_TIME AS OF ?";
    assert_replies_with(
        &catalog(),
        &AnalyzeOptions::default().with_query_parameters(QueryParameters::UndeclaredPositional),
        &[(
            positional,
            "Positional parameters are not supported at [1:39]",
        )],
        Error::bigquery_string,
    );
    assert_replies_with(
        &catalog(),
        &AnalyzeOptions::default()
            .with_query_parameters(QueryParameters::Positional(vec![Type::Timestamp])),
        &[(positional, ACCEPTED_OUTRIGHT)],
        Error::bigquery_string,
    );
}

// BigQuery evaluates the snapshot first, through the catalog's `read_table_snapshot`. The fixture
// catalog reads no snapshots, so these answer the rule BigQuery would reach next.
#[test]
fn without_snapshot_reads_the_next_rule_answers() {
    assert_diverging_replies(&[
        (
            "SELECT x FROM t FOR SYSTEM_TIME AS OF CONCAT('bad','date')",
            "FOR SYSTEM_TIME AS OF must be of type TIMESTAMP but was of type STRING at [1:39]",
            "'FOR SYSTEM_TIME AS OF' expression for table 't' cannot be evaluated to a valid \
             TIMESTAMP value: Invalid timestamp: 'baddate'",
        ),
        (
            "SELECT x FROM t FOR SYSTEM_TIME AS OF CAST('x' AS DATE)",
            DATE,
            "Invalid date: 'x'",
        ),
        (
            "SELECT x FROM t FOR SYSTEM_TIME AS OF CAST('x' AS DATETIME)",
            "FOR SYSTEM_TIME AS OF must be of type TIMESTAMP but was of type DATETIME at [1:39]",
            "Invalid datetime string \"x\"",
        ),
        (
            "SELECT x FROM t FOR SYSTEM_TIME AS OF CONCAT(CAST(1/0 AS STRING),'')",
            "FOR SYSTEM_TIME AS OF must be of type TIMESTAMP but was of type STRING at [1:39]",
            "division by zero: 1 / 0",
        ),
        (
            "SELECT x FROM t FOR SYSTEM_TIME AS OF DATE_FROM_UNIX_DATE(CAST(1/0 AS INT64))",
            DATE,
            "division by zero: 1 / 0",
        ),
        (
            "SELECT x FROM t FOR SYSTEM_TIME AS OF IF(TRUE, NULL, NULL)",
            INT64,
            NULL,
        ),
        (
            "SELECT x FROM t FOR SYSTEM_TIME AS OF CAST('x' AS TIMESTAMP)",
            ACCEPTED_OUTRIGHT,
            "Invalid timestamp: 'x'",
        ),
    ]);
    // Within the table's time-travel window these values evaluate, so the rule after evaluation
    // is BigQuery's own answer.
    assert_service_replies(&[
        (
            "SELECT missing FROM t FOR SYSTEM_TIME AS OF CURRENT_DATE()",
            "FOR SYSTEM_TIME AS OF must be of type TIMESTAMP but was of type DATE at [1:45]",
        ),
        (
            "SELECT * FROM t FOR SYSTEM_TIME AS OF CONCAT('2026-', '09-15')",
            "FOR SYSTEM_TIME AS OF must be of type TIMESTAMP but was of type STRING at [1:39]",
        ),
    ]);
}

// The NULL rule outranks both the cast rule and the acceptance a TIMESTAMP would reach.
#[test]
fn a_null_snapshot_is_refused_with_the_null_sentence() {
    assert_service_replies(&[
        ("SELECT x FROM t FOR SYSTEM_TIME AS OF NULL", NULL),
        (
            "SELECT x FROM t FOR SYSTEM_TIME AS OF CAST(NULL AS INT64)",
            NULL,
        ),
        (
            "SELECT x FROM t FOR SYSTEM_TIME AS OF CAST(NULL AS STRING)",
            NULL,
        ),
        (
            "SELECT x FROM t FOR SYSTEM_TIME AS OF CAST(NULL AS TIMESTAMP)",
            NULL,
        ),
    ]);
}

// Like a CLONE or COPY snapshot, a query snapshot reads the missing cast before literalness, so a
// non-literal INT64, FLOAT64, NUMERIC or BOOL takes the cast branch a literal takes.
#[test]
fn a_snapshot_reads_the_missing_cast_before_literalness() {
    assert_service_replies(&[
        ("SELECT * FROM t FOR SYSTEM_TIME AS OF 1", INT64),
        (
            "SELECT * FROM t FOR SYSTEM_TIME AS OF IF(TRUE, 1, 2)",
            INT64,
        ),
        ("SELECT * FROM t FOR SYSTEM_TIME AS OF 1+1", INT64),
        (
            "SELECT * FROM t FOR SYSTEM_TIME AS OF IF(TRUE, 1.5, 2.5)",
            FLOAT64,
        ),
        (
            "SELECT * FROM t FOR SYSTEM_TIME AS OF IF(TRUE, NUMERIC '1', NUMERIC '2')",
            NUMERIC,
        ),
        ("SELECT * FROM t FOR SYSTEM_TIME AS OF TRUE", BOOL),
        (
            "SELECT * FROM t FOR SYSTEM_TIME AS OF IF(TRUE, TRUE, FALSE)",
            BOOL,
        ),
        (
            "SELECT * FROM t FOR SYSTEM_TIME AS OF DATE '2026-09-16'",
            DATE,
        ),
        (
            "SELECT * FROM t FOR SYSTEM_TIME AS OF DATETIME '2026-09-16'",
            "FOR SYSTEM_TIME AS OF must be of type TIMESTAMP but was of type DATETIME \
                 at [1:39]",
        ),
        (
            "SELECT * FROM t FOR SYSTEM_TIME AS OF '2026-09-16'",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT * FROM t FOR SYSTEM_TIME AS OF \
                 IF(TRUE, CURRENT_TIMESTAMP(), CURRENT_TIMESTAMP())",
            ACCEPTED_OUTRIGHT,
        ),
    ]);
}

#[test]
fn snapshot_evaluation_refuses_disallowed_calls_in_any_branch() {
    assert_service_replies(&[
        (
            "SELECT * FROM t FOR SYSTEM_TIME AS OF RAND()",
            "Found unsupported function call 'RAND'; failed to evaluate 'FOR SYSTEM_TIME AS OF' expression for table 't'",
        ),
        (
            "SELECT * FROM t FOR SYSTEM_TIME AS OF GENERATE_UUID()",
            "Found unsupported function call 'GENERATE_UUID'; failed to evaluate 'FOR SYSTEM_TIME AS OF' expression for table 't'",
        ),
        (
            "SELECT * FROM t FOR SYSTEM_TIME AS OF IF(TRUE,CURRENT_TIMESTAMP(),TIMESTAMP_SECONDS(CAST(RAND() AS INT64)))",
            "Found unsupported function call 'RAND'; failed to evaluate 'FOR SYSTEM_TIME AS OF' expression for table 't'",
        ),
        (
            "SELECT * FROM t FOR SYSTEM_TIME AS OF IF(TRUE,CURRENT_TIMESTAMP(),(SELECT CURRENT_TIMESTAMP()))",
            "Expected constant expression but found unsupported statement or clause; failed to evaluate 'FOR SYSTEM_TIME AS OF' expression for table 't'",
        ),
        (
            "SELECT * FROM t FOR SYSTEM_TIME AS OF ERROR('x')",
            "Found unsupported function call 'ERROR'; failed to evaluate 'FOR SYSTEM_TIME AS OF' expression for table 't'",
        ),
        (
            "SELECT * FROM t FOR SYSTEM_TIME AS OF ST_GEOGPOINT(0, 0)",
            "Found unsupported function call 'ST_GEOGPOINT'; failed to evaluate 'FOR SYSTEM_TIME AS OF' expression for table 't'",
        ),
        (
            "SELECT * FROM t FOR SYSTEM_TIME AS OF ST_GEOGFROMTEXT('POINT(0 0)')",
            "Found unsupported function call 'ST_GEOGFROMTEXT'; failed to evaluate 'FOR SYSTEM_TIME AS OF' expression for table 't'",
        ),
        (
            "SELECT * FROM t FOR SYSTEM_TIME AS OF TIMESTAMP_SECONDS(LENGTH(SESSION_USER()))",
            "Found unsupported function call 'SESSION_USER'; failed to evaluate 'FOR SYSTEM_TIME AS OF' expression for table 't'",
        ),
        (
            "UNDROP SCHEMA ds FOR SYSTEM_TIME AS OF IF(TRUE, CURRENT_TIMESTAMP(), TIMESTAMP_SECONDS(ERROR('x')))",
            "Found unsupported function call 'ERROR'",
        ),
    ]);
}

// Only calls BigQuery is known to evaluate or refuse are answered, and a known refusal anywhere
// in the expression outranks an unknown call.
#[test]
fn an_unmeasured_snapshot_call_is_unsupported() {
    assert_unsupported(&[
        "SELECT * FROM t FOR SYSTEM_TIME AS OF DATETIME_ADD(DATETIME '2024-01-01 00:00:00', INTERVAL 1 DAY)",
        "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF TIMESTAMP_SECONDS(ABS(1))",
        "UNDROP SCHEMA ds FOR SYSTEM_TIME AS OF TIMESTAMP_SECONDS(ABS(1))",
    ]);
    assert_service_replies(&[(
        "SELECT * FROM t FOR SYSTEM_TIME AS OF IF(TRUE, TIMESTAMP_SECONDS(ABS(1)), \
         TIMESTAMP_SECONDS(CAST(RAND() AS INT64)))",
        "Found unsupported function call 'RAND'; failed to evaluate 'FOR SYSTEM_TIME AS OF' \
         expression for table 't'",
    )]);
}

#[test]
fn snapshots_hide_routine_arguments_but_see_constants() {
    assert_service_replies(&[
        (
            "CREATE TABLE FUNCTION sq_scratch.tt_arg(ts TIMESTAMP) AS SELECT * FROM sq_scratch.lcc_plain FOR SYSTEM_TIME AS OF ts",
            "Unrecognized name: ts at [1:115]",
        ),
        (
            "CREATE FUNCTION sq_scratch.tt_scalar(ts TIMESTAMP) AS ((SELECT COUNT(*) FROM sq_scratch.lcc_plain FOR SYSTEM_TIME AS OF ts))",
            "Unrecognized name: ts at [1:121]",
        ),
        (
            "CREATE TABLE FUNCTION sq_scratch.tt_arg_named(ts TIMESTAMP) AS SELECT * FROM sq_scratch.lcc_plain FOR SYSTEM_TIME AS OF @ts",
            "Query parameter 'ts' not found at [1:121]",
        ),
        (
            "CREATE FUNCTION sq_scratch.tt_scalar_named(ts TIMESTAMP) AS ((SELECT COUNT(*) FROM sq_scratch.lcc_plain FOR SYSTEM_TIME AS OF @ts))",
            "Query parameter 'ts' not found at [1:127]",
        ),
        (
            "CREATE FUNCTION sq_scratch.tt_priority() AS (@other + (SELECT COUNT(*) FROM sq_scratch.lcc_plain FOR SYSTEM_TIME AS OF @missing))",
            "Query parameter 'missing' not found at [1:120]",
        ),
        (
            "CREATE FUNCTION sq_scratch.tt_priority_type() RETURNS nosuch_type AS ((SELECT COUNT(*) FROM sq_scratch.lcc_plain FOR SYSTEM_TIME AS OF @missing))",
            "Query parameter 'missing' not found at [1:136]",
        ),
    ]);
    let catalog = catalog().with_constant(bigquerysql::catalog::SimpleConstant::new(
        ["ts"],
        Type::Timestamp,
        r::Value::Timestamp(1_789_430_400_000_000_000_000),
    ));
    assert_replies_against(
        &catalog,
        &[(
            "SELECT * FROM t FOR SYSTEM_TIME AS OF ts",
            ACCEPTED_OUTRIGHT,
        )],
        Error::bigquery_string,
    );
}

#[test]
fn a_snapshot_resolves_first_and_in_an_empty_scope() {
    assert_service_replies(&[
        (
            "SELECT * FROM nosuch FOR SYSTEM_TIME AS OF missing",
            "Unrecognized name: missing at [1:44]",
        ),
        (
            "SELECT * FROM t WITH OFFSET FOR SYSTEM_TIME AS OF missing",
            "Unrecognized name: missing at [1:51]",
        ),
        (
            "SELECT * FROM t FOR SYSTEM_TIME AS OF SUM(1)",
            "Aggregate function SUM not allowed in standalone expression at [1:39]",
        ),
        (
            "SELECT * FROM t FOR SYSTEM_TIME AS OF MAX(CURRENT_TIMESTAMP()) OVER ()",
            "Analytic function not allowed in standalone expression at [1:39]",
        ),
        (
            "SELECT (SELECT COUNT(*) FROM t FOR SYSTEM_TIME AS OF outer_ts) FROM UNNEST([CURRENT_TIMESTAMP()]) outer_ts",
            "Unrecognized name: outer_ts at [1:54]",
        ),
    ]);
}

#[test]
fn a_non_catalog_operand_refuses_a_snapshot_first() {
    assert_service_replies(&[
        (
            "WITH t AS (SELECT 1 x) SELECT * FROM t FOR SYSTEM_TIME AS OF missing",
            "FOR SYSTEM_TIME AS OF cannot be used with tables defined in WITH clause at [1:40]",
        ),
        (
            "WITH t AS (SELECT 1 x) SELECT * FROM t WITH OFFSET FOR SYSTEM_TIME AS OF missing",
            "WITH OFFSET can only be used with array scans at [1:38]",
        ),
        (
            "CREATE TABLE FUNCTION sq_scratch.time_travel_tvf(tab TABLE<x INT64>) AS SELECT * FROM tab FOR SYSTEM_TIME AS OF CURRENT_TIMESTAMP()",
            "FOR SYSTEM_TIME AS OF cannot be used with TABLE parameter tab to FUNCTION at [1:91]",
        ),
        (
            "SELECT * FROM UNNEST(missing) FOR SYSTEM_TIME AS OF CURRENT_TIMESTAMP()",
            "FOR SYSTEM_TIME AS OF is not allowed with array scans at [1:31]",
        ),
        (
            "SELECT * FROM UNNEST([1]) FOR SYSTEM_TIME AS OF missing TABLESAMPLE SYSTEM (10 PERCENT)",
            "FOR SYSTEM_TIME AS OF is not allowed with array scans at [1:27]",
        ),
        (
            "SELECT * FROM (SELECT [1] arr) t, t.arr FOR SYSTEM_TIME AS OF missing TABLESAMPLE SYSTEM (10 PERCENT)",
            "FOR SYSTEM TIME is not allowed with array scan at [1:41]",
        ),
        (
            "SELECT * FROM (SELECT 1 x) t, UNNEST([1]) FOR SYSTEM_TIME AS OF CURRENT_TIMESTAMP()",
            "FOR SYSTEM TIME is not allowed with array scan at [1:43]",
        ),
        (
            "SELECT * FROM (SELECT [1] arr) t WHERE EXISTS(SELECT * FROM t.arr FOR SYSTEM_TIME AS OF CURRENT_TIMESTAMP())",
            "FOR SYSTEM_TIME AS OF is not allowed with array scans at [1:67]",
        ),
    ]);
}

struct SnapshotReadingCatalog {
    table: std::sync::Arc<dyn bigquerysql::catalog::Table>,
    reading: Result<bigquerysql::catalog::TableSnapshotReading, bigquerysql::catalog::CatalogError>,
    read: std::cell::RefCell<Vec<(String, Type, Option<Type>)>>,
}

impl SnapshotReadingCatalog {
    fn answering(
        reading: Result<
            bigquerysql::catalog::TableSnapshotReading,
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
    ) -> Result<bigquerysql::catalog::TableSnapshotReading, bigquerysql::catalog::CatalogError>
    {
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
    use bigquerysql::catalog::{CatalogError, TableSnapshotReading};

    // The catalog's refusal is unpositioned and outranks every rule after it.
    let refused = "the value the catalog refused";
    let refusing = SnapshotReadingCatalog::answering(Err(CatalogError::Failed(refused.into())));
    assert_replies_against(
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
        Error::bigquery_string,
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
    let evaluated = SnapshotReadingCatalog::answering(Ok(TableSnapshotReading::Evaluated));
    assert_replies_against(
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
                ACCEPTED_OUTRIGHT,
            ),
        ],
        Error::bigquery_string,
    );

    // A catalog that finds no table leaves the lookup to the scan, after the missing cast and the
    // type rule.
    let missing = SnapshotReadingCatalog::answering(Err(CatalogError::NotFound));
    assert_replies_against(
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
        Error::bigquery_string,
    );
}

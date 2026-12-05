use super::{
    analyzed, assert_service_replies, assert_service_replies_with_evidence, assert_well_formed,
    catalog,
};
use bigquerysql::resolved::visit::{Node, Visitable};
use bigquerysql::{
    AnalyzeOptions, Column, NamedParameters, QueryParameters, SimpleTable, Type, analyze_with,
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

#[test]
fn routine_snapshot_preflight_respects_cte_and_array_scope_before_catalog_lookup() {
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
    super::assert_replies_against(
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
        "BigQuery dry runs on 2026-09-16; unqualified lcc_plain used default dataset sq_scratch. Matching catalog tables must not override lexical CTE, array-alias, or TABLE-argument scope.",
        bigquerysql::Error::bigquery_string,
    );
}

#[test]
fn snapshots_remain_on_catalog_scans_through_sampling_and_nested_queries() {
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

#[test]
fn snapshots_require_declared_timestamp_parameters() {
    let sql = "SELECT x FROM t FOR SYSTEM_TIME AS OF @snapshot";
    let options = |ty| {
        AnalyzeOptions::default().with_query_parameters(QueryParameters::named([("snapshot", ty)]))
    };
    let accepted = analyze_with(sql, &catalog(), &options(Type::Timestamp)).unwrap();
    assert_well_formed(sql, accepted.statement());
    for ty in [Type::String, Type::Date, Type::Datetime] {
        let error = analyze_with(sql, &catalog(), &options(ty.clone())).unwrap_err();
        assert_eq!(
            error.bigquery_string(),
            format!(
                "FOR SYSTEM_TIME AS OF must be of type TIMESTAMP but was of type {} at [1:39]",
                ty.short_type_name()
            ),
            "dry runs of `SELECT * FROM sq_scratch.lcc_plain FOR SYSTEM_TIME AS OF @snapshot` on \
             bigquerytest-503519 with the parameter declared and given a value -- STRING \
             '2026-09-15', DATE '2026-09-15' and DATETIME '2026-09-15 00:00:00' -- each answer \
             the positioned type sentence at [1:58], while the same parameter declared INT64 \
             with value 1 answers `'FOR SYSTEM_TIME AS OF' expression for table \
             'sq_scratch.lcc_plain' cannot be evaluated to a valid TIMESTAMP value: Unsupported \
             cast from INT64 to TIMESTAMP` and declared TIMESTAMP is accepted. A parameter is \
             not a literal, so it takes the same branch a call does",
        );
    }
    assert_eq!(
        analyze_with(sql, &catalog(), &options(Type::Int64))
            .unwrap_err()
            .bigquery_string(),
        INT64,
        "the INT64 parameter measured beside the three above",
    );
    let options = AnalyzeOptions::default()
        .with_query_parameters(QueryParameters::UndeclaredNamed(NamedParameters::default()));
    assert_eq!(
        analyze_with(sql, &catalog(), &options)
            .unwrap_err()
            .bigquery_string(),
        "Query parameter 'snapshot' not found at [1:39]",
    );
    assert_eq!(
        analyze_with(
            "SELECT x FROM t FOR SYSTEM_TIME AS OF @Missing + DATE '2026-09-15'",
            &catalog(),
            &options
        )
        .unwrap_err()
        .bigquery_string(),
        "Query parameter 'Missing' not found at [1:39]",
    );
    let positional =
        AnalyzeOptions::default().with_query_parameters(QueryParameters::UndeclaredPositional);
    assert_eq!(
        analyze_with(
            "SELECT x FROM t FOR SYSTEM_TIME AS OF ?",
            &catalog(),
            &positional
        )
        .unwrap_err()
        .bigquery_string(),
        "Positional parameters are not supported at [1:39]",
    );
    let positional = AnalyzeOptions::default()
        .with_query_parameters(QueryParameters::Positional(vec![Type::Timestamp]));
    let sql = "SELECT x FROM t FOR SYSTEM_TIME AS OF ?";
    assert_well_formed(
        sql,
        analyze_with(sql, &catalog(), &positional)
            .unwrap()
            .statement(),
    );
}

#[test]
fn a_query_snapshot_no_catalog_evaluates_answers_the_next_rule_in_the_services_order() {
    assert_service_replies_with_evidence(
        &[
            (
                "SELECT x FROM t FOR SYSTEM_TIME AS OF CONCAT('bad','date')",
                "FOR SYSTEM_TIME AS OF must be of type TIMESTAMP but was of type STRING at [1:39]",
            ),
            (
                "SELECT x FROM t FOR SYSTEM_TIME AS OF CAST('x' AS DATE)",
                "FOR SYSTEM_TIME AS OF must be of type TIMESTAMP but was of type DATE at [1:39]",
            ),
            (
                "SELECT x FROM t FOR SYSTEM_TIME AS OF CAST('x' AS DATETIME)",
                "FOR SYSTEM_TIME AS OF must be of type TIMESTAMP but was of type DATETIME \
                 at [1:39]",
            ),
            (
                "SELECT x FROM t FOR SYSTEM_TIME AS OF CONCAT(CAST(1/0 AS STRING),'')",
                "FOR SYSTEM_TIME AS OF must be of type TIMESTAMP but was of type STRING at [1:39]",
            ),
            (
                "SELECT x FROM t FOR SYSTEM_TIME AS OF DATE_FROM_UNIX_DATE(CAST(1/0 AS INT64))",
                "FOR SYSTEM_TIME AS OF must be of type TIMESTAMP but was of type DATE at [1:39]",
            ),
            (
                "SELECT missing FROM t FOR SYSTEM_TIME AS OF CURRENT_DATE()",
                "FOR SYSTEM_TIME AS OF must be of type TIMESTAMP but was of type DATE at [1:45]",
            ),
            (
                "SELECT * FROM t FOR SYSTEM_TIME AS OF CONCAT('2026-', '09-15')",
                "FOR SYSTEM_TIME AS OF must be of type TIMESTAMP but was of type STRING at [1:39]",
            ),
            (
                "SELECT x FROM t FOR SYSTEM_TIME AS OF IF(TRUE, NULL, NULL)",
                INT64,
            ),
            (
                "SELECT x FROM t FOR SYSTEM_TIME AS OF CAST('x' AS TIMESTAMP)",
                super::ACCEPTED_OUTRIGHT,
            ),
        ],
        "declared divergences of a catalog that does not read table snapshots, dry runs on \
         bigquerytest-503519, 2026-09-17, over `sq_scratch.zz_lcc_plain`. The service \
         evaluates the snapshot expression first and answers `Invalid timestamp: 'baddate'` \
         (carried under the cast rule's own `... cannot be evaluated to a valid TIMESTAMP \
         value:` prefix), `Invalid date: 'x'`, `Invalid datetime string \"x\"`, `division by \
         zero: 1 / 0` twice, `'FOR SYSTEM_TIME AS OF' expression for table \
         'sq_scratch.zz_lcc_plain' is NULL.` and `Invalid timestamp: 'x'`. Evaluating is the \
         catalog's `read_table_snapshot`, which smallquery-engine answers and the frontend's \
         own catalogs do not, so the frontend alone answers the rule the service would reach \
         next; the CLONE path answers the same way for the same spellings. Only \
         `CURRENT_DATE()` under a select-list name error and `CONCAT('2026-', '09-15')` are \
         not evaluation failures at all -- those two are the service's own answer while their \
         values are inside the table's window, and the second is a STRING the service still \
         refuses for its type. `CAST('x' AS TIMESTAMP)` is the one row the frontend alone \
         accepts",
    );
}

#[test]
fn a_query_snapshot_that_is_a_null_literal_is_refused_with_the_services_null_sentence() {
    assert_service_replies_with_evidence(
        &[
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
        ],
        "dry runs on bigquerytest-503519, 2026-09-17, over `sq_scratch.zz_lcc_plain`: each of \
         the four answers `'FOR SYSTEM_TIME AS OF' expression for table \
         'sq_scratch.zz_lcc_plain' is NULL.` on a query and on a CLONE alike, so the NULL rule \
         outranks the cast rule that `CAST(NULL AS INT64)` would otherwise reach and the \
         acceptance that `CAST(NULL AS TIMESTAMP)` would otherwise reach",
    );
}

#[test]
fn a_query_snapshot_reads_the_cast_it_lacks_before_its_literalness_as_a_table_snapshot_does() {
    assert_service_replies_with_evidence(
        &[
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
                "FOR SYSTEM_TIME AS OF must be of type TIMESTAMP but was of type DATE at [1:39]",
            ),
            (
                "SELECT * FROM t FOR SYSTEM_TIME AS OF DATETIME '2026-09-16'",
                "FOR SYSTEM_TIME AS OF must be of type TIMESTAMP but was of type DATETIME \
                 at [1:39]",
            ),
            (
                "SELECT * FROM t FOR SYSTEM_TIME AS OF '2026-09-16'",
                super::ACCEPTED_OUTRIGHT,
            ),
            (
                "SELECT * FROM t FOR SYSTEM_TIME AS OF \
                 IF(TRUE, CURRENT_TIMESTAMP(), CURRENT_TIMESTAMP())",
                super::ACCEPTED_OUTRIGHT,
            ),
        ],
        "dry runs on bigquerytest-503519, 2026-09-17, over `sq_scratch.zz_lcc_plain`. A query's \
         own snapshot answers the same sentence a CLONE or COPY snapshot answers for every one \
         of these spellings, so the two table paths read the missing cast in the same place: \
         before literalness, which is why a non-literal INT64, FLOAT64, NUMERIC or BOOL takes \
         the cast branch a literal takes. UNDROP SCHEMA reads none of it -- every non-TIMESTAMP \
         spelling measured on it, literal or not, answers the positioned type sentence, so the \
         cast rule is the two table paths' alone and is not split on literalness on any of the \
         three",
    );
}

#[test]
fn snapshot_evaluation_rejects_disallowed_nodes_even_in_an_unselected_branch() {
    assert_service_replies(&[
        ("SELECT * FROM t FOR SYSTEM_TIME AS OF 1", INT64),
        ("SELECT * FROM t FOR SYSTEM_TIME AS OF TRUE", BOOL),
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

#[test]
fn a_snapshot_call_not_measured_either_way_is_unsupported_rather_than_assumed_evaluable() {
    for sql in [
        "SELECT * FROM t FOR SYSTEM_TIME AS OF DATETIME_ADD(DATETIME '2024-01-01 00:00:00', INTERVAL 1 DAY)",
        "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF TIMESTAMP_SECONDS(ABS(1))",
        "UNDROP SCHEMA ds FOR SYSTEM_TIME AS OF TIMESTAMP_SECONDS(ABS(1))",
    ] {
        let error = super::rejected_against(&catalog(), sql);
        assert!(
            error.is_unsupported(),
            "only calls BigQuery was measured to evaluate, or to refuse, are answered: {sql}: \
             {error}",
        );
    }
    assert!(
        super::rejected_against(
            &catalog(),
            "SELECT * FROM t FOR SYSTEM_TIME AS OF IF(TRUE, TIMESTAMP_SECONDS(ABS(1)), \
             TIMESTAMP_SECONDS(CAST(RAND() AS INT64)))",
        )
        .bigquery_string()
        .starts_with("Found unsupported function call 'RAND'"),
        "a measured refusal anywhere in the expression outranks an unmeasured call",
    );
}

#[test]
fn routine_arguments_are_hidden_while_script_catalog_constants_remain_visible() {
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
    ]);
    assert_service_replies(&[
        (
            "CREATE FUNCTION sq_scratch.tt_priority() AS (@other + (SELECT COUNT(*) FROM sq_scratch.lcc_plain FOR SYSTEM_TIME AS OF @missing))",
            "Query parameter 'missing' not found at [1:120]",
        ),
        (
            "CREATE FUNCTION sq_scratch.tt_priority_type() RETURNS nosuch_type AS ((SELECT COUNT(*) FROM sq_scratch.lcc_plain FOR SYSTEM_TIME AS OF @missing))",
            "Query parameter 'missing' not found at [1:136]",
        ),
    ]);
    let catalog = catalog().with_constant(bigquerysql::SimpleConstant::new(
        ["ts"],
        Type::Timestamp,
        r::Value::Timestamp(1_789_430_400_000_000_000_000),
    ));
    let sql = "SELECT * FROM t FOR SYSTEM_TIME AS OF ts";
    assert_well_formed(
        sql,
        bigquerysql::analyze(sql, &catalog).unwrap().statement(),
    );
}

#[test]
fn snapshot_resolution_precedes_catalog_and_offset_checks_in_an_empty_scope() {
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
            "SELECT * FROM t FOR SYSTEM_TIME AS OF DATE '2026-09-15'",
            "FOR SYSTEM_TIME AS OF must be of type TIMESTAMP but was of type DATE at [1:39]",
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
fn non_catalog_operands_reject_snapshots_before_resolving_the_expression() {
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
    table: std::sync::Arc<dyn bigquerysql::Table>,
    reading: Result<bigquerysql::TableSnapshotReading, bigquerysql::CatalogError>,
    read: std::cell::RefCell<Vec<(String, Type, Option<Type>)>>,
}

impl SnapshotReadingCatalog {
    fn answering(
        reading: Result<bigquerysql::TableSnapshotReading, bigquerysql::CatalogError>,
    ) -> super::catalog_stub::StubCatalog<Self> {
        super::catalog_stub::StubCatalog(SnapshotReadingCatalog {
            table: std::sync::Arc::new(SimpleTable::new("t", vec![Column::new("x", Type::Int64)])),
            reading,
            read: std::cell::RefCell::new(Vec::new()),
        })
    }
}

impl super::catalog_stub::CatalogAnswers for SnapshotReadingCatalog {
    fn unanswered(&self, _path: &[&str]) -> bigquerysql::CatalogError {
        bigquerysql::CatalogError::NotFound
    }

    fn find_table(
        &self,
        path: &[&str],
    ) -> Result<std::sync::Arc<dyn bigquerysql::Table>, bigquerysql::CatalogError> {
        match path {
            ["t"] => Ok(std::sync::Arc::clone(&self.table)),
            _ => Err(bigquerysql::CatalogError::NotFound),
        }
    }

    fn read_table_snapshot(
        &self,
        snapshot: &bigquerysql::TableSnapshot<'_>,
    ) -> Result<bigquerysql::TableSnapshotReading, bigquerysql::CatalogError> {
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
fn a_catalog_reads_a_table_snapshot_before_the_type_rule_and_the_missing_cast() {
    use bigquerysql::{CatalogError, TableSnapshotReading};

    let refusing = SnapshotReadingCatalog::answering(Err(CatalogError::Failed(
        "the value the catalog refused".into(),
    )));
    for sql in [
        "SELECT * FROM t FOR SYSTEM_TIME AS OF CAST('x' AS DATE)",
        "SELECT * FROM t FOR SYSTEM_TIME AS OF 1/0",
        "SELECT * FROM t FOR SYSTEM_TIME AS OF CURRENT_TIMESTAMP()",
        "CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF CAST('x' AS DATE)",
    ] {
        assert_eq!(
            super::rejected_against(&refusing, sql).bigquery_string(),
            "the value the catalog refused",
            "the catalog's refusal is unpositioned and outranks every rule after it: {sql}",
        );
    }
    assert_eq!(
        *refusing.0.read.borrow(),
        [
            ("t".to_owned(), Type::Date, Some(Type::Timestamp)),
            ("t".to_owned(), Type::Float64, None),
            ("t".to_owned(), Type::Timestamp, Some(Type::Timestamp)),
            ("t".to_owned(), Type::Date, Some(Type::Timestamp)),
        ],
        "the catalog is handed the cast to TIMESTAMP exactly when one exists",
    );

    let evaluated = SnapshotReadingCatalog::answering(Ok(TableSnapshotReading::Evaluated));
    super::assert_replies_against(
        &evaluated,
        &[
            (
                "SELECT * FROM t FOR SYSTEM_TIME AS OF CAST('x' AS DATE)",
                "FOR SYSTEM_TIME AS OF must be of type TIMESTAMP but was of type DATE at [1:39]",
            ),
            ("SELECT * FROM t FOR SYSTEM_TIME AS OF NULL", INT64),
            ("SELECT * FROM t FOR SYSTEM_TIME AS OF 1/0", FLOAT64),
            (
                "SELECT * FROM t FOR SYSTEM_TIME AS OF CURRENT_TIMESTAMP()",
                super::ACCEPTED_OUTRIGHT,
            ),
        ],
        "a catalog that evaluated the snapshot leaves the NULL rule to itself, so the front end \
         answers only the missing cast and the type rule after it",
        bigquerysql::Error::bigquery_string,
    );

    let missing = SnapshotReadingCatalog::answering(Err(CatalogError::NotFound));
    super::assert_replies_against(
        &missing,
        &[
            (
                "SELECT * FROM u FOR SYSTEM_TIME AS OF CURRENT_TIMESTAMP()",
                "Table not found: u at [1:15]",
            ),
            (
                "SELECT * FROM u FOR SYSTEM_TIME AS OF CAST('x' AS DATE)",
                "FOR SYSTEM_TIME AS OF must be of type TIMESTAMP but was of type DATE at [1:39]",
            ),
            (
                "SELECT * FROM u FOR SYSTEM_TIME AS OF NULL",
                "'FOR SYSTEM_TIME AS OF' expression for table 'u' cannot be evaluated to a valid \
                 TIMESTAMP value: Unsupported cast from INT64 to TIMESTAMP",
            ),
        ],
        "a catalog that evaluated the snapshot but found no table leaves the lookup to the \
         scan, after the missing cast and the type rule",
        bigquerysql::Error::bigquery_string,
    );
}

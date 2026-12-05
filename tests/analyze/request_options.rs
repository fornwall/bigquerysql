use super::catalog_stub::{CatalogAnswers, StubCatalog};
use bigquerysql::{
    AnalyzeOptions, Catalog, Column, ParsedIn, SimpleCatalog, SimpleTable, Type,
    catalog::{CatalogError, SnapshotReading, Table, TableSnapshot, TableSnapshotReading},
    resolved as r,
};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::Arc;

struct RequestCatalog {
    values: RefCell<VecDeque<Result<r::Value, CatalogError>>>,
    events: RefCell<Vec<String>>,
    reject_windows: bool,
}

impl RequestCatalog {
    fn answering(
        values: Vec<Result<r::Value, CatalogError>>,
        reject_windows: bool,
    ) -> StubCatalog<Self> {
        StubCatalog(Self {
            values: RefCell::new(values.into()),
            events: RefCell::new(Vec::new()),
            reject_windows,
        })
    }
}

impl CatalogAnswers for RequestCatalog {
    fn unanswered(&self, _path: &[&str]) -> CatalogError {
        CatalogError::NotFound
    }

    fn find_table(&self, path: &[&str]) -> Result<Arc<dyn Table>, CatalogError> {
        self.events
            .borrow_mut()
            .push(format!("table:{}", path.join(".")));
        if path == ["missing"] {
            return Err(CatalogError::NotFound);
        }
        Ok(Arc::new(SimpleTable::new(
            path.join("."),
            vec![Column::new("x", Type::Int64)],
        )))
    }

    fn read_table_snapshot(
        &self,
        snapshot: &TableSnapshot<'_>,
    ) -> Result<TableSnapshotReading, CatalogError> {
        self.events
            .borrow_mut()
            .push(format!("{:?}:{}", snapshot.reading, snapshot.written_path));
        if self.reject_windows && snapshot.reading == SnapshotReading::TimeAndTable {
            return Err(CatalogError::Failed(
                format!("window:{}", snapshot.written_path).into(),
            ));
        }
        Ok(TableSnapshotReading::Evaluated)
    }

    fn evaluate_request_option(
        &self,
        option: &r::ResolvedOption,
    ) -> Result<Option<r::Value>, CatalogError> {
        assert_eq!(option.value.ty(), &Type::String);
        self.events
            .borrow_mut()
            .push(format!("key:{:?}", option.value));
        self.values
            .borrow_mut()
            .pop_front()
            .expect("one answer per key")
            .map(Some)
    }
}

fn request(sql: &str, catalog: &dyn Catalog) -> bigquerysql::Result<bigquerysql::Analysis> {
    let parsed = bigquerysql::parse(sql)?;
    bigquerysql::service::analyze_request(
        ParsedIn::new(&parsed, sql),
        catalog,
        &AnalyzeOptions::default(),
    )
}

#[test]
fn request_keys_require_runtime_capability_but_structural_analysis_does_not() {
    let sql = "CREATE TABLE d.t OPTIONS(kms_key_name=REVERSE('')) AS SELECT 1 x";
    let catalog = SimpleCatalog::new();
    assert!(bigquerysql::analyze(sql, &catalog).is_ok());
    let error = request(sql, &catalog).unwrap_err();
    assert!(error.is_unsupported());
    assert!(
        error
            .to_string()
            .contains("requires a Catalog runtime evaluator")
    );
}

#[test]
fn successful_request_keeps_the_evaluated_key_as_a_literal() {
    let catalog = RequestCatalog::answering(vec![Ok(r::Value::Null)], false);
    let result = request(
        "CREATE TABLE d.t OPTIONS(kms_key_name=REVERSE('')) AS SELECT 1 x",
        &catalog,
    )
    .unwrap();
    let r::Statement::CreateTableAsSelect(create) = result.statement() else {
        panic!("CTAS");
    };
    assert_eq!(
        create.base.option_list[0].value,
        r::Expr::Literal {
            value: r::Value::Null,
            ty: Type::String,
            has_explicit_type: true,
            float_literal_id: Default::default(),
        }
    );
    assert_eq!(catalog.0.events.borrow().len(), 1);
}

#[test]
fn duplicate_keys_evaluate_in_written_order_before_ordinary_duplicate_validation() {
    let catalog = RequestCatalog::answering(
        vec![Ok(r::Value::String("bad".to_owned())), Ok(r::Value::Null)],
        false,
    );
    let error = request(
        "CREATE TABLE d.t OPTIONS(kms_key_name=REVERSE(''), kms_key_name=LOWER('')) AS SELECT 1 x",
        &catalog,
    )
    .unwrap_err();
    assert_eq!(
        error.message(),
        "'kms_key_name' is specified more than once in table OPTIONS"
    );
    let events = catalog.0.events.borrow();
    assert!(events[0].to_lowercase().contains("reverse"), "{events:?}");
    assert!(events[1].to_lowercase().contains("lower"), "{events:?}");
}

#[test]
fn key_runtime_failure_precedes_source_lookup_and_keeps_catalog_failure_kind() {
    let catalog = RequestCatalog::answering(
        vec![Err(CatalogError::Failed("key runtime failure".into()))],
        false,
    );
    let error = request(
        "CREATE TABLE d.t OPTIONS(kms_key_name=REVERSE('')) AS SELECT nope FROM missing",
        &catalog,
    )
    .unwrap_err();
    assert_eq!(
        error.analysis_kind(),
        Some(bigquerysql::AnalysisKind::CatalogFailure)
    );
    assert_eq!(error.message(), "key runtime failure");
    assert_eq!(catalog.0.events.borrow().len(), 1);
}

#[test]
fn snapshot_times_then_keys_then_all_tables_then_sorted_windows() {
    let catalog = RequestCatalog::answering(vec![Ok(r::Value::String("bad".to_owned()))], true);
    let error = request("CREATE TABLE d.t OPTIONS(kms_key_name=REVERSE('dab')) AS SELECT nope FROM z AS z FOR SYSTEM_TIME AS OF CURRENT_TIMESTAMP() CROSS JOIN a AS a FOR SYSTEM_TIME AS OF CURRENT_TIMESTAMP()", &catalog).unwrap_err();
    assert_eq!(error.message(), "window:a");
    let events = catalog.0.events.borrow();
    assert_eq!(&events[..2], ["TimeOnly:z", "TimeOnly:a"]);
    assert!(events[2].starts_with("key:"), "{events:?}");
    let window = events
        .iter()
        .position(|event| event == "TimeAndTable:a")
        .unwrap();
    for table in ["table:a", "table:z"] {
        assert!(
            events.iter().position(|event| event == table).unwrap() < window,
            "{events:?}"
        );
    }
}

#[test]
fn missing_source_precedes_existing_snapshot_window() {
    let catalog = RequestCatalog::answering(vec![Ok(r::Value::String("bad".to_owned()))], true);
    let error = request("CREATE TABLE d.t OPTIONS(kms_key_name=REVERSE('dab')) AS SELECT nope FROM a AS a FOR SYSTEM_TIME AS OF CURRENT_TIMESTAMP() CROSS JOIN missing", &catalog).unwrap_err();
    assert!(error.to_string().contains("missing"), "{error}");
    assert!(
        !catalog
            .0
            .events
            .borrow()
            .iter()
            .any(|event| event.starts_with("TimeAndTable:"))
    );
}

#[test]
fn hinted_ctas_evaluates_the_key_before_ordinary_hint_validation() {
    let catalog = RequestCatalog::answering(
        vec![Err(CatalogError::Failed("hinted key failure".into()))],
        false,
    );
    let error = request(
        "@{foo=1} CREATE TABLE d.t OPTIONS(kms_key_name=REVERSE('')) AS SELECT 1 x",
        &catalog,
    )
    .unwrap_err();
    assert_eq!(error.message(), "hinted key failure");
    assert_eq!(catalog.0.events.borrow().len(), 1);
}

#[test]
fn a_request_evaluator_cannot_return_the_wrong_option_type() {
    let catalog = RequestCatalog::answering(vec![Ok(r::Value::Int64(1))], false);
    let error = request(
        "CREATE TABLE d.t OPTIONS(kms_key_name=REVERSE('')) AS SELECT 1 x",
        &catalog,
    )
    .unwrap_err();
    assert_eq!(
        error.message(),
        "Request option evaluator returned a non-STRING kms_key_name"
    );
}

#[test]
fn request_options_refuse_unavailable_constant_evaluator_operations_before_execution() {
    for (expression, message) in [
        (
            "ARRAY_FIRST([1])",
            "Expected constant expression but found unsupported statement or clause",
        ),
        (
            "ARRAY_LAST([1])",
            "Expected constant expression but found unsupported statement or clause",
        ),
        (
            "ARRAY_FIRST_N([1],1)",
            "Expected constant expression but found unsupported statement or clause",
        ),
        (
            "ARRAY_SLICE([1],0,1)",
            "Expected constant expression but found unsupported statement or clause",
        ),
        (
            "ARRAY_TO_STRING(['a'],',')",
            "Found unsupported function call 'ARRAY_TO_STRING'",
        ),
        (
            "EDIT_DISTANCE('a','b')",
            "Found unsupported function call 'EDIT_DISTANCE'",
        ),
        (
            "GENERATE_ARRAY(1,2)",
            "Found unsupported function call 'GENERATE_ARRAY'",
        ),
        (
            "GENERATE_DATE_ARRAY(DATE '2020-01-01',DATE '2020-01-02')",
            "Found unsupported function call 'GENERATE_DATE_ARRAY'",
        ),
        (
            "GENERATE_TIMESTAMP_ARRAY(TIMESTAMP '2020-01-01',TIMESTAMP '2020-01-02',INTERVAL 1 DAY)",
            "Found unsupported function call 'GENERATE_TIMESTAMP_ARRAY'",
        ),
        (
            "GENERATE_RANGE_ARRAY(RANGE(DATE '2020-01-01',DATE '2020-01-03'),INTERVAL 1 DAY)",
            "Found unsupported function call 'GENERATE_RANGE_ARRAY'",
        ),
        (
            "CONTAINS_SUBSTR('abc','a')",
            "Function not found: CONTAINS_SUBSTR",
        ),
        (
            "KEYS.NEW_KEYSET('AEAD_AES_GCM_256')",
            "Found unsupported function call 'KEYS.NEW_KEYSET'",
        ),
        (
            "AEAD.ENCRYPT(b'k', 'p', 'a')",
            "Found unsupported function call 'AEAD.ENCRYPT'",
        ),
        (
            "DETERMINISTIC_ENCRYPT(b'k', b'p', b'a')",
            "Found unsupported function call 'DETERMINISTIC_ENCRYPT'",
        ),
        ("LPAD('a', 1)", "Found unsupported function call 'LPAD'"),
        (
            "REGEXP_REPLACE('a', 'a', 'a')",
            "Found unsupported function call 'REGEXP_REPLACE'",
        ),
        (
            "S2_CELLIDFROMPOINT(NULL)",
            "Found unsupported function call 'S2_CELLIDFROMPOINT'",
        ),
        ("ST_AREA(NULL)", "Found unsupported function call 'ST_AREA'"),
        (
            "('a' LIKE ANY ('b'))",
            "Expected constant expression but found unsupported statement or clause",
        ),
        (
            "GREATEST(COLLATE('a', 'und:ci'), 'b')",
            "Collation is not supported for function: greatest",
        ),
        ("ML.LP_NORM([1])", "Function not found: ML.LP_NORM"),
        (
            "ARRAY_INCLUDES([1], 1)",
            "Expected constant expression but found unsupported statement or clause",
        ),
        (
            "ARRAY_INCLUDES_ANY([1], [1])",
            "Expected constant expression but found unsupported statement or clause",
        ),
        (
            "ARRAY_INCLUDES_ALL([1], [1])",
            "Expected constant expression but found unsupported statement or clause",
        ),
    ] {
        let catalog = RequestCatalog::answering(Vec::new(), false);
        let sql = format!(
            "CREATE TABLE d.t OPTIONS(kms_key_name=IF({expression} IS NULL,'','bad')) AS SELECT nope"
        );
        let error = request(&sql, &catalog).unwrap_err();
        assert_eq!(
            error.message(),
            format!("{message}; failed to set 'kms_key_name' in OPTIONS()"),
            "{expression}: dry runs on 2026-10-14 and 2026-10-21 against bigquerytest-503519 of \
             CREATE TABLE sq_scratch.<t> OPTIONS(kms_key_name=IF(<expression> IS NULL,'','bad')) AS \
             SELECT missing_name"
        );
        assert!(catalog.0.events.borrow().is_empty());
    }
}

#[test]
fn request_option_literals_use_the_evaluators_time_zone() {
    struct ZonedCatalog;
    impl CatalogAnswers for ZonedCatalog {
        fn unanswered(&self, _: &[&str]) -> CatalogError {
            CatalogError::NotFound
        }
        fn request_option_time_zone(&self) -> Option<bigquerysql::TimeZone> {
            Some(bigquerysql::TimeZone::parse("+03").unwrap())
        }
        fn evaluate_request_option(
            &self,
            option: &r::ResolvedOption,
        ) -> Result<Option<r::Value>, CatalogError> {
            assert!(
                r::visit::Node::Expr(&option.value)
                    .descendants()
                    .any(|node| matches!(
                        node,
                        r::visit::Node::Expr(r::Expr::Literal {
                            value: r::Value::Timestamp(0),
                            ..
                        })
                    ))
            );
            Ok(Some(r::Value::Null))
        }
    }
    request(
        "CREATE TABLE d.t OPTIONS(kms_key_name=FORMAT_TIMESTAMP('%s', TIMESTAMP '1970-01-01 03:00:00')) AS SELECT 1 x",
        &StubCatalog(ZonedCatalog),
    )
    .unwrap();
}

#[test]
fn materialized_view_option_evaluator_must_preserve_composite_value_types() {
    struct TypedCatalog(r::Value);
    impl CatalogAnswers for TypedCatalog {
        fn unanswered(&self, _path: &[&str]) -> CatalogError {
            CatalogError::NotFound
        }
        fn find_table(&self, _path: &[&str]) -> Result<Arc<dyn Table>, CatalogError> {
            Ok(Arc::new(SimpleTable::new(
                "source",
                vec![Column::new("x", Type::Int64)],
            )))
        }
        fn evaluate_request_option(
            &self,
            _option: &r::ResolvedOption,
        ) -> Result<Option<r::Value>, CatalogError> {
            Ok(Some(self.0.clone()))
        }
    }
    let sql =
        "CREATE MATERIALIZED VIEW d.mv OPTIONS(labels=[('key', 'value')]) AS SELECT x FROM source";
    for value in [
        r::Value::String("wrong".to_owned()),
        r::Value::Array(vec![r::Value::Struct(vec![r::Value::String(
            "key".to_owned(),
        )])]),
        r::Value::Array(vec![r::Value::Struct(vec![
            r::Value::String("key".to_owned()),
            r::Value::Int64(1),
        ])]),
    ] {
        assert_eq!(
            request(sql, &StubCatalog(TypedCatalog(value)))
                .unwrap_err()
                .to_string(),
            "analysis error: The request option evaluator returned a value with an incompatible type"
        );
    }
    request(
        sql,
        &StubCatalog(TypedCatalog(r::Value::Array(vec![r::Value::Struct(vec![
            r::Value::String("key".to_owned()),
            r::Value::String("value".to_owned()),
        ])]))),
    )
    .unwrap();
}

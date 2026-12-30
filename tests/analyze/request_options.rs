use super::{request, tree};
use crate::schema::table;
use bigquerysql::ErrorKind;
use bigquerysql::{
    Catalog, SimpleCatalog, Type,
    catalog::{
        CatalogError, ConstantEvaluation, ConstantEvaluator, SnapshotChecks, Table, TableSnapshot,
    },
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
    fn answering(values: Vec<Result<r::Value, CatalogError>>, reject_windows: bool) -> Self {
        Self {
            values: RefCell::new(values.into()),
            events: RefCell::new(Vec::new()),
            reject_windows,
        }
    }
}

impl Catalog for RequestCatalog {
    fn find_table(&self, path: &[&str]) -> Result<Arc<dyn Table>, CatalogError> {
        self.events
            .borrow_mut()
            .push(format!("table:{}", path.join(".")));
        if path == ["missing"] {
            return Err(CatalogError::NotFound);
        }
        Ok(Arc::new(table(&path.join("."), "x INT64")))
    }

    fn read_table_snapshot(&self, snapshot: &TableSnapshot<'_>) -> Result<(), CatalogError> {
        let table = snapshot.table_path.join(".");
        self.events
            .borrow_mut()
            .push(format!("{:?}:{table}", snapshot.checks));
        if self.reject_windows && snapshot.checks == SnapshotChecks::TimeAndTable {
            return Err(CatalogError::Failed(format!("window:{table}").into()));
        }
        Ok(())
    }

    fn evaluate_constant(
        &self,
        value: &r::Expr,
        evaluator: ConstantEvaluator,
    ) -> Result<ConstantEvaluation, CatalogError> {
        assert_eq!(value.ty(), &Type::String);
        assert_eq!(evaluator, ConstantEvaluator::Request);
        self.events.borrow_mut().push(format!("key:{value:?}"));
        self.values
            .borrow_mut()
            .pop_front()
            .expect("one answer per key")
            .map(ConstantEvaluation::Evaluated)
    }
}

/// Analyzes a request whose encryption key holds `expression`, which must not reach the evaluator.
pub(crate) fn unevaluated_key(expression: &str) -> bigquerysql::Result<String> {
    let sql = format!(
        "CREATE TABLE d.t OPTIONS(kms_key_name=IF({expression} IS NULL,'','bad')) AS SELECT nope"
    );
    let catalog = RequestCatalog::answering(Vec::new(), false);
    let analysis = request(&sql, &catalog);
    assert!(catalog.events.borrow().is_empty());
    Ok(analysis?.statement().debug_string())
}

#[test]
fn only_request_analysis_needs_a_key_evaluator() {
    let sql = "CREATE TABLE d.t OPTIONS(kms_key_name=REVERSE('')) AS SELECT 1 x";
    let catalog = SimpleCatalog::new();
    assert!(bigquerysql::analyze(sql, &catalog).is_ok());
    let error = request(sql, &catalog).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Unsupported);
    assert!(error.to_string().contains("the catalog did not evaluate"));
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
    assert_eq!(catalog.events.borrow().len(), 1);
}

#[test]
fn a_location_that_is_no_literal_is_evaluated_before_analysis() {
    let sql = "CREATE SCHEMA s OPTIONS(location=LOWER('NOWHERE'), description=1)";
    // A failing request evaluates it once more, to tell which of its errors comes first.
    let locations = vec![Ok(r::Value::String("nowhere".to_owned())); 2];
    let error = request(sql, &RequestCatalog::answering(locations, false)).unwrap_err();
    assert_eq!(error.to_string(), "Invalid location 'nowhere' at [1:1]");
    let error = request(sql, &SimpleCatalog::new()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Unsupported);
}

#[test]
fn a_malformed_key_is_reported_before_the_query_is_analyzed() {
    let catalog = RequestCatalog::answering(vec![Ok(r::Value::String("bad".to_owned()))], false);
    let error = request(
        "CREATE TABLE d.t OPTIONS(kms_key_name=REVERSE('dab')) AS SELECT missing_column",
        &catalog,
    )
    .unwrap_err();
    let expected = "KMS key should be in the following format: projects/[project]/";
    assert!(error.message().starts_with(expected), "{error}");
}

#[test]
fn a_load_evaluates_the_key_even_when_the_destination_will_be_refused() {
    let sql =
        "LOAD DATA INTO TEMP TABLE t OPTIONS(kms_key_name=REVERSE('dab')) FROM FILES(format='CSV')";
    let catalog = RequestCatalog::answering(vec![Ok(r::Value::String("bad".to_owned()))], false);
    let error = request(sql, &catalog).unwrap_err();
    assert_eq!(
        error.message(),
        "Use of LOAD DATA statement with TEMP TABLE requires a script or session"
    );
    assert_eq!(catalog.events.borrow().len(), 1);
}

#[test]
fn a_load_checks_the_key_before_requiring_a_source_uri() {
    let sql = "LOAD DATA INTO d.t OPTIONS(kms_key_name=REVERSE('dab')) FROM FILES(format='CSV')";
    let catalog = RequestCatalog::answering(vec![Ok(r::Value::String("bad".to_owned()))], false);
    let error = request(sql, &catalog).unwrap_err();
    let expected = "KMS key should be in the following format: projects/[project]/";
    assert!(error.message().starts_with(expected), "{error}");
}

#[test]
fn duplicate_keys_evaluate_in_written_order_before_the_duplicate_check() {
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
    let events = catalog.events.borrow();
    assert!(events[0].to_lowercase().contains("reverse"), "{events:?}");
    assert!(events[1].to_lowercase().contains("lower"), "{events:?}");
}

#[test]
fn a_key_failure_precedes_source_lookup_as_a_catalog_failure() {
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
        error.kind(),
        ErrorKind::Analysis(bigquerysql::AnalysisKind::CatalogFailure)
    );
    assert_eq!(error.message(), "key runtime failure");
    assert_eq!(catalog.events.borrow().len(), 1);
}

#[test]
fn request_evaluation_orders_times_keys_tables_then_windows() {
    let catalog = RequestCatalog::answering(vec![Ok(r::Value::String("bad".to_owned()))], true);
    let error = request("CREATE TABLE d.t OPTIONS(kms_key_name=REVERSE('dab')) AS SELECT nope FROM z AS z FOR SYSTEM_TIME AS OF CURRENT_TIMESTAMP() CROSS JOIN a AS a FOR SYSTEM_TIME AS OF CURRENT_TIMESTAMP()", &catalog).unwrap_err();
    assert_eq!(error.message(), "window:a");
    let events = catalog.events.borrow();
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
            .events
            .borrow()
            .iter()
            .any(|event| event.starts_with("TimeAndTable:"))
    );
}

#[test]
fn a_hinted_ctas_evaluates_the_key_before_hint_validation() {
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
    assert_eq!(catalog.events.borrow().len(), 1);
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
        "The catalog evaluated a constant to a value of another type"
    );
}

#[test]
fn request_option_literals_use_the_evaluators_time_zone() {
    struct ZonedCatalog;
    impl Catalog for ZonedCatalog {
        fn request_option_time_zone(&self) -> Option<bigquerysql::TimeZone> {
            Some(bigquerysql::TimeZone::parse("+03").unwrap())
        }
        fn evaluate_constant(
            &self,
            value: &r::Expr,
            _evaluator: ConstantEvaluator,
        ) -> Result<ConstantEvaluation, CatalogError> {
            assert!(
                r::visit::Node::Expr(value)
                    .descendants()
                    .any(|node| matches!(
                        node,
                        r::visit::Node::Expr(r::Expr::Literal {
                            value: r::Value::Timestamp(0),
                            ..
                        })
                    ))
            );
            Ok(ConstantEvaluation::Evaluated(r::Value::Null))
        }
    }
    request(
        "CREATE TABLE d.t OPTIONS(kms_key_name=FORMAT_TIMESTAMP('%s', TIMESTAMP '1970-01-01 03:00:00')) AS SELECT 1 x",
        &ZonedCatalog,
    )
    .unwrap();
    // So do those of a default value, but not those of an option that is evaluated later.
    let columns = "a TIMESTAMP DEFAULT '1970-01-01 03:00:00'";
    let default = tree(&ZonedCatalog, &format!("CREATE TABLE d.t ({columns})")).unwrap();
    assert!(default.contains("Timestamp(0)"), "{default}");
    let option = "description = CAST(TIMESTAMP '1970-01-01 00:00:00' AS STRING)";
    let option = tree(
        &ZonedCatalog,
        &format!("ALTER VIEW d.v SET OPTIONS({option})"),
    )
    .unwrap();
    assert!(option.contains("1970-01-01 00:00:00+00"), "{option}");
}

#[test]
fn an_evaluated_option_must_keep_its_composite_type() {
    struct TypedCatalog(r::Value);
    impl Catalog for TypedCatalog {
        fn find_table(&self, _path: &[&str]) -> Result<Arc<dyn Table>, CatalogError> {
            Ok(Arc::new(table("source", "x INT64")))
        }
        fn evaluate_constant(
            &self,
            _value: &r::Expr,
            _evaluator: ConstantEvaluator,
        ) -> Result<ConstantEvaluation, CatalogError> {
            Ok(ConstantEvaluation::Evaluated(self.0.clone()))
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
            request(sql, &TypedCatalog(value)).unwrap_err().to_string(),
            "The catalog evaluated a constant to a value of another type"
        );
    }
    request(
        sql,
        &TypedCatalog(r::Value::Array(vec![r::Value::Struct(vec![
            r::Value::String("key".to_owned()),
            r::Value::String("value".to_owned()),
        ])])),
    )
    .unwrap();
}

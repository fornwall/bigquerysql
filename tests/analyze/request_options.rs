use super::{request, tree};
use crate::schema::table;
use bigquerysql::ErrorKind;
use bigquerysql::{
    Analysis, Catalog, SimpleCatalog, Type,
    catalog::{CatalogError, ConstantEvaluation, ConstantEvaluator, Table, TableSnapshot},
    resolved as r,
};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::Arc;

/// A catalog whose tables did not exist at any snapshot time.
struct RequestCatalog {
    values: RefCell<VecDeque<Result<r::Value, CatalogError>>>,
    events: RefCell<Vec<String>>,
}

impl RequestCatalog {
    fn answering(values: Vec<Result<r::Value, CatalogError>>) -> Self {
        Self {
            values: RefCell::new(values.into()),
            events: RefCell::new(Vec::new()),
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
        self.events.borrow_mut().push(format!("time:{table}"));
        Ok(())
    }

    fn find_table_at(&self, snapshot: &TableSnapshot<'_>) -> Result<Arc<dyn Table>, CatalogError> {
        let window = format!("window:{}", snapshot.table_path.join("."));
        self.events.borrow_mut().push(window.clone());
        Err(CatalogError::Failed(window.into()))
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

/// Analyzes a request whose computed constants have these `values`, and gives what the catalog was
/// asked.
fn answered(
    sql: &str,
    values: Vec<Result<r::Value, CatalogError>>,
) -> (bigquerysql::Result<Analysis>, Vec<String>) {
    let catalog = RequestCatalog::answering(values);
    let result = request(sql, &catalog);
    (result, catalog.events.into_inner())
}

/// Analyzes a request whose encryption key holds `expression`, which must not reach the evaluator.
pub(crate) fn unevaluated_key(expression: &str) -> bigquerysql::Result<String> {
    let sql = format!(
        "CREATE TABLE d.t OPTIONS(kms_key_name=IF({expression} IS NULL,'','bad')) AS SELECT nope"
    );
    let (analysis, events) = answered(&sql, Vec::new());
    assert!(events.is_empty());
    Ok(analysis?.statement().debug_string())
}

// BigQuery's dry run of a script lets a variable pass there (measured 2026-12-30).
#[test]
fn an_option_that_reads_a_variable_passes_without_its_value() {
    let sql = "CREATE SCHEMA s OPTIONS(max_time_travel_hours = int64 + 0)";
    crate::tree(&crate::procedure_call::Script, sql).expect("the variable is not known");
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
    let sql = "CREATE TABLE d.t OPTIONS(kms_key_name=REVERSE('')) AS SELECT 1 x";
    let (result, events) = answered(sql, vec![Ok(r::Value::Null)]);
    let tree = result.unwrap().statement().debug_string();
    let option = "option_list: name=kms_key_name value=Literal(Null, STRING, has_explicit_type)";
    assert!(tree.contains(option), "{tree}");
    assert_eq!(events.len(), 1);
}

#[test]
fn a_location_that_is_no_literal_is_evaluated_before_analysis() {
    let sql = "CREATE SCHEMA s OPTIONS(location=LOWER('NOWHERE'), description=1)";
    // A failing request evaluates it once more, to tell which of its errors comes first.
    let locations = vec![Ok(r::Value::String("nowhere".to_owned())); 2];
    let error = answered(sql, locations).0.unwrap_err();
    assert_eq!(error.to_string(), "Invalid location 'nowhere' at [1:1]");
    let error = request(sql, &SimpleCatalog::new()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Unsupported);
}

#[test]
fn a_key_is_evaluated_and_checked_before_the_rest_of_the_statement() {
    let bad = || Ok(r::Value::String("bad".to_owned()));
    let failed = || Err(CatalogError::Failed("key runtime failure".into()));
    let malformed = "KMS key should be in the following format: projects/[project]/";
    for (sql, value, message) in [
        (
            "CREATE TABLE d.t OPTIONS(kms_key_name=REVERSE('dab')) AS SELECT missing_column",
            bad(),
            malformed,
        ),
        (
            "LOAD DATA INTO d.t OPTIONS(kms_key_name=REVERSE('dab')) FROM FILES(format='CSV')",
            bad(),
            malformed,
        ),
        (
            "LOAD DATA INTO TEMP TABLE t OPTIONS(kms_key_name=REVERSE('dab')) \
             FROM FILES(format='CSV')",
            bad(),
            "Use of LOAD DATA statement with TEMP TABLE requires a script or session",
        ),
        (
            "CREATE TABLE d.t OPTIONS(kms_key_name=REVERSE('')) AS SELECT nope FROM missing",
            failed(),
            "key runtime failure",
        ),
        (
            "@{foo=1} CREATE TABLE d.t OPTIONS(kms_key_name=REVERSE('')) AS SELECT 1 x",
            failed(),
            "key runtime failure",
        ),
        (
            "CREATE TABLE d.t OPTIONS(kms_key_name=REVERSE('')) AS SELECT 1 x",
            Ok(r::Value::Int64(1)),
            "The catalog evaluated a constant to a value of another type",
        ),
    ] {
        let (result, events) = answered(sql, vec![value]);
        let error = result.unwrap_err();
        assert!(error.message().starts_with(message), "`{sql}`: {error}");
        assert_eq!(events.len(), 1, "`{sql}`: {events:?}");
    }
}

#[test]
fn duplicate_keys_evaluate_in_written_order_before_the_duplicate_check() {
    let (result, events) = answered(
        "CREATE TABLE d.t OPTIONS(kms_key_name=REVERSE(''), kms_key_name=LOWER('')) AS SELECT 1 x",
        vec![Ok(r::Value::String("bad".to_owned())), Ok(r::Value::Null)],
    );
    assert_eq!(
        result.unwrap_err().message(),
        "'kms_key_name' is specified more than once in table OPTIONS"
    );
    assert!(events[0].to_lowercase().contains("reverse"), "{events:?}");
    assert!(events[1].to_lowercase().contains("lower"), "{events:?}");
}

#[test]
fn request_evaluation_orders_times_keys_tables_then_windows() {
    let answered = |from: &str| {
        let options = "OPTIONS(kms_key_name=REVERSE('dab'))";
        let sql = format!("CREATE TABLE d.t {options} AS SELECT nope FROM {from}");
        let (result, events) = answered(&sql, vec![Ok(r::Value::String("bad".to_owned()))]);
        (result.unwrap_err().to_string(), events)
    };
    let then = "FOR SYSTEM_TIME AS OF CURRENT_TIMESTAMP()";
    let (error, events) = answered(&format!("z AS z {then} CROSS JOIN a AS a {then}"));
    assert_eq!(error, "window:a");
    assert_eq!(&events[..2], ["time:z", "time:a"]);
    assert!(events[2].starts_with("key:"), "{events:?}");
    let at = |wanted: &str| events.iter().position(|event| event == wanted).unwrap();
    assert!(
        at("table:a").max(at("table:z")) < at("window:a"),
        "{events:?}"
    );

    let (error, events) = answered(&format!("a AS a {then} CROSS JOIN missing"));
    assert!(error.contains("missing"), "{error}");
    assert!(!events.iter().any(|event| event.starts_with("window:")));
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
    let sql = "CREATE MATERIALIZED VIEW d.mv OPTIONS(labels=IF(TRUE, [('key', 'value')], NULL)) AS SELECT x FROM source";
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

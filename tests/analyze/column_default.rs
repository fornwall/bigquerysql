use super::*;
use bigquerysql::Catalog;
use bigquerysql::catalog::{CatalogError, ConstantEvaluation, ConstantEvaluator};
use bigquerysql::resolved as r;

/// `case` is a column type and a default value.
pub(crate) fn calling(case: &str) -> String {
    let (ty, default) = case.split_once(' ').expect("a type and a value");
    format!("CREATE TABLE t (a {ty} DEFAULT {default})")
}

/// Evaluates a cast to `INT64` of a string to an error that names it, and nothing else.
struct RefusesToCast;

impl Catalog for RefusesToCast {
    fn evaluate_constant(
        &self,
        value: &r::Expr,
        _evaluator: ConstantEvaluator,
    ) -> Result<ConstantEvaluation, CatalogError> {
        let r::Expr::Cast { expr, .. } = value else {
            return Ok(ConstantEvaluation::NotEvaluated);
        };
        let Some(r::Value::String(text)) = expr.as_literal() else {
            return Ok(ConstantEvaluation::NotEvaluated);
        };
        let error = format!("Bad int64 value: {text}");
        Ok(ConstantEvaluation::EvaluationError(error))
    }
}

#[test]
fn a_default_value_is_evaluated_and_its_error_names_the_column() {
    // BigQuery evaluates SESSION_USER() for a user of its own, whoever sends the request.
    for (default, reason) in [
        ("CAST('x' AS INT64)", "Bad int64 value: x"),
        (
            "CAST(SESSION_USER() AS INT64)",
            "Bad int64 value: cloud-dataengine",
        ),
    ] {
        let error = request(&calling(&format!("INT64 {default}")), &RefusesToCast).unwrap_err();
        assert_eq!(
            error.to_string(),
            format!("Invalid default value expression for column a; {reason}")
        );
    }
}

use crate::AnalyzeOptions;
use crate::resolved as r;

/// The value of an expression that is one without evaluating a call: a literal, a script
/// constant, a query parameter with a value in `options`, or a `NULL` cast to any type. An
/// undeclared parameter is `NULL`, which is how BigQuery reads one in a dry run.
pub(crate) fn known_value<'a>(
    expr: &'a r::Expr,
    options: &'a AnalyzeOptions,
) -> Option<&'a r::Value> {
    match expr {
        r::Expr::Literal { value, .. } => Some(value),
        r::Expr::Constant { constant, .. } => constant.value.as_ref(),
        r::Expr::Parameter { declaration, .. }
            if *declaration != r::ParameterDeclaration::Declared =>
        {
            Some(&r::Value::Null)
        }
        r::Expr::Parameter { binding, .. } => options.query_parameters.value(binding),
        r::Expr::Cast {
            expr, format: None, ..
        } => known_value(expr, options).filter(|value| matches!(value, r::Value::Null)),
        _ => None,
    }
}

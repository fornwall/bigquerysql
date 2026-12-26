use crate::ascii::EqIgnoreCase as _;
use crate::catalog::ConstantEvaluator;
use crate::error::{AnalysisKind, Error, Result};
use crate::function::Function;
use crate::resolved as r;
use crate::types::Collation;

/// How an option value's constant expression treats a call to the builtin.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum OptionConstantExpressionSupport {
    /// The call is evaluated.
    Evaluated,
    /// The call is rejected by the function's name.
    Rejected,
    /// The call is evaluated unless it carries a collation.
    RejectedWhenCollated,
    /// The call makes the value not a constant expression.
    StatementOrClause,
    /// Evaluated in a DDL option; not a constant expression in a request option.
    RequestStatementOrClause,
    /// Rejected by name in a DDL option; not a constant expression in a request option.
    RejectedOrRequestStatementOrClause,
    /// Rejected by name; an expression that BigQuery evaluates before analysis does not find the
    /// function at all.
    Unavailable,
    /// Evaluated only when every argument is a literal, as in an array literal.
    ArrayLiteralOnly,
}

const STORAGE_BILLING_MODELS: [&str; 2] = ["LOGICAL", "PHYSICAL"];

pub(crate) fn is_storage_billing_model(written: &str) -> bool {
    STORAGE_BILLING_MODELS
        .iter()
        .any(|model| model.eq_ignore_case(written))
}

/// A skipped value may change the first error BigQuery reports.
pub(crate) fn unevaluated_option() -> Error {
    Error::unsupported(
        "a rejection that depends on an option value computed by an expression the catalog did not \
         evaluate",
    )
}

/// The error BigQuery reports when option `option` is set to the invalid `value`. `list` names
/// the options it is set in, such as `table OPTIONS` or what [`options_for_field`] returns.
pub(crate) fn invalid_option_value(value: &str, option: &str, list: &str) -> String {
    format!("'{value}' is not a valid value; failed to set '{option}' in {list}")
}

/// The error BigQuery reports when evaluating the value of option `option` fails with `error`;
/// `list` is as for [`invalid_option_value`].
pub(crate) fn option_evaluation_failed(error: &str, option: &str, list: &str) -> String {
    format!("{error}; {}", failed_to_evaluate(option, list))
}

/// The error for a table's `partition_expiration_days` option set to zero or less.
pub(crate) const PARTITION_EXPIRATION_DAYS_MUST_BE_POSITIVE: &str =
    "partition_expiration_days value in table OPTIONS must be positive";

/// The options that only a partitioned table takes, each with its name in lower case.
pub(crate) fn partition_options<'o>(
    options: impl IntoIterator<Item = &'o r::ResolvedOption>,
) -> impl Iterator<Item = (&'o r::ResolvedOption, &'static str)> {
    const NAMES: [&str; 2] = ["require_partition_filter", "partition_expiration_days"];
    options.into_iter().filter_map(|option| {
        let mut names = NAMES.into_iter();
        Some((option, names.find(|name| option.name.eq_ignore_case(name))?))
    })
}

/// The error of the first of `options` that `table`, which is not partitioned, does not take.
pub(crate) fn option_of_unpartitioned_table<'o>(
    options: impl IntoIterator<Item = &'o r::ResolvedOption>,
    table: &str,
) -> Option<Error> {
    let (_, name) = partition_options(options).next()?;
    Some(Error::analysis(
        AnalysisKind::InvalidValue,
        format!("Cannot set the {name} option for table {table}, which is not partitioned"),
    ))
}

pub(crate) const NOT_A_CONSTANT_EXPRESSION: &str =
    "Expected constant expression but found unsupported statement or clause";

pub(crate) fn unsupported_function_call(name: &str) -> String {
    format!("Found unsupported function call '{name}'")
}

/// How errors name the options of the column or field at the dotted `path`.
pub(crate) fn options_for_field(path: &str) -> String {
    format!("OPTIONS for field {path}")
}

pub(crate) fn failed_to_evaluate(option: &str, list: &str) -> String {
    format!("failed to evaluate '{option}' in {list}")
}

pub(crate) fn failed_to_set(option: &str) -> String {
    let option = crate::ascii::lower(option);
    format!("failed to set '{}' in OPTIONS()", option.as_str())
}

pub(crate) fn constant_value_set_before_analysis(option: &str, value: &r::Expr) -> Result<()> {
    match not_constant(value, ConstantEvaluator::Request) {
        Some(problem) => Err(invalid!("{problem}; {}", failed_to_set(option))),
        None => Ok(()),
    }
}

/// Why `value` is no constant expression that `evaluator` evaluates.
pub(crate) fn not_constant(value: &r::Expr, evaluator: ConstantEvaluator) -> Option<String> {
    if value.as_literal().is_some() {
        return None;
    }
    unsupported_part(value, evaluator).or_else(|| failing_call(value, evaluator))
}

fn unsupported_part(value: &r::Expr, evaluator: ConstantEvaluator) -> Option<String> {
    use ConstantEvaluator::{Request, Statement};
    use OptionConstantExpressionSupport as S;
    let mut nodes = r::visit::Node::Expr(value).descendants();
    nodes.find_map(|node| match node.as_expr()? {
        r::Expr::SubqueryExpr(_) => Some(NOT_A_CONSTANT_EXPRESSION.to_string()),
        r::Expr::FunctionCall { function, args, .. } => {
            let Function::Builtin(builtin) = function else {
                return Some(unsupported_function_call(&function.name()));
            };
            match (builtin.definition().constant_expression, evaluator) {
                (S::Evaluated | S::RejectedWhenCollated, _)
                | (S::RequestStatementOrClause, Statement) => None,
                (S::StatementOrClause, _)
                | (
                    S::RequestStatementOrClause | S::RejectedOrRequestStatementOrClause,
                    Request,
                ) => Some(NOT_A_CONSTANT_EXPRESSION.to_string()),
                (S::Rejected | S::Unavailable, _)
                | (S::RejectedOrRequestStatementOrClause, Statement) => {
                    Some(unsupported_function_call(&builtin.sql_name()))
                }
                (S::ArrayLiteralOnly, _) if args.iter().all(is_built_from_literals) => None,
                (S::ArrayLiteralOnly, _) => Some(unsupported_function_call("ARRAY[...]")),
            }
        }
        _ => None,
    })
}

/// The first call that fails when `evaluator` evaluates `value`, arguments first.
fn failing_call(value: &r::Expr, evaluator: ConstantEvaluator) -> Option<String> {
    let mut stack = vec![(r::visit::Node::Expr(value), false)];
    while let Some((node, leaving)) = stack.pop() {
        if !leaving {
            stack.push((node, true));
            node.push_children(&mut stack, |child| Some((child, false)));
            continue;
        }
        let Some(r::Expr::FunctionCall {
            function: Function::Builtin(builtin),
            alias,
            collation_list,
            ..
        }) = node.as_expr()
        else {
            continue;
        };
        if let (Some(at), ConstantEvaluator::Statement) = (*alias, evaluator) {
            let alias = builtin.aliases()[usize::from(at)];
            return Some(format!("Unsupported built-in function: {alias}"));
        }
        let rejects_a_collation = builtin.definition().constant_expression
            == OptionConstantExpressionSupport::RejectedWhenCollated;
        let collation = collation_list.operation();
        if rejects_a_collation && collation.is_some_and(Collation::is_specified) {
            let name = builtin.name();
            return Some(format!("Collation is not supported for function: {name}"));
        }
    }
    None
}

fn is_built_from_literals(expr: &r::Expr) -> bool {
    r::visit::Node::Expr(expr).descendants().all(|node| {
        matches!(
            node.as_expr(),
            Some(r::Expr::Literal { .. } | r::Expr::Cast { .. } | r::Expr::MakeStruct { .. })
        )
    })
}

pub(crate) fn null_elements(option: &str, list: &str) -> String {
    format!("NULL elements are not allowed; failed to set '{option}' in {list}")
}

pub(crate) fn specified_more_than_once(option: &str, list: &str) -> String {
    format!(
        "'{}' is specified more than once in {list}",
        crate::ascii::lower(option).as_str()
    )
}

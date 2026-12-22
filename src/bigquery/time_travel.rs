use crate::ascii::AsciiCase as _;
use crate::error::{Error, Result};
use crate::function::{BuiltinFunction, Function};
use crate::resolved::{
    self as r,
    visit::{Node, Visitable},
};
use crate::types::Type;

/// The error for a `FOR SYSTEM_TIME AS OF` expression on table `path` that evaluates
/// to `NULL`.
pub fn table_snapshot_is_null(path: &str) -> String {
    format!("'FOR SYSTEM_TIME AS OF' expression for table '{path}' is NULL.")
}

/// The error for a `FOR SYSTEM_TIME AS OF` expression on table `path` whose
/// evaluation fails with `failure`.
pub fn table_snapshot_failed_to_evaluate(failure: &str, path: &str) -> String {
    format!("{failure}; failed to evaluate 'FOR SYSTEM_TIME AS OF' expression for table '{path}'")
}

/// The error for a `FOR SYSTEM_TIME AS OF` expression on table `path` whose value
/// cannot become a `TIMESTAMP`; `failure` says why.
pub fn table_snapshot_invalid_timestamp(failure: &str, path: &str) -> String {
    format!(
        "'FOR SYSTEM_TIME AS OF' expression for table '{path}' cannot be evaluated to a valid \
         TIMESTAMP value: {failure}"
    )
}

/// The error for `FOR SYSTEM_TIME AS OF` on a wildcard table.
pub const TABLE_SNAPSHOT_OF_WILDCARD: &str =
    "FOR SYSTEM_TIME AS OF is not supported with table wildcards";

pub(crate) fn invalid_snapshot_cast(path: &str, from: &Type) -> Error {
    Error::bigquery_restriction(
        None,
        table_snapshot_invalid_timestamp(
            &format!(
                "Unsupported cast from {} to TIMESTAMP",
                from.short_type_name()
            ),
            path,
        ),
    )
}

pub(crate) fn null_snapshot(path: &str) -> Error {
    Error::bigquery_restriction(None, table_snapshot_is_null(path))
}

pub(crate) enum UnsupportedSnapshotExpression {
    Rejected(String),
    UnknownFunction(String),
}

pub(crate) fn unsupported_snapshot_expression(
    expression: &r::Expr,
) -> Option<UnsupportedSnapshotExpression> {
    let mut unknown = None;
    for node in expression.descendants() {
        let function = match node {
            Node::Expr(r::Expr::SubqueryExpr(_)) => {
                return Some(UnsupportedSnapshotExpression::Rejected(
                    crate::bigquery::option_setting::NOT_A_CONSTANT_EXPRESSION.to_string(),
                ));
            }
            Node::Expr(r::Expr::FunctionCall {
                function: Function::Builtin(function),
                ..
            }) => *function,
            _ => continue,
        };
        match snapshot_evaluation(function) {
            SnapshotEvaluation::Evaluated => {}
            SnapshotEvaluation::Rejected => {
                return Some(UnsupportedSnapshotExpression::Rejected(
                    crate::bigquery::option_setting::unsupported_function_call(
                        &function.name().to_upper(),
                    ),
                ));
            }
            SnapshotEvaluation::Unknown => {
                unknown.get_or_insert_with(|| function.sql_name().to_upper());
            }
        }
    }
    unknown.map(UnsupportedSnapshotExpression::UnknownFunction)
}

enum SnapshotEvaluation {
    Evaluated,
    Rejected,
    Unknown,
}

fn snapshot_evaluation(function: BuiltinFunction) -> SnapshotEvaluation {
    use BuiltinFunction as F;
    match function {
        F::CurrentTimestamp
        | F::CurrentTime
        | F::CurrentDate
        | F::CurrentDatetime
        | F::Timestamp
        | F::TimestampAdd
        | F::TimestampSub
        | F::TimestampTrunc
        | F::TimestampSeconds
        | F::TimestampMillis
        | F::TimestampMicros
        | F::ParseTimestamp
        | F::UnixSeconds
        | F::DateAdd
        | F::DateSub
        | F::DateTrunc
        | F::DateFromUnixDate
        | F::DatetimeSub
        | F::Concat
        | F::Length
        | F::If
        | F::Ifnull
        | F::Coalesce
        | F::InternalAdd
        | F::InternalSubtract
        | F::InternalMultiply
        | F::InternalDivide
        | F::InternalAnd
        | F::InternalArrayAtOffset
        | F::InternalCaseNoValue
        | F::InternalInterval => SnapshotEvaluation::Evaluated,
        F::Rand
        | F::GenerateUuid
        | F::Error
        | F::SessionUser
        | F::StGeogpoint
        | F::StGeogfromtext => SnapshotEvaluation::Rejected,
        _ => SnapshotEvaluation::Unknown,
    }
}

pub(crate) fn unsupported_snapshot_function(name: &str) -> Error {
    Error::unsupported(format!(
        "{name} in a FOR SYSTEM_TIME AS OF expression, which BigQuery may not evaluate as a \
         constant"
    ))
}

pub(crate) fn validate_snapshot_expression(path: &str, expression: &r::Expr) -> Result<()> {
    match unsupported_snapshot_expression(expression) {
        Some(UnsupportedSnapshotExpression::Rejected(message)) => Err(Error::bigquery_restriction(
            None,
            table_snapshot_failed_to_evaluate(&message, path),
        )),
        Some(UnsupportedSnapshotExpression::UnknownFunction(name)) => {
            Err(unsupported_snapshot_function(&name))
        }
        None => Ok(()),
    }
}

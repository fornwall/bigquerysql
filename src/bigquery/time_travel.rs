use crate::ascii::AsciiCase as _;
use crate::bigquery::option_setting::{NOT_A_CONSTANT_EXPRESSION, unsupported_function_call};
use crate::error::{Error, Result};
use crate::function::{BuiltinFunction, Function};
use crate::resolved::{
    self as r,
    visit::{Node, Visitable},
};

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

/// Checks that BigQuery evaluates `expression` as a constant. `refusal` gives the error its text,
/// from the reason.
pub(crate) fn check_snapshot_expression(
    expression: &r::Expr,
    refusal: impl Fn(&str) -> String,
) -> Result<()> {
    let mut unknown = None;
    for node in expression.descendants() {
        let reason = match node {
            Node::Expr(r::Expr::SubqueryExpr(_)) => NOT_A_CONSTANT_EXPRESSION.to_owned(),
            Node::Expr(r::Expr::FunctionCall { function, .. }) => match function {
                Function::UserDefined(_) => unsupported_function_call(&function.name()),
                Function::Builtin(function) => match is_evaluated_in_a_snapshot(*function) {
                    Some(true) => continue,
                    Some(false) => unsupported_function_call(&function.name().to_upper()),
                    None => {
                        unknown.get_or_insert(*function);
                        continue;
                    }
                },
            },
            _ => continue,
        };
        return Err(invalid!("{}", refusal(&reason)));
    }
    unknown.map_or(Ok(()), |function| {
        Err(Error::unsupported(format!(
            "{} in a FOR SYSTEM_TIME AS OF expression, which BigQuery may not evaluate as a \
             constant",
            function.sql_name().to_upper()
        )))
    })
}

/// Whether BigQuery evaluates a call of `function` as a constant; `None` if that is not known.
fn is_evaluated_in_a_snapshot(function: BuiltinFunction) -> Option<bool> {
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
        | F::InternalInterval => Some(true),
        F::Rand
        | F::GenerateUuid
        | F::Error
        | F::SessionUser
        | F::StGeogpoint
        | F::StGeogfromtext => Some(false),
        _ => None,
    }
}

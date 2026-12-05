use std::borrow::Cow;

use crate::Function;
use crate::error::{Error, Result};
use crate::function::OptionConstantExpressionSupport;
use crate::product::ddl_option::{self, OptionSite};
use crate::resolved as r;
use crate::types::Collation;

/// The values the `rounding_mode` option accepts, in upper case.
pub const ROUNDING_MODES: [&str; 2] = ["ROUND_HALF_AWAY_FROM_ZERO", "ROUND_HALF_EVEN"];

const STORAGE_BILLING_MODELS: [&str; 2] = ["LOGICAL", "PHYSICAL"];

/// The [`ROUNDING_MODES`] entry matching `written`, ignoring case; `None` for any
/// other value.
pub fn rounding_mode_named(written: &str) -> Option<&'static str> {
    ROUNDING_MODES
        .into_iter()
        .find(|mode| mode.eq_ignore_ascii_case(written))
}

pub(crate) fn names_a_storage_billing_model(written: &str) -> bool {
    STORAGE_BILLING_MODELS
        .iter()
        .any(|model| model.eq_ignore_ascii_case(written))
}

/// The `OPTIONS` list an option is set in, as option error messages name it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptionList<'a> {
    /// A table's `OPTIONS`.
    Table,
    /// A schema's `OPTIONS`.
    Schema,
    /// A procedure's `OPTIONS`.
    Procedure,
    /// The `OPTIONS` of the column or field at this dotted path.
    Field(&'a str),
}

impl OptionList<'_> {
    fn describe(self) -> Cow<'static, str> {
        Cow::Borrowed(match self {
            OptionList::Table => "table OPTIONS",
            OptionList::Schema => "schema OPTIONS",
            OptionList::Procedure => "procedure OPTIONS",
            OptionList::Field(path) => return Cow::Owned(options_for_field(path)),
        })
    }
}

/// The error BigQuery reports when option `option` in `list` is set to the
/// unacceptable value `written`.
pub fn invalid_option_value(written: &str, option: &str, list: OptionList<'_>) -> String {
    format!(
        "'{written}' is not a valid value; failed to set '{option}' in {}",
        list.describe()
    )
}

/// The error BigQuery reports when evaluating the value of option `option` in `list`
/// fails with `error`.
pub fn option_evaluation_failed(error: &str, option: &str, list: OptionList<'_>) -> String {
    format!("{error}; {}", failed_to_evaluate(option, &list.describe()))
}

/// The error for a table's `partition_expiration_days` option set to zero or less.
pub const PARTITION_EXPIRATION_DAYS_MUST_BE_POSITIVE: &str =
    "partition_expiration_days value in table OPTIONS must be positive";

pub(crate) const NOT_A_CONSTANT_EXPRESSION: &str =
    "Expected constant expression but found unsupported statement or clause";

pub(crate) fn unsupported_function_call(name: &str) -> String {
    format!("Found unsupported function call '{name}'")
}

pub(crate) fn options_for_field(path: &str) -> String {
    format!("OPTIONS for field {path}")
}

pub(crate) fn failed_to_evaluate(option: &str, list: &str) -> String {
    format!("failed to evaluate '{option}' in {list}")
}

pub(crate) fn failed_to_set(option: &str) -> String {
    format!("failed to set '{option}' in OPTIONS()")
}

pub(crate) fn constant_value_set_before_analysis(
    option: &r::ResolvedOption,
    site: OptionSite,
) -> Result<()> {
    debug_assert!(
        ddl_option::lookup(site, &option.name)
            .is_some_and(|declared| declared.fails_to_set_at(site)),
        "an option read before analysis words a bad value with `failed to set`, which names no \
         list"
    );
    match first_offence(&option.value, OptionEvaluator::Request) {
        Some(offence) => Err(Error::product_restriction(
            None,
            offence.message(&failed_to_set(&option.name)),
        )),
        None => Ok(()),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum OptionEvaluator {
    Ddl,
    Request,
}

pub(crate) enum Offence {
    Function(String),
    Collation(&'static str),
    Alias(&'static str),
    StatementOrClause,
}

impl Offence {
    pub(crate) fn message(&self, suffix: &str) -> String {
        match self {
            Offence::Function(name) => format!("{}; {suffix}", unsupported_function_call(name)),
            Offence::Collation(name) => {
                format!("Collation is not supported for function: {name}; {suffix}")
            }
            Offence::Alias(alias) => format!("Unsupported built-in function: {alias}; {suffix}"),
            Offence::StatementOrClause => format!("{NOT_A_CONSTANT_EXPRESSION}; {suffix}"),
        }
    }
}

pub(crate) fn first_offence(value: &r::Expr, evaluator: OptionEvaluator) -> Option<Offence> {
    offence_read_before_evaluation(value, evaluator)
        .or_else(|| offence_met_in_evaluation(value, evaluator))
}

fn offence_read_before_evaluation(value: &r::Expr, evaluator: OptionEvaluator) -> Option<Offence> {
    for node in r::visit::Node::Expr(value).descendants() {
        let Some(expr) = node.as_expr() else {
            continue;
        };
        match expr {
            r::Expr::FunctionCall { function, args, .. } => {
                let name = match function {
                    Function::UserDefined(_) => function.name().into_owned(),
                    Function::Builtin(builtin) => {
                        match reading(builtin.option_constant_expression_support(), evaluator) {
                            Reading::Evaluated => continue,
                            Reading::ByName => builtin.sql_name(),
                            Reading::AsAClause => return Some(Offence::StatementOrClause),
                            Reading::AsAnArray => {
                                if args.iter().all(collapses_to_a_literal) {
                                    continue;
                                }
                                "ARRAY[...]".to_string()
                            }
                        }
                    }
                };
                return Some(Offence::Function(name));
            }
            r::Expr::SubqueryExpr(_) => return Some(Offence::StatementOrClause),
            r::Expr::Literal { .. }
            | r::Expr::ColumnRef { .. }
            | r::Expr::CatalogColumnRef { .. }
            | r::Expr::ArgumentRef { .. }
            | r::Expr::Parameter { .. }
            | r::Expr::Constant { .. }
            | r::Expr::SystemVariable { .. }
            | r::Expr::AggregateFunctionCall(_)
            | r::Expr::ArrayAggregate(_)
            | r::Expr::AnalyticFunctionCall(_)
            | r::Expr::Cast { .. }
            | r::Expr::MakeStruct { .. }
            | r::Expr::MakeProto { .. }
            | r::Expr::GetStructField { .. }
            | r::Expr::GetProtoField { .. }
            | r::Expr::GetJsonField { .. }
            | r::Expr::WithExpr(_)
            | r::Expr::GraphGetElementProperty(_) => {}
        }
    }
    None
}

enum Reading {
    Evaluated,
    ByName,
    AsAClause,
    AsAnArray,
}

fn reading(support: OptionConstantExpressionSupport, evaluator: OptionEvaluator) -> Reading {
    match support {
        OptionConstantExpressionSupport::NoOptionRefusal
        | OptionConstantExpressionSupport::RefusedWhenCollated => Reading::Evaluated,
        OptionConstantExpressionSupport::Refused | OptionConstantExpressionSupport::Unavailable => {
            Reading::ByName
        }
        OptionConstantExpressionSupport::StatementOrClause => Reading::AsAClause,
        OptionConstantExpressionSupport::ArrayLiteralOnly => Reading::AsAnArray,
        OptionConstantExpressionSupport::RequestStatementOrClause => match evaluator {
            OptionEvaluator::Ddl => Reading::Evaluated,
            OptionEvaluator::Request => Reading::AsAClause,
        },
        OptionConstantExpressionSupport::RefusedOrRequestStatementOrClause => match evaluator {
            OptionEvaluator::Ddl => Reading::ByName,
            OptionEvaluator::Request => Reading::AsAClause,
        },
    }
}

fn offence_met_in_evaluation(value: &r::Expr, evaluator: OptionEvaluator) -> Option<Offence> {
    let mut stack = vec![(r::visit::Node::Expr(value), false)];
    let mut children = Vec::new();
    while let Some((node, leaving)) = stack.pop() {
        if !leaving {
            stack.push((node, true));
            node.children(&mut children);
            stack.extend(children.drain(..).rev().map(|child| (child, false)));
            continue;
        }
        let Some(r::Expr::FunctionCall {
            function: Function::Builtin(builtin),
            written_alias,
            collation_list,
            ..
        }) = node.as_expr()
        else {
            continue;
        };
        if let (r::WrittenAlias::Alias(at), OptionEvaluator::Ddl) = (written_alias, evaluator)
            && let Some(alias) = builtin.aliases().get(usize::from(*at))
        {
            return Some(Offence::Alias(alias));
        }
        if builtin.option_constant_expression_support()
            == OptionConstantExpressionSupport::RefusedWhenCollated
            && collation_list
                .operation()
                .is_some_and(Collation::is_specified)
        {
            return Some(Offence::Collation(builtin.name()));
        }
    }
    None
}

fn collapses_to_a_literal(expr: &r::Expr) -> bool {
    r::visit::Node::Expr(expr).descendants().all(|node| {
        matches!(
            node.as_expr(),
            Some(r::Expr::Literal { .. } | r::Expr::Cast { .. } | r::Expr::MakeStruct { .. })
        )
    })
}

pub(crate) fn specified_more_than_once(option: &str, list: &str) -> String {
    format!(
        "'{}' is specified more than once in {list}",
        crate::ascii::lower(option).as_str()
    )
}

pub(crate) enum SparkOptionOnASqlProcedure {
    Refused(String),
    Unmeasured,
}

pub(crate) fn spark_option_on_a_sql_procedure(
    option: &str,
    written: Option<&str>,
) -> SparkOptionOnASqlProcedure {
    let Some(written) = written else {
        return SparkOptionOnASqlProcedure::Unmeasured;
    };
    if option.eq_ignore_ascii_case("engine") {
        return match written {
            "SPARK" => SparkOptionOnASqlProcedure::Refused(
                "Invalid engine option for language SQL".to_string(),
            ),
            other if other.eq_ignore_ascii_case("SPARK") => SparkOptionOnASqlProcedure::Unmeasured,
            other => SparkOptionOnASqlProcedure::Refused(invalid_option_value(
                other,
                "engine",
                OptionList::Procedure,
            )),
        };
    }
    if option.eq_ignore_ascii_case("runtime_version") {
        return SparkOptionOnASqlProcedure::Refused(
            "Invalid runtime_version option for language SQL".to_string(),
        );
    }
    SparkOptionOnASqlProcedure::Unmeasured
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rounding_mode_is_named_in_any_case_and_answers_its_canonical_spelling() {
        assert_eq!(
            rounding_mode_named("round_half_even"),
            Some("ROUND_HALF_EVEN")
        );
        assert_eq!(
            rounding_mode_named("Round_Half_Away_From_Zero"),
            Some("ROUND_HALF_AWAY_FROM_ZERO")
        );
        for refused in ["", " ROUND_HALF_EVEN", "ROUNDING_MODE_UNSPECIFIED"] {
            assert_eq!(rounding_mode_named(refused), None, "{refused:?}");
        }
    }
}

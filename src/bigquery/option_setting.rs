use crate::ascii::EqIgnoreCase as _;
use std::borrow::Cow;

use crate::bigquery::ddl_option::{self, OptionTarget};
use crate::error::{Error, Result};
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
    /// Rejected by name; a request option does not find the function at all.
    Unavailable,
    /// Evaluated only when every argument is a literal, as in an array literal.
    ArrayLiteralOnly,
}

const STORAGE_BILLING_MODELS: [&str; 2] = ["LOGICAL", "PHYSICAL"];

pub(crate) fn names_a_storage_billing_model(written: &str) -> bool {
    STORAGE_BILLING_MODELS
        .iter()
        .any(|model| model.eq_ignore_case(written))
}

/// The `OPTIONS` list an option is set in, as option error messages name it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptionList<'a> {
    /// A table's `OPTIONS`.
    Table,
    /// An external table's `OPTIONS`.
    ExternalTable,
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
            OptionList::ExternalTable => "external table OPTIONS",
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
    site: OptionTarget,
) -> Result<()> {
    debug_assert!(
        ddl_option::lookup(site, &option.name)
            .is_some_and(|declared| declared.fails_to_set_at(site)),
        "an option read before analysis words a bad value with `failed to set`, which names no \
         list"
    );
    match first_non_constant_part(&option.value, OptionEvaluator::Request) {
        Some(part) => Err(Error::product_restriction(
            None,
            part.message(&failed_to_set(&option.name)),
        )),
        None => Ok(()),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum OptionEvaluator {
    Ddl,
    Request,
}

pub(crate) enum NonConstantPart {
    Function(String),
    Collation(&'static str),
    Alias(&'static str),
    StatementOrClause,
}

impl NonConstantPart {
    pub(crate) fn message(&self, suffix: &str) -> String {
        match self {
            NonConstantPart::Function(name) => {
                format!("{}; {suffix}", unsupported_function_call(name))
            }
            NonConstantPart::Collation(name) => {
                format!("Collation is not supported for function: {name}; {suffix}")
            }
            NonConstantPart::Alias(alias) => {
                format!("Unsupported built-in function: {alias}; {suffix}")
            }
            NonConstantPart::StatementOrClause => format!("{NOT_A_CONSTANT_EXPRESSION}; {suffix}"),
        }
    }
}

pub(crate) fn first_non_constant_part(
    value: &r::Expr,
    evaluator: OptionEvaluator,
) -> Option<NonConstantPart> {
    non_constant_part_before_evaluation(value, evaluator)
        .or_else(|| non_constant_part_during_evaluation(value, evaluator))
}

fn non_constant_part_before_evaluation(
    value: &r::Expr,
    evaluator: OptionEvaluator,
) -> Option<NonConstantPart> {
    for node in r::visit::Node::Expr(value).descendants() {
        let Some(expr) = node.as_expr() else {
            continue;
        };
        match expr {
            r::Expr::FunctionCall { function, args, .. } => {
                let name = match function {
                    Function::UserDefined(_) => function.name().into_owned(),
                    Function::Builtin(builtin) => {
                        match call_treatment(
                            builtin.option_constant_expression_support(),
                            evaluator,
                        ) {
                            CallTreatment::Evaluated => continue,
                            CallTreatment::RejectedByName => builtin.sql_name(),
                            CallTreatment::RejectedAsAClause => {
                                return Some(NonConstantPart::StatementOrClause);
                            }
                            CallTreatment::ArrayOfLiteralsOnly => {
                                if args.iter().all(collapses_to_a_literal) {
                                    continue;
                                }
                                "ARRAY[...]".to_string()
                            }
                        }
                    }
                };
                return Some(NonConstantPart::Function(name));
            }
            r::Expr::SubqueryExpr(_) => return Some(NonConstantPart::StatementOrClause),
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

/// How an option value evaluator treats a call to a builtin function.
enum CallTreatment {
    /// Evaluates the call.
    Evaluated,
    /// Rejects the call as an unsupported function, by its name.
    RejectedByName,
    /// Rejects the call as a statement or clause that is not a constant expression.
    RejectedAsAClause,
    /// Evaluates the call only when every argument collapses to a literal.
    ArrayOfLiteralsOnly,
}

fn call_treatment(
    support: OptionConstantExpressionSupport,
    evaluator: OptionEvaluator,
) -> CallTreatment {
    match support {
        OptionConstantExpressionSupport::Evaluated
        | OptionConstantExpressionSupport::RejectedWhenCollated => CallTreatment::Evaluated,
        OptionConstantExpressionSupport::Rejected
        | OptionConstantExpressionSupport::Unavailable => CallTreatment::RejectedByName,
        OptionConstantExpressionSupport::StatementOrClause => CallTreatment::RejectedAsAClause,
        OptionConstantExpressionSupport::ArrayLiteralOnly => CallTreatment::ArrayOfLiteralsOnly,
        OptionConstantExpressionSupport::RequestStatementOrClause => match evaluator {
            OptionEvaluator::Ddl => CallTreatment::Evaluated,
            OptionEvaluator::Request => CallTreatment::RejectedAsAClause,
        },
        OptionConstantExpressionSupport::RejectedOrRequestStatementOrClause => match evaluator {
            OptionEvaluator::Ddl => CallTreatment::RejectedByName,
            OptionEvaluator::Request => CallTreatment::RejectedAsAClause,
        },
    }
}

fn non_constant_part_during_evaluation(
    value: &r::Expr,
    evaluator: OptionEvaluator,
) -> Option<NonConstantPart> {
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
            return Some(NonConstantPart::Alias(alias));
        }
        if builtin.option_constant_expression_support()
            == OptionConstantExpressionSupport::RejectedWhenCollated
            && collation_list
                .operation()
                .is_some_and(Collation::is_specified)
        {
            return Some(NonConstantPart::Collation(builtin.name()));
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

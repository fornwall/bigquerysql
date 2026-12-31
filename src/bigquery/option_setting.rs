use crate::ascii::AsciiCase as _;
use crate::catalog::ConstantEvaluator;
use crate::error::{AnalysisKind, Error, Result};
use crate::function::Function;
use crate::hash::HashSet;
use crate::resolved as r;
use crate::types::Collation;
use std::borrow::Cow;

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

/// Whether an option with this value is not set.
pub(crate) fn is_unset(value: &r::Value) -> bool {
    match value {
        r::Value::Null => true,
        r::Value::Array(elements) => elements.is_empty(),
        _ => false,
    }
}

/// The options that a list sets, by their declared names.
#[derive(Default)]
pub(crate) struct OptionValues<'o>(Vec<(&'static str, Option<Cow<'o, r::Value>>)>);

impl<'o> OptionValues<'o> {
    /// Adds the value of the option `name`, or `None` if the catalog did not evaluate it.
    pub(crate) fn push(&mut self, name: &'static str, value: Option<Cow<'o, r::Value>>) {
        if !value.as_deref().is_some_and(is_unset) {
            self.0.push((name, value));
        }
    }

    /// The first of the options `names` that the list sets.
    pub(crate) fn first_of(&self, names: &[&str]) -> Option<&'static str> {
        let mut given = self.0.iter().map(|(given, _)| *given);
        given.find(|given| names.contains(given))
    }

    /// Whether the list sets the option `name`, perhaps to a value that is not known.
    pub(crate) fn is_given(&self, name: &str) -> bool {
        self.first_of(&[name]).is_some()
    }

    /// The known values of the option `name`, each of which counts for a list of files.
    fn values(&self, name: &str) -> impl DoubleEndedIterator<Item = &r::Value> {
        let given = self.0.iter().filter(move |(given, _)| *given == name);
        given.filter_map(|(_, value)| value.as_deref())
    }

    /// The value of the option `name`, which is the last one set, if it is known.
    pub(crate) fn value(&self, name: &str) -> Option<&r::Value> {
        self.values(name).next_back()
    }

    pub(crate) fn string(&self, name: &str) -> Option<&str> {
        self.value(name)?.as_string()
    }

    /// The strings that the option `name` lists.
    pub(crate) fn strings(&self, name: &str) -> Vec<&str> {
        let values = self.values(name).flat_map(|value| match value {
            r::Value::Array(elements) => &elements[..],
            _ => std::slice::from_ref(value),
        });
        values.filter_map(r::Value::as_string).collect()
    }

    /// The first key that the pairs of the option `name` repeat.
    pub(crate) fn repeated_key(&self, name: &str) -> Option<&str> {
        let mut seen = HashSet::default();
        let mut keys = string_pairs(self.value(name)?)
            .into_iter()
            .map(|(key, _)| key);
        keys.find(|key| !seen.insert(*key))
    }

    pub(crate) fn all_are_known(&self) -> bool {
        self.0.iter().all(|(_, value)| value.is_some())
    }
}

/// The pairs in the value of an option such as `labels`. A `NULL` text is empty.
pub(crate) fn string_pairs(value: &r::Value) -> Vec<(&str, &str)> {
    let r::Value::Array(pairs) = value else {
        return Vec::new();
    };
    let pairs = pairs.iter().filter_map(|pair| match pair {
        r::Value::Struct(fields) => match &fields[..] {
            [key, value] => Some((text_of(key), text_of(value))),
            _ => None,
        },
        _ => None,
    });
    pairs.collect()
}

fn text_of(value: &r::Value) -> &str {
    value.as_string().unwrap_or_default()
}

/// A skipped value may change the first error BigQuery reports.
pub(crate) fn unevaluated_option() -> Error {
    Error::unsupported(
        "a rejection that depends on an option value computed by an expression the catalog did not \
         evaluate",
    )
}

/// The error for a table's `partition_expiration_days` option set to zero or less.
pub(crate) const PARTITION_EXPIRATION_DAYS_MUST_BE_POSITIVE: &str =
    "partition_expiration_days value in table OPTIONS must be positive";

/// The options that only a partitioned table takes.
pub(crate) const PARTITION_OPTIONS: [&str; 2] =
    ["require_partition_filter", "partition_expiration_days"];

/// The error of the first of `options` that `table`, which is not partitioned, does not take.
pub(crate) fn option_of_unpartitioned_table<'o>(
    options: impl IntoIterator<Item = &'o r::ResolvedOption>,
    table: &str,
) -> Option<Error> {
    let names = PARTITION_OPTIONS.iter();
    let name = (options.into_iter())
        .find_map(|option| names.clone().find(|name| option.name.eq_ignore_case(name)))?;
    Some(Error::analysis(
        AnalysisKind::InvalidValue,
        format!("Cannot set the {name} option for table {table}, which is not partitioned"),
    ))
}

/// The error of the first of `options` that only the creation of a table sets, or only a column of
/// one, where `ALTER TABLE` sets it on `table`. Which of several BigQuery names varies.
pub(crate) fn option_of_another_entity(
    options: &[r::ResolvedOption],
    table: &str,
) -> Option<Error> {
    const NAMES: [&str; 6] = [
        "file_format",
        "table_format",
        "storage_uri",
        "rounding_mode",
        "data_policies",
        "data_governance_tags",
    ];
    let is_set = |name: &&str| {
        options
            .iter()
            .any(|option| option.name.eq_ignore_case(name))
    };
    let name = NAMES.into_iter().find(is_set)?;
    Some(Error::analysis(
        AnalysisKind::InvalidValue,
        format!("Setting {name} is not supported for entity {table} of type TABLE"),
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
    format!("failed to set '{}' in OPTIONS()", option.to_lower())
}

pub(crate) fn constant_value_set_before_analysis(option: &str, value: &r::Expr) -> Result<()> {
    match not_constant(value, ConstantEvaluator::Request) {
        Some(problem) => reject!("{problem}; {}", failed_to_set(option)),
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
    let mut first_failure = None;
    let mut stack = vec![r::visit::Node::Expr(value)];
    // This walks from the last call to the first, so the failure found last is the first.
    while let Some(node) = stack.pop() {
        node.children(&mut stack);
        let Some(r::Expr::FunctionCall {
            function: Function::Builtin(builtin),
            alias,
            collation_list,
            ..
        }) = node.as_expr()
        else {
            continue;
        };
        let rejects_a_collation = builtin.definition().constant_expression
            == OptionConstantExpressionSupport::RejectedWhenCollated;
        let collation = collation_list.operation();
        if let (Some(at), ConstantEvaluator::Statement) = (*alias, evaluator) {
            let alias = builtin.aliases()[usize::from(at)];
            first_failure = Some(format!("Unsupported built-in function: {alias}"));
        } else if rejects_a_collation && collation.is_some_and(Collation::is_specified) {
            let name = builtin.name();
            first_failure = Some(format!("Collation is not supported for function: {name}"));
        }
    }
    first_failure
}

fn is_built_from_literals(expr: &r::Expr) -> bool {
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
        option.to_lower()
    )
}

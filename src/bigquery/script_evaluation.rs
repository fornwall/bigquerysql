use crate::function::{BuiltinFunction, Function};
use crate::resolved as r;
use crate::types::Type;

/// Whether a script dry run can compute an expression's value, as BigQuery's does for
/// values such as a `DECLARE` default or an option set from a variable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExpressionEvaluation {
    /// The value is computable during the dry run.
    Fold,
    /// The value is known only when the script runs, though BigQuery finds it without a query: a
    /// part of it is a variable whose value is not known, or names the job.
    Unknown,
    /// The value is that of a query, which is a child job of the script.
    Deferred,
    /// The expression uses this feature, which script evaluation does not support.
    Unsupported(&'static str),
}

/// The system variables that BigQuery folds to values that nobody can tell beforehand.
const UNPREDICTABLE_VARIABLES: [&str; 4] = [
    "last_job_id",
    "reservation",
    "script.creation_time",
    "script.job_id",
];

/// Classifies a resolved script expression: it folds if every part of it is a literal,
/// a constant with a known value, a declared parameter, a system variable whose value a dry run
/// can tell or a builtin call that folds. One that folds is a child job too if its computation
/// fails.
pub fn expression_evaluation(expression: &r::Expr) -> ExpressionEvaluation {
    use crate::analyzer::functions::builtins::ScriptEvaluation;
    use crate::resolved::visit::{Node, Visitable};

    let mut result = ExpressionEvaluation::Fold;
    let mut is_unknown = false;
    let mut pending = vec![(expression, false, false)];
    while let Some((expression, type_only, array_element)) = pending.pop() {
        let mut nodes = expression.descendants();
        while let Some(node) = nodes.next() {
            let Node::Expr(expression) = node else {
                continue;
            };
            if array_element
                && matches!(expression.ty(), Type::Interval | Type::Range(_))
                && !expression.is_null_literal()
            {
                result = ExpressionEvaluation::Deferred;
            }
            let folds = match expression {
                r::Expr::Constant { constant, .. } if !type_only && constant.value.is_none() => {
                    is_unknown = true;
                    true
                }
                r::Expr::SystemVariable { name, .. } => {
                    is_unknown |= UNPREDICTABLE_VARIABLES.contains(name);
                    *name != "current_job_id"
                }
                r::Expr::Literal { .. }
                | r::Expr::Constant { .. }
                | r::Expr::Cast { .. }
                | r::Expr::MakeStruct { .. }
                | r::Expr::GetStructField { .. }
                | r::Expr::GetJsonField { .. } => true,
                r::Expr::Parameter { declaration, .. } => {
                    *declaration == r::ParameterDeclaration::Declared
                }
                r::Expr::FunctionCall { function, args, .. } => match function {
                    Function::Builtin(builtin) => {
                        if *builtin == BuiltinFunction::InternalMakeArray {
                            if !args.is_empty() && expression.value_collation().is_specified() {
                                result = ExpressionEvaluation::Deferred;
                            }
                            pending.extend(args.iter().map(|arg| (arg, type_only, true)));
                            nodes.skip_children();
                        } else if *builtin == BuiltinFunction::Typeof {
                            pending.extend(args.iter().map(|arg| (arg, true, array_element)));
                            nodes.skip_children();
                        }
                        match builtin.script_evaluation(args) {
                            ScriptEvaluation::Fold => true,
                            ScriptEvaluation::Deferred => false,
                            ScriptEvaluation::Unsupported => {
                                return ExpressionEvaluation::Unsupported(builtin.name());
                            }
                        }
                    }
                    Function::UserDefined(_) => false,
                },
                r::Expr::ColumnRef { .. }
                | r::Expr::CatalogColumnRef { .. }
                | r::Expr::ArgumentRef { .. }
                | r::Expr::AggregateFunctionCall(_)
                | r::Expr::ArrayAggregate(_)
                | r::Expr::AnalyticFunctionCall(_) => false,
                r::Expr::SubqueryExpr(_) | r::Expr::WithExpr(_) => {
                    nodes.skip_children();
                    false
                }
                r::Expr::GraphGetElementProperty(_) => {
                    return ExpressionEvaluation::Unsupported("GRAPH expressions");
                }
            };
            if !folds {
                result = ExpressionEvaluation::Deferred;
            }
        }
    }
    match result {
        ExpressionEvaluation::Fold if is_unknown => ExpressionEvaluation::Unknown,
        result => result,
    }
}

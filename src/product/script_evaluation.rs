use crate::function::{BuiltinFunction, Function};
use crate::resolved as r;
use crate::types::Type;

/// Whether a script dry run can compute an expression's value, as BigQuery's does for
/// values such as a `DECLARE` default or an option set from a variable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExpressionEvaluation {
    /// The value is computable during the dry run.
    Fold,
    /// The value is known only when the script runs.
    Deferred,
    /// The expression uses this feature, which script evaluation does not support.
    Unsupported(&'static str),
}

/// Classifies a resolved script expression: it folds if every part of it is a literal,
/// a constant with a known value, a declared parameter, a foldable system variable or
/// a builtin call that folds.
pub fn expression_evaluation(expression: &r::Expr) -> ExpressionEvaluation {
    use crate::analyzer::functions::builtins::ScriptEvaluation;
    use crate::resolved::visit::{Node, Visitable};

    let mut result = ExpressionEvaluation::Fold;
    let mut pending = vec![(expression, false, false)];
    while let Some((expression, type_only, array_element)) = pending.pop() {
        let mut nodes = expression.descendants();
        while let Some(node) = nodes.next() {
            let Node::Expr(expression) = node else {
                continue;
            };
            if array_element
                && matches!(expression.ty(), Type::Interval | Type::Range(_))
                && !matches!(
                    expression,
                    r::Expr::Literal {
                        value: r::Value::Null,
                        ..
                    }
                )
            {
                result = ExpressionEvaluation::Deferred;
            }
            let folds = match expression {
                r::Expr::Literal { .. }
                | r::Expr::Cast { .. }
                | r::Expr::MakeStruct { .. }
                | r::Expr::GetStructField { .. }
                | r::Expr::GetJsonField { .. } => true,
                r::Expr::Constant { constant, .. } => type_only || constant.value().is_some(),
                r::Expr::Parameter { declaration, .. } => {
                    *declaration == r::ParameterDeclaration::Declared
                }
                r::Expr::SystemVariable { name_path, .. } => {
                    crate::system_variable::lookup(name_path).is_some_and(
                        crate::service::system_variable::SystemVariable::folds_in_script_dry_run,
                    )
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
                            ScriptEvaluation::Deferred | ScriptEvaluation::NonScalar => false,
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
                r::Expr::MakeProto { .. } | r::Expr::GetProtoField { .. } => {
                    return ExpressionEvaluation::Unsupported("PROTO expressions");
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
    result
}

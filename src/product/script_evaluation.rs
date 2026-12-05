use crate::resolved as r;
use crate::types::Type;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScriptExpressionEvaluation {
    Fold,
    Deferred,
    Unsupported(&'static str),
}

pub fn script_expression_evaluation(expression: &r::Expr) -> ScriptExpressionEvaluation {
    use crate::analyzer::functions::builtins::ScriptEvaluation;
    use crate::resolved::visit::{Node, Visitable};

    let mut result = ScriptExpressionEvaluation::Fold;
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
                result = ScriptExpressionEvaluation::Deferred;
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
                    crate::system_variable::lookup(name_path)
                        .is_some_and(crate::SystemVariable::folds_in_script_dry_run)
                }
                r::Expr::FunctionCall { function, args, .. } => match function {
                    crate::Function::Builtin(builtin) => {
                        if *builtin == crate::BuiltinFunction::InternalMakeArray {
                            if !args.is_empty() && expression.value_collation().is_specified() {
                                result = ScriptExpressionEvaluation::Deferred;
                            }
                            pending.extend(args.iter().map(|arg| (arg, type_only, true)));
                            nodes.skip_children();
                        } else if *builtin == crate::BuiltinFunction::Typeof {
                            pending.extend(args.iter().map(|arg| (arg, true, array_element)));
                            nodes.skip_children();
                        }
                        match builtin.script_evaluation(args) {
                            ScriptEvaluation::Fold => true,
                            ScriptEvaluation::Deferred | ScriptEvaluation::NonScalar => false,
                            ScriptEvaluation::Unsupported => {
                                return ScriptExpressionEvaluation::Unsupported(builtin.name());
                            }
                        }
                    }
                    crate::Function::UserDefined(_) => false,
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
                    return ScriptExpressionEvaluation::Unsupported("PROTO expressions");
                }
                r::Expr::GraphGetElementProperty(_) => {
                    return ScriptExpressionEvaluation::Unsupported("GRAPH expressions");
                }
            };
            if !folds {
                result = ScriptExpressionEvaluation::Deferred;
            }
        }
    }
    result
}

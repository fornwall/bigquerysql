use super::*;
use crate::function::{BuiltinFunction, Function};

pub(super) fn validate(nodes: &Nodes<'_>) -> Result<()> {
    for node in nodes.in_the_statement() {
        if let r::visit::Node::AnalyticFunctionGroup(group) = node
            && group.partition_by.is_some()
            && group.analytic_function_list.iter().any(|computed| {
                computed
                    .expr
                    .as_analytic_call()
                    .is_some_and(|call| call.function == Function::Builtin(BuiltinFunction::TfIdf))
            })
        {
            return refuse("non-empty OVER() clause is disallowed for function 'tf_idf'");
        }
    }
    Ok(())
}

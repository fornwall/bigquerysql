use super::nodes_except_options;
use crate::ascii::AsciiCase as _;
use crate::error::{Error, Result};
use crate::function::{BuiltinFunction as B, Function};
use crate::resolved::{self as r, visit::Node};

pub(super) fn definitions(stmt: &r::Statement) -> Result<()> {
    if !matches!(stmt, r::Statement::CreatePropertyGraph(_)) {
        return Ok(());
    }
    for node in nodes_except_options(Node::Statement(stmt)) {
        let Node::GraphPropertyDefinition(definition) = node else {
            continue;
        };
        if !definition.is_measure {
            continue;
        }
        let mut references_property = false;
        for node in nodes_except_options(Node::Expr(&definition.expr)) {
            match node.as_expr() {
                Some(r::Expr::CatalogColumnRef { .. }) => references_property = true,
                Some(r::Expr::AggregateFunctionCall(call)) => match call.function {
                    Function::Builtin(B::Sum | B::Avg | B::Count | B::Min | B::Max) => {}
                    Function::Builtin(B::InternalCountStar) => {
                        return Err(Error::invalid_clause(
                            None,
                            "COUNT(*) is not allowed in a measure expression in BigQuery. Please specify a column, e.g., COUNT(<column_name>).",
                        ));
                    }
                    Function::Builtin(function @ (B::ArrayAgg | B::AnyValue)) => {
                        return Err(Error::invalid_clause(
                            None,
                            format!(
                                "Aggregate function {} is not allowed in a measure expression in BigQuery.",
                                function.name().to_lower()
                            ),
                        ));
                    }
                    _ => {
                        return Err(Error::unsupported(
                            "this aggregate function in a graph measure",
                        ));
                    }
                },
                Some(r::Expr::FunctionCall {
                    function: Function::UserDefined(_),
                    ..
                }) => {
                    return Err(Error::unsupported(
                        "a user-defined function in a graph measure",
                    ));
                }
                _ => {}
            }
        }
        if !references_property {
            return Err(Error::invalid_clause(
                None,
                format!(
                    "Invalid measure expression '{}'. A measure expression must contain at least one aggregate function referencing a graph property.",
                    definition.property_declaration_name,
                ),
            ));
        }
    }
    Ok(())
}

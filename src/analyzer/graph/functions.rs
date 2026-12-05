use std::sync::Arc;

use super::super::{Analyzer, Scope, functions};
use crate::error::{Error, Result, Span};
use crate::function::{BuiltinFunction, Function};
use crate::resolved as r;
use crate::types::{GraphElementKind, GraphPathType, Type};

impl Analyzer<'_> {
    pub(in crate::analyzer) fn resolve_graph_scalar_function(
        &mut self,
        function: BuiltinFunction,
        name: &str,
        args: crate::analyzer::expr::WrittenArguments<'_>,
        span: Span,
        scope: &Scope,
        has_modifiers: bool,
    ) -> Result<r::Expr> {
        if has_modifiers {
            return Err(Error::unsupported(format!(
                "aggregate modifiers on graph scalar function {}",
                name.to_ascii_uppercase()
            )));
        }
        let resolved = args
            .iter()
            .map(|arg| self.resolve_expr(arg, scope))
            .collect::<Result<Vec<_>>>()?;
        let result_type = match function {
            BuiltinFunction::PathLength => {
                path_argument(name, &resolved, span)?;
                Type::Int64
            }
            BuiltinFunction::Nodes => Type::Array(Arc::new(Type::GraphElement(Arc::clone(
                path_argument(name, &resolved, span)?.node_type(),
            )))),
            BuiltinFunction::Edges => Type::Array(Arc::new(Type::GraphElement(Arc::clone(
                path_argument(name, &resolved, span)?.edge_type(),
            )))),
            BuiltinFunction::PathFirst | BuiltinFunction::PathLast => Type::GraphElement(
                Arc::clone(path_argument(name, &resolved, span)?.node_type()),
            ),
            BuiltinFunction::IsAcyclic | BuiltinFunction::IsTrail | BuiltinFunction::IsSimple => {
                path_argument(name, &resolved, span)?;
                Type::Bool
            }
            BuiltinFunction::Labels | BuiltinFunction::PropertyNames => {
                element_argument(name, &resolved, span, None)?;
                Type::Array(Arc::new(Type::String))
            }
            BuiltinFunction::ElementId | BuiltinFunction::ElementDefinitionName => {
                element_argument(name, &resolved, span, None)?;
                Type::String
            }
            BuiltinFunction::SourceNodeId | BuiltinFunction::DestinationNodeId => {
                element_argument(name, &resolved, span, Some(GraphElementKind::Edge))?;
                Type::String
            }
            BuiltinFunction::PropertyExists => {
                let [element, property_name] = resolved.as_slice() else {
                    return Err(signature_error(name, &resolved, span));
                };
                if !matches!(element.ty(), Type::GraphElement(_))
                    || property_name.ty() != &Type::String
                {
                    return Err(signature_error(name, &resolved, span));
                }
                Type::Bool
            }
            _ => unreachable!("the graph scalar function name was recognized"),
        };
        Ok(r::Expr::FunctionCall {
            hint_list: Vec::new(),
            function: Function::Builtin(function),
            written_alias: r::WrittenAlias::Canonical,
            signature: r::CallSignature::each_argument_required(),
            args: resolved,
            ty: result_type,
            error_mode: r::ErrorMode::DefaultErrorMode,
            collation_list: r::OperationCollation::new(),
        })
    }
}

fn path_argument<'a>(
    name: &str,
    args: &'a [r::Expr],
    span: Span,
) -> Result<&'a Arc<GraphPathType>> {
    let [path] = args else {
        return Err(signature_error(name, args, span));
    };
    let Type::GraphPath(path_type) = path.ty() else {
        return Err(signature_error(name, args, span));
    };
    Ok(path_type)
}

fn element_argument(
    name: &str,
    args: &[r::Expr],
    span: Span,
    required_kind: Option<GraphElementKind>,
) -> Result<()> {
    let [element] = args else {
        return Err(signature_error(name, args, span));
    };
    let Type::GraphElement(element_type) = element.ty() else {
        return Err(signature_error(name, args, span));
    };
    if required_kind.is_some_and(|kind| kind != element_type.element_kind()) {
        return Err(signature_error(name, args, span));
    }
    Ok(())
}

fn signature_error(name: &str, args: &[r::Expr], span: Span) -> Error {
    let message = functions::message::no_matching_call(
        "function",
        &name.to_ascii_uppercase(),
        args,
        " for argument types: ",
        || {
            args.iter()
                .map(|arg| arg.ty().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        },
    );
    Error::no_matching_signature(Some(span), message)
}

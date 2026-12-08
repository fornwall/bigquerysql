use std::sync::Arc;

use super::super::{Analyzer, Scope, functions};
use crate::ast;
use crate::error::{Error, Result, Span};
use crate::function::{BuiltinFunction, Function};
use crate::lexer::keyword::to_identifier_literal;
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
    ) -> Result<r::Expr> {
        if function == BuiltinFunction::PropertyExists {
            return self.resolve_property_exists(args, span, scope);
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
            _ => unreachable!("the graph scalar function name was recognized"),
        };
        Ok(graph_scalar_call(function, resolved, result_type))
    }

    /// `PROPERTY_EXISTS(element, property)`, whose second argument names a property the graph
    /// declares rather than an expression: BigQuery resolves the element, then reads the name
    /// as written, as a STRING literal.
    fn resolve_property_exists(
        &mut self,
        args: crate::analyzer::expr::WrittenArguments<'_>,
        span: Span,
        scope: &Scope,
    ) -> Result<r::Expr> {
        property_exists_arity(args, span)?;
        let (Some(element), Some(property)) = (args.get(0), args.get(1)) else {
            unreachable!("PROPERTY_EXISTS was checked to have two arguments");
        };
        let resolved_element = self.resolve_expr(element, scope)?;
        let Type::GraphElement(element_type) = resolved_element.ty() else {
            return Err(Error::invalid_clause_argument(
                Some(element.span()),
                "First argument of PROPERTY_EXISTS must be GRAPH_ELEMENT",
            ));
        };
        let ast::Expr::Path(path) = property.unparenthesized() else {
            return Err(not_a_property_identifier(property.span()));
        };
        let [property_name] = path.names.as_slice() else {
            return Err(not_a_property_identifier(property.span()));
        };
        let reference: Vec<&str> = element_type
            .graph_reference()
            .iter()
            .map(String::as_str)
            .collect();
        let graph = self.property_graph_named(&reference, None)?;
        let name = property_name.name.as_str();
        if graph.find_property_declaration(name).is_none() {
            return Err(Error::invalid_clause_argument(
                Some(property.span()),
                format!(
                    "Property {} is not defined in PropertyGraph {}",
                    to_identifier_literal(name),
                    graph.full_name()
                ),
            ));
        }
        let name_literal = r::Expr::Literal {
            value: r::Value::String(name.to_owned()),
            ty: Type::String,
            has_explicit_type: false,
            float_literal_id: crate::resolved::FloatLiteralId::default(),
        };
        Ok(graph_scalar_call(
            BuiltinFunction::PropertyExists,
            vec![resolved_element, name_literal],
            Type::Bool,
        ))
    }
}

/// Refuses a PROPERTY_EXISTS call without exactly two arguments, which BigQuery checks
/// before reading any of them or the call's modifiers.
pub(in crate::analyzer) fn property_exists_arity(
    args: crate::analyzer::expr::WrittenArguments<'_>,
    span: Span,
) -> Result<()> {
    if args.len() == 2 {
        return Ok(());
    }
    Err(Error::invalid_clause_argument(
        Some(span),
        "PROPERTY_EXISTS should have exactly two arguments",
    ))
}

fn not_a_property_identifier(span: Span) -> Error {
    Error::invalid_clause_argument(
        Some(span),
        "Second argument of PROPERTY_EXISTS must be identifier of the property",
    )
}

fn graph_scalar_call(function: BuiltinFunction, args: Vec<r::Expr>, ty: Type) -> r::Expr {
    r::Expr::FunctionCall {
        hint_list: Vec::new(),
        function: Function::Builtin(function),
        written_alias: r::WrittenAlias::Canonical,
        signature: r::CallSignature::each_argument_required(),
        args,
        ty,
        error_mode: r::ErrorMode::DefaultErrorMode,
        collation_list: r::OperationCollation::new(),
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

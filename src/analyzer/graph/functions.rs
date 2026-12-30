use std::sync::Arc;

use super::super::{Analyzer, Scope};
use super::pattern::element::label_expr;
use crate::analyzer::expr::CallArguments;
use crate::analyzer::expr::call::UnresolvedCall;
use crate::ast;
use crate::bigquery::deferred_errors::Before;
use crate::error::{Error, Result, Span};
use crate::function::{BuiltinFunction, Function};
use crate::lexer::keyword::to_identifier_literal;
use crate::resolved as r;
use crate::types::{GraphElementKind, GraphElementType, GraphPathType, Type};

/// The result type of a graph function whose signature computes it from its arguments: the
/// path functions read their path's node and edge types, and `PATH` builds its path type from
/// the node and edge arguments, which matching has already cast to their common supertypes.
pub(crate) fn result_type(function: BuiltinFunction, args: &[r::Expr]) -> Type {
    let element = |arg: &r::Expr| match arg.ty() {
        Type::GraphElement(element) => Arc::clone(element),
        other => unreachable!("a graph element slot matched a {other} argument"),
    };
    if function == BuiltinFunction::Path {
        let node_type = element(&args[0]);
        let edge_type = args.get(1).map_or_else(
            || {
                Arc::new(GraphElementType::new(
                    &node_type.graph_reference,
                    GraphElementKind::Edge,
                    [""; 0],
                    Vec::new(),
                ))
            },
            element,
        );
        return Type::GraphPath(Arc::new(GraphPathType {
            node_type,
            edge_type,
        }));
    }
    let Type::GraphPath(path) = args[0].ty() else {
        unreachable!("`{}` takes a graph path", function.name());
    };
    match function {
        BuiltinFunction::Nodes => {
            Type::Array(Arc::new(Type::GraphElement(Arc::clone(&path.node_type))))
        }
        BuiltinFunction::Edges => {
            Type::Array(Arc::new(Type::GraphElement(Arc::clone(&path.edge_type))))
        }
        BuiltinFunction::PathFirst | BuiltinFunction::PathLast => {
            Type::GraphElement(Arc::clone(&path.node_type))
        }
        _ => unreachable!("`{}` does not compute a graph result", function.name()),
    }
}

impl Analyzer<'_> {
    /// `PROPERTY_EXISTS(element, property)`, whose second argument names a property the graph
    /// declares rather than an expression: BigQuery resolves the element, then reads the name
    /// as written, as a STRING literal.
    pub(crate) fn resolve_property_exists(
        &mut self,
        call: &UnresolvedCall<'_>,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let args = call.args;
        property_exists_arity(args, call.span)?;
        let (Some(element), Some(property)) = (args.get(0), args.get(1)) else {
            unreachable!("PROPERTY_EXISTS was checked to have two arguments");
        };
        let element = match element {
            ast::Expr::ExpressionWithAlias { expr, .. } => expr,
            element => element,
        };
        let resolved_element = self.resolve_expr(element, scope)?;
        let Type::GraphElement(element_type) = resolved_element.ty() else {
            reject!(
                element.span(),
                "First argument of PROPERTY_EXISTS must be GRAPH_ELEMENT"
            );
        };
        let ast::Expr::Path(path) = property.unparenthesized() else {
            return Err(not_a_property_identifier(property.span()));
        };
        let [property_name] = path.names.as_slice() else {
            return Err(not_a_property_identifier(property.span()));
        };
        let graph = self.property_graph_of(element_type, None)?;
        let name = property_name.as_str();
        if graph.property_declaration(name).is_none() {
            reject!(
                property.span(),
                "Property {} is not defined in PropertyGraph {}",
                to_identifier_literal(name),
                graph.full_name()
            );
        }
        args.reject_alias(call.path)?;
        let name = r::Expr::literal(r::Value::String(name.to_owned()), Type::String);
        Ok(r::Expr::call(
            Function::Builtin(BuiltinFunction::PropertyExists),
            vec![resolved_element, name],
            Type::Bool,
        ))
    }

    /// Finds the errors in `operand IS LABELED label`, before the one that says that BigQuery does
    /// not support it.
    pub(crate) fn check_is_labeled(
        &mut self,
        operand: &ast::Expr,
        label: &ast::GraphLabelExpr,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let resolved = self.resolve_expr(operand, scope)?;
        let Type::GraphElement(element) = resolved.ty() else {
            reject!(
                operand.span(),
                "Operand to IS LABELED must be a graph element"
            );
        };
        if !matches!(resolved, r::Expr::ColumnRef { .. }) {
            reject!(
                operand.span(),
                "Operand to IS LABELED must be a column reference"
            );
        }
        let graph = self.property_graph_of(element, None)?;
        label_expr(&graph, label, element.kind)?;
        let error = invalid!("IS [NOT] LABELED predicate is not supported yet");
        self.deferred_errors.defer(Before::Rules, error);
        Ok(r::Expr::literal(r::Value::Bool(true), Type::Bool))
    }
}

/// Rejects a PROPERTY_EXISTS call without exactly two arguments, which BigQuery checks
/// before reading any of them or the call's modifiers.
pub(crate) fn property_exists_arity(args: CallArguments<'_>, span: Span) -> Result<()> {
    if args.len() == 2 {
        return Ok(());
    }
    Err(invalid!(
        span,
        "PROPERTY_EXISTS should have exactly two arguments"
    ))
}

fn not_a_property_identifier(span: Span) -> Error {
    invalid!(
        span,
        "Second argument of PROPERTY_EXISTS must be identifier of the property"
    )
}

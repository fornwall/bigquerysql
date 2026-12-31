use super::pattern::element::label_expr;
use super::*;
use crate::analyzer::expr::CallArguments;
use crate::analyzer::expr::call::UnresolvedCall;
use crate::function::Function;
use crate::types::{GraphElementKind, GraphPathType};

/// The result type of a graph function whose signature computes it from its arguments.
pub(crate) fn result_type(function: BuiltinFunction, args: &[r::Expr]) -> Type {
    let element = |arg: &r::Expr| match arg.ty() {
        Type::GraphElement(element) => Arc::clone(element),
        other => unreachable!("a graph element slot matched a {other} argument"),
    };
    if function == BuiltinFunction::Path {
        let node_type = element(&args[0]);
        let any_edge = || {
            let graph = &node_type.graph_reference;
            GraphElementType::new(graph, GraphElementKind::Edge, [""; 0], Vec::new()).into()
        };
        let edge_type = args.get(1).map_or_else(any_edge, element);
        return Type::GraphPath(
            GraphPathType {
                node_type,
                edge_type,
            }
            .into(),
        );
    }
    let Type::GraphPath(path) = args[0].ty() else {
        unreachable!("`{}` takes a graph path", function.name());
    };
    let node = Type::GraphElement(Arc::clone(&path.node_type));
    match function {
        BuiltinFunction::Nodes => Type::Array(Arc::new(node)),
        BuiltinFunction::Edges => {
            Type::Array(Arc::new(Type::GraphElement(Arc::clone(&path.edge_type))))
        }
        BuiltinFunction::PathFirst | BuiltinFunction::PathLast => node,
        _ => unreachable!("`{}` does not compute a graph result", function.name()),
    }
}

impl Analyzer<'_> {
    /// The second argument is the name of a property as written, which becomes a STRING literal.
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
        let (element_span, at) = (element.span(), property.span());
        let Type::GraphElement(element_type) = resolved_element.ty() else {
            reject!(
                element_span,
                "First argument of PROPERTY_EXISTS must be GRAPH_ELEMENT"
            );
        };
        let name = match property.unparenthesized() {
            ast::Expr::Path(path) if path.names.len() == 1 => path.names[0].as_str(),
            _ => reject!(
                at,
                "Second argument of PROPERTY_EXISTS must be identifier of the property"
            ),
        };
        let graph = self.property_graph_of(element_type, None)?;
        if graph.property_declaration(name).is_none() {
            let (name, graph) = (to_identifier_literal(name), graph.full_name());
            reject!(
                at,
                "Property {name} is not defined in PropertyGraph {graph}"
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

    /// Finds the errors in the operands, before the one that BigQuery does not support this.
    pub(crate) fn check_is_labeled(
        &mut self,
        operand: &ast::Expr,
        label: &ast::GraphLabelExpr,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let (resolved, at) = (self.resolve_expr(operand, scope)?, operand.span());
        let Type::GraphElement(element) = resolved.ty() else {
            reject!(at, "Operand to IS LABELED must be a graph element");
        };
        if !matches!(resolved, r::Expr::ColumnRef { .. }) {
            reject!(at, "Operand to IS LABELED must be a column reference");
        }
        let graph = self.property_graph_of(element, None)?;
        label_expr(&graph, label, element.kind)?;
        let error = invalid!("IS [NOT] LABELED predicate is not supported yet");
        self.deferred_errors.defer(Before::Rules, error);
        Ok(r::Expr::literal(r::Value::Bool(true), Type::Bool))
    }
}

/// BigQuery checks the number of arguments before it reads any of them or the modifiers.
pub(crate) fn property_exists_arity(args: CallArguments<'_>, span: Span) -> Result<()> {
    if args.len() != 2 {
        reject!(span, "PROPERTY_EXISTS should have exactly two arguments");
    }
    Ok(())
}

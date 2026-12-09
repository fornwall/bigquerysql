use std::sync::Arc;

use super::super::{Analyzer, Scope};
use crate::ast;
use crate::error::{Error, Result, Span};
use crate::function::{BuiltinFunction, Function};
use crate::lexer::keyword::to_identifier_literal;
use crate::resolved as r;
use crate::types::{GraphElementKind, GraphElementType, GraphPathType, Type};

/// The result type of a graph function whose signature computes it from its arguments: the
/// path functions read their path's node and edge types, and `PATH` builds its path type from
/// the node and edge arguments, which matching has already cast to their common supertypes.
pub(in crate::analyzer) fn result_type(function: BuiltinFunction, args: &[r::Expr]) -> Type {
    let element = |arg: &r::Expr| match arg.ty() {
        Type::GraphElement(element) => Arc::clone(element),
        other => unreachable!("a graph element slot matched a {other} argument"),
    };
    if function == BuiltinFunction::Path {
        let node = element(&args[0]);
        let edge = args.get(1).map_or_else(
            || {
                Arc::new(GraphElementType::new(
                    node.graph_reference().iter().cloned(),
                    GraphElementKind::Edge,
                    Vec::new(),
                ))
            },
            element,
        );
        return Type::GraphPath(Arc::new(GraphPathType::new(node, edge)));
    }
    let Type::GraphPath(path) = args[0].ty() else {
        unreachable!("`{}` takes a graph path", function.name());
    };
    match function {
        BuiltinFunction::Nodes => {
            Type::Array(Arc::new(Type::GraphElement(Arc::clone(path.node_type()))))
        }
        BuiltinFunction::Edges => {
            Type::Array(Arc::new(Type::GraphElement(Arc::clone(path.edge_type()))))
        }
        BuiltinFunction::PathFirst | BuiltinFunction::PathLast => {
            Type::GraphElement(Arc::clone(path.node_type()))
        }
        _ => unreachable!("`{}` does not compute a graph result", function.name()),
    }
}

impl Analyzer<'_> {
    /// `PROPERTY_EXISTS(element, property)`, whose second argument names a property the graph
    /// declares rather than an expression: BigQuery resolves the element, then reads the name
    /// as written, as a STRING literal.
    pub(in crate::analyzer) fn resolve_property_exists(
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
        Ok(r::Expr::FunctionCall {
            hint_list: Vec::new(),
            function: Function::Builtin(BuiltinFunction::PropertyExists),
            written_alias: r::WrittenAlias::Canonical,
            signature: r::CallSignature::each_argument_required(),
            args: vec![resolved_element, name_literal],
            ty: Type::Bool,
            error_mode: r::ErrorMode::DefaultErrorMode,
            collation_list: r::OperationCollation::new(),
        })
    }
}

/// Rejects a PROPERTY_EXISTS call without exactly two arguments, which BigQuery checks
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

use crate::ast;
use crate::error::{Error, Result};
use crate::resolved as r;
use crate::types::Type;

use super::super::super::Analyzer;

impl Analyzer<'_> {
    pub(in crate::analyzer) fn resolve_graph_element_property_access(
        &self,
        base: r::Expr,
        field: &ast::Identifier,
    ) -> Result<r::Expr> {
        let Type::GraphElement(element_type) = base.ty() else {
            unreachable!("graph property access is dispatched only for graph elements")
        };
        let Some(property_type) = element_type.find_property_type(&field.name) else {
            return Err(Error::invalid_clause(
                Some(field.span),
                format!(
                    "Property {} is not exposed by element type {}",
                    field.name,
                    element_type.debug_string()
                ),
            ));
        };
        let ty = property_type.ty().clone();
        let names: Vec<&str> = element_type
            .graph_reference()
            .iter()
            .map(String::as_str)
            .collect();
        let Some(graph) = crate::analyzer::catalog_hit(
            self.catalog.find_property_graph(&names),
            Some(field.span),
        )?
        else {
            return Err(Error::catalog_failure(
                Some(field.span),
                format!(
                    "Property graph type references missing graph: {}",
                    element_type.graph_reference().join(".")
                ),
            ));
        };
        let declaration =
            crate::analyzer::graph::declared_property(graph.as_ref(), &field.name, field.span)?;
        Ok(r::Expr::GraphGetElementProperty(Box::new(
            r::GraphGetElementProperty {
                expr: Box::new(base),
                property: declaration,
                ty,
            },
        )))
    }
}

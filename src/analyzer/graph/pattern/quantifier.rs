use std::sync::Arc;

use crate::ast;
use crate::error::{Error, Result};
use crate::resolved as r;
use crate::types::Type;

use super::super::super::{Analyzer, NamedColumn, Scope};

impl Analyzer<'_> {
    pub(super) fn resolve_graph_path_quantifier(
        &mut self,
        quantifier: &ast::Quantifier,
    ) -> Result<r::GraphPathPatternQuantifier> {
        use ast::{QuantifierKind as Kind, QuantifierSymbol as Symbol};

        let (lower_bound, upper_bound) = match &quantifier.kind {
            Kind::Fixed(bound) => {
                let bound = self.resolve_graph_quantifier_bound(bound)?;
                (bound.clone(), Some(bound))
            }
            Kind::Bounded { lower, upper } => {
                let lower = lower
                    .bound
                    .as_ref()
                    .map(|bound| self.resolve_graph_quantifier_bound(bound))
                    .transpose()?
                    .unwrap_or_else(|| r::Expr::int64_literal(0));
                let upper = upper
                    .bound
                    .as_ref()
                    .map(|bound| self.resolve_graph_quantifier_bound(bound))
                    .transpose()?;
                (lower, upper)
            }
            Kind::Symbol(Symbol::Plus) => (r::Expr::int64_literal(1), None),
            Kind::Symbol(Symbol::Star) => (r::Expr::int64_literal(0), None),
            Kind::Symbol(Symbol::QuestionMark) => {
                (r::Expr::int64_literal(0), Some(r::Expr::int64_literal(1)))
            }
        };
        Ok(r::GraphPathPatternQuantifier {
            lower_bound,
            upper_bound,
        })
    }

    pub(super) fn quantify_graph_names(
        &mut self,
        names: &[NamedColumn],
    ) -> (Vec<NamedColumn>, Vec<r::GraphMakeArrayVariable>) {
        let mut group_names = Vec::with_capacity(names.len());
        let mut variables = Vec::with_capacity(names.len());
        for named in names {
            let array = self.new_column(
                named.column.table_name.as_ref(),
                named.name.as_ref(),
                Type::Array(Arc::new(named.column.ty.clone())),
            );
            variables.push(r::GraphMakeArrayVariable {
                element: named.column.clone(),
                array: array.clone(),
            });
            group_names.push(NamedColumn {
                excluded_field_names: named.excluded_field_names.clone(),
                ..NamedColumn::explicit(named.name.clone(), array)
            });
        }
        (group_names, variables)
    }

    pub(super) fn graph_path_endpoint(&mut self, name: &str, ty: Type) -> r::ResolvedColumn {
        let column = self.new_column("$path_scan", name, ty);
        self.recorded_column_access.insert(column.id);
        column
    }

    fn resolve_graph_quantifier_bound(&mut self, bound: &ast::Expr) -> Result<r::Expr> {
        let resolved = self.resolve_expr(bound, &Scope::empty())?;
        if !super::super::is_int64_literal_or_parameter(&resolved) {
            return Err(Error::invalid_clause_argument(
                Some(bound.span()),
                "graph quantifier expects an integer literal or parameter",
            ));
        }
        Ok(resolved)
    }
}

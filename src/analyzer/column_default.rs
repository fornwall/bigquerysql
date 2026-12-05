use super::types::CoercionMode;
use super::{Analyzer, ExprContext, Scope};
use crate::ast;
use crate::error::{AnalysisKind, Result};
use crate::resolved as r;
use crate::types::Type;
use std::rc::Rc;

pub(super) const CLAUSE: &str = "a column default expression";

pub(super) const A_COLUMN_REFERENCE: &str = "Default value expressions cannot reference columns";

pub(super) const A_SUBQUERY: &str = "A column default expression must not include a subquery";

pub(super) const A_QUERY_PARAMETER: &str =
    "Query parameters cannot be used inside a column default expression";

pub(super) const AN_ANALYTIC_CALL: &str =
    "Analytic functions cannot be used inside a column default expression";

pub(super) fn scope_refusing_every_column<'a>(
    column_names: impl IntoIterator<Item = &'a str>,
) -> Scope {
    let refusals = column_names
        .into_iter()
        .map(|name| (name.to_string(), A_COLUMN_REFERENCE.into()))
        .collect();
    Scope {
        alias_errors: Rc::new(refusals),
        ..Scope::empty()
    }
}

impl Analyzer<'_> {
    pub(super) fn resolve_column_default_value(
        &mut self,
        expr: &ast::Expr,
        column_type: Option<&Type>,
        scope: &Scope,
    ) -> Result<r::ColumnDefaultValue> {
        let written = expr.unparenthesized().span();
        let resolved = self.while_resolving_a_column_default_expression(|analyzer| {
            analyzer.in_context(ExprContext::clause(CLAUSE), |analyzer| {
                analyzer.resolve_expr(expr, scope)
            })
        })?;
        let expression = match column_type {
            Some(ty) => self.coerce_expr_to_type(
                resolved,
                ty,
                CoercionMode::ImplicitAssignment,
                Some(written),
                AnalysisKind::TypeMismatch,
                &|target, actual| {
                    format!(
                        "Column default expression has type {actual} which cannot be assigned to \
                         column type {target}"
                    )
                },
            )?,
            None => resolved,
        };
        Ok(r::ColumnDefaultValue {
            expression,
            sql: self.src[written.start..written.end].to_string(),
        })
    }

    fn while_resolving_a_column_default_expression<T>(
        &mut self,
        f: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        let saved = std::mem::replace(&mut self.in_a_column_default_expression, true);
        let out = self.while_query_parameters_are_refused(A_QUERY_PARAMETER, f);
        self.in_a_column_default_expression = saved;
        out
    }

    pub(super) fn while_query_parameters_are_refused<T>(
        &mut self,
        reason: &'static str,
        f: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        let saved = self.query_parameters_refused_because.replace(reason);
        let out = f(self);
        self.query_parameters_refused_because = saved;
        out
    }
}

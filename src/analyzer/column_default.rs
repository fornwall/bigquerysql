use super::types::CoercionMode;
use super::{Analyzer, ExprContext, ParameterlessBody, Scope};
use crate::ast;
use crate::error::{AnalysisKind, Result};
use crate::resolved as r;
use crate::types::Type;
use std::rc::Rc;

pub(super) const CLAUSE: &str = "a column default expression";

pub(super) const A_COLUMN_REFERENCE: &str = "Default value expressions cannot reference columns";

pub(super) const A_SUBQUERY: &str = "A column default expression must not include a subquery";

pub(super) const AN_ANALYTIC_CALL: &str =
    "Analytic functions cannot be used inside a column default expression";

pub(super) fn scope_rejecting_every_column<'a>(
    column_names: impl IntoIterator<Item = &'a str>,
) -> Scope {
    let rejections = column_names
        .into_iter()
        .map(|name| (name.to_string(), A_COLUMN_REFERENCE.into()))
        .collect();
    Scope {
        alias_errors: Rc::new(rejections),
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
        let resolved = self.enclosed(
            |enclosure| enclosure.parameterless_body = Some(ParameterlessBody::ColumnDefault),
            |analyzer| {
                analyzer.in_context(ExprContext::clause(CLAUSE), |analyzer| {
                    analyzer.resolve_expr(expr, scope)
                })
            },
        )?;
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
}

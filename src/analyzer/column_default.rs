use super::{Analyzer, Scope};
use crate::ast;
use crate::error::Result;
use crate::resolved as r;
use crate::types::Type;
use std::rc::Rc;

pub(super) const CLAUSE: &str = "a column default expression";

pub(super) const A_COLUMN_REFERENCE: &str = "Default value expressions cannot reference columns";

pub(super) fn scope_rejecting_every_column(column_names: &[&str]) -> Scope {
    let rejections = (column_names.iter())
        .map(|name| ((*name).to_owned(), A_COLUMN_REFERENCE.into()))
        .collect();
    Scope {
        name_errors: Rc::new(rejections),
        ..Scope::default()
    }
}

impl Analyzer<'_> {
    pub(super) fn resolve_column_default_value(
        &mut self,
        expr: &ast::Expr,
        column_type: Option<&Type>,
        scope: &Scope,
    ) -> Result<r::ColumnDefaultValue> {
        self.in_request_time_zone(|analyzer| {
            analyzer.resolve_column_default_in_its_time_zone(expr, column_type, scope)
        })
    }

    fn resolve_column_default_in_its_time_zone(
        &mut self,
        expr: &ast::Expr,
        column_type: Option<&Type>,
        scope: &Scope,
    ) -> Result<r::ColumnDefaultValue> {
        let written = expr.span();
        let resolved = self.enclosed(
            |enclosing| {
                enclosing.subquery_error =
                    Some("A column default expression must not include a subquery");
                enclosing.analytic_call_error =
                    Some("Analytic functions cannot be used inside a column default expression");
                enclosing.query_parameter_error =
                    Some("Query parameters cannot be used inside a column default expression");
            },
            |analyzer| analyzer.resolve_expr_in(CLAUSE, expr, scope),
        )?;
        let checked_expression = match column_type {
            Some(ty) => {
                self.coerce_expr_to_type(resolved, ty, Some(written), &|target, actual| {
                    format!(
                        "Column default expression has type {actual} which cannot be assigned to \
                         column type {target}"
                    )
                })?
            }
            None => resolved,
        };
        Ok(r::ColumnDefaultValue {
            checked_expression,
            sql: self.src[written.start..written.end].to_string(),
        })
    }
}

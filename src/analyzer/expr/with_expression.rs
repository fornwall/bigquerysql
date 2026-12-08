use std::sync::Arc;

use crate::analyzer::scope::Scope;
use crate::analyzer::{Analyzer, WithExpressionColumn};
use crate::ast;
use crate::error::{Error, Result};
use crate::resolved as r;

pub(in crate::analyzer) const AGGREGATE_OR_ANALYTIC_ARGUMENT: &str = "Columns introduced by WITH cannot be used in the arguments to aggregate or analytic \
     functions.";

const WITH_EXPR_TABLE: &str = "$with_expr";

impl Analyzer<'_> {
    pub(super) fn resolve_with_expression(
        &mut self,
        select_list: &[ast::SelectColumn],
        output: &ast::Expr,
        scope: &Scope,
    ) -> Result<r::Expr> {
        // The body's variables stay visible only while it resolves, so they leave
        // here, on every exit, errors included.
        let introduced_before = self.with_expression_columns.len();
        let resolved = if self.multi_level_argument_grouping().is_some() {
            let context = crate::analyzer::ExprContext {
                clause: "WITH expression",
                ..self.expr_context.clone()
            };
            self.in_context(context, |analyzer| {
                analyzer.resolve_with_expression_body(select_list, output, scope)
            })
        } else {
            self.resolve_with_expression_body(select_list, output, scope)
        };
        self.with_expression_columns.truncate(introduced_before);
        resolved
    }

    fn resolve_with_expression_body(
        &mut self,
        select_list: &[ast::SelectColumn],
        output: &ast::Expr,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let mut visible = scope.clone();
        let mut assignment_list: Vec<r::ComputedColumn> = Vec::with_capacity(select_list.len());
        for item in select_list {
            let (written, alias) = variable(item)?;
            let expr = self.resolve_expr(written, &visible)?;
            let column = self.new_column_for_expr(WITH_EXPR_TABLE, alias, &expr);
            visible.bind_expression(alias, column.clone());
            self.with_expression_columns.push(WithExpressionColumn {
                id: column.id,
                name: Arc::clone(&column.name),
            });
            assignment_list.push(r::ComputedColumn { column, expr });
        }
        let expr = self.resolve_expr(output, &visible)?;
        Ok(r::Expr::WithExpr(Box::new(r::WithExpr {
            ty: expr.ty().clone(),
            assignment_list,
            expr,
        })))
    }
}

fn variable(item: &ast::SelectColumn) -> Result<(&ast::Expr, &str)> {
    match item {
        ast::SelectColumn::Expr {
            expr,
            alias: Some(alias),
            order: None,
            ..
        } => Ok((expr, alias.name.name.as_str())),
        _ => Err(Error::unsupported(
            "a `WITH` expression variable that is not `name AS value` (the grammar admits only \
             that shape, so reaching this is a parser change rather than a query)",
        )),
    }
}

use crate::analyzer::scope::{NamedColumn, Scope, no_columns};
use crate::analyzer::{Analyzer, ExprContext};
use crate::ast;
use crate::error::{Error, Result};
use crate::resolved as r;
use std::rc::Rc;

const WITH_EXPR_TABLE: &str = "$with_expr";

impl Analyzer<'_> {
    pub(super) fn resolve_with_expression(
        &mut self,
        select_list: &[ast::SelectColumn],
        output: &ast::Expr,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let context = ExprContext {
            clause: "WITH expression",
            ..self.expr_context.clone()
        };
        self.in_context(context, |analyzer| {
            let mut visible = scope.clone();
            Rc::make_mut(&mut visible.variables).push(no_columns());
            let mut assignment_list = Vec::with_capacity(select_list.len());
            for item in select_list {
                let (written, alias) = variable(item)?;
                let expr = analyzer.resolve_expr(written, &visible)?;
                let column = analyzer.new_column_for_expr(WITH_EXPR_TABLE, alias, &expr);
                let variables = Rc::make_mut(&mut visible.variables);
                let variables = variables.last_mut().expect("pushed above");
                Rc::make_mut(variables).push(NamedColumn::explicit(alias, column.clone()));
                assignment_list.push(r::ComputedColumn { column, expr });
            }
            let expr = analyzer.resolve_expr(output, &visible)?;
            Ok(r::Expr::WithExpr(Box::new(r::WithExpr {
                ty: expr.ty().clone(),
                assignment_list,
                expr,
            })))
        })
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

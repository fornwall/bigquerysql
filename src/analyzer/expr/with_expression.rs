use crate::analyzer::scope::{NamedColumn, Scope, no_columns};
use crate::analyzer::{Analyzer, ExprContext};
use crate::ast;
use crate::error::Result;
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
            visible.match_list = None;
            let mut assignment_list = Vec::with_capacity(select_list.len());
            for item in select_list {
                let ast::SelectColumn::Expr {
                    expr: value,
                    alias: Some(alias),
                    ..
                } = item
                else {
                    unreachable!("the parser reads each variable as `name AS value`")
                };
                let alias = alias.name.as_str();
                let expr = analyzer.resolve_expr(value, &visible)?;
                let computed = match analyzer.block.subqueries.take_variable(value) {
                    Some(column) => r::ComputedColumn { column, expr },
                    None => {
                        let computed = analyzer.compute_column(WITH_EXPR_TABLE, alias.into(), expr);
                        let subqueries = &mut analyzer.block.subqueries;
                        subqueries.record_variable(value, &computed.column);
                        computed
                    }
                };
                let variables = Rc::make_mut(&mut visible.variables);
                let variables = variables.last_mut().expect("pushed above");
                Rc::make_mut(variables).push(NamedColumn::explicit(alias, computed.column.clone()));
                assignment_list.push(computed);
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

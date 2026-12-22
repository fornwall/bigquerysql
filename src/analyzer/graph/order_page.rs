use crate::ast;
use crate::error::Result;
use crate::resolved as r;
use crate::types::Type;

use super::super::limit::limit_offset_scan;
use super::super::{Analyzer, ExprContext, OrderByOrdinals, wrap_in_order_by};
use super::operator::WorkingTable;

impl Analyzer<'_> {
    pub(super) fn resolve_graph_order_page(
        &mut self,
        order_page: &ast::GqlOrderByAndPage,
        mut input: WorkingTable,
    ) -> Result<WorkingTable> {
        if let Some(order_by) = &order_page.order_by {
            let scope = self.graph_scope(&input.names);
            let context = ExprContext::with_inline_windows("GQL standalone ORDER BY");
            let ordinals = OrderByOrdinals::RejectedInGql;
            let (scan, plan) = self.resolve_over_graph_rows(input.scan, context, |analyzer| {
                analyzer.resolve_order_by(order_by, &scope, &scope.columns, ordinals)
            })?;
            let column_list = scan.column_list().to_vec();
            input.scan = wrap_in_order_by(scan, plan, column_list);
        }
        match &order_page.page {
            Some(page) => self.resolve_graph_page(page, input),
            None => Ok(input),
        }
    }

    pub(super) fn resolve_graph_page(
        &mut self,
        page: &ast::GqlPage,
        input: WorkingTable,
    ) -> Result<WorkingTable> {
        let scope = self.graph_scope(&input.names);
        let limit = match &page.limit {
            Some(limit) => self.resolve_limit_operand(&limit.value, &scope, "LIMIT")?,
            None => r::Expr::literal(r::Value::Int64(i64::MAX / 2), Type::Int64),
        };
        let offset = page
            .offset
            .as_ref()
            .map(|offset| self.resolve_limit_operand(&offset.value, &scope, "OFFSET"))
            .transpose()?;
        Ok(WorkingTable {
            scan: limit_offset_scan(input.scan, limit, offset),
            ..input
        })
    }
}

use std::rc::Rc;

use crate::ast;
use crate::error::Result;
use crate::resolved as r;
use crate::types::Type;

use super::super::limit::{LimitOperandClause, limit_offset_scan};
use super::super::{
    AnalyticContext, Analyzer, ExprContext, NameList, OrderByOrdinals, columns_of, types,
    wrap_in_order_by,
};
use super::operator::WorkingTable;

impl Analyzer<'_> {
    pub(super) fn resolve_graph_order_page(
        &mut self,
        order_page: &ast::GqlOrderByAndPage,
        mut input: WorkingTable,
    ) -> Result<WorkingTable> {
        if let Some(order_by) = &order_page.order_by {
            let scope = self.graph_scope(&input.names);
            let names = Rc::new(NameList::new(input.names.clone()));
            let context = ExprContext {
                clause: "GQL standalone ORDER BY",
                analytic: AnalyticContext::Allowed,
                ..ExprContext::default()
            };
            let ordinals = OrderByOrdinals::RejectedInGql;
            let plan = self.in_graph_context(context, |analyzer| {
                analyzer.resolve_order_by(order_by, &scope, &names, ordinals)
            })?;
            input.scan = wrap_in_order_by(input.scan, plan, columns_of(&input.names));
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
            Some(limit) => {
                self.resolve_limit_operand(&limit.value, &scope, LimitOperandClause::Limit)?
            }
            None => types::lit(r::Value::Int64(i64::MAX / 2), Type::Int64),
        };
        let offset = page
            .offset
            .as_ref()
            .map(|offset| {
                self.resolve_limit_operand(&offset.value, &scope, LimitOperandClause::Offset)
            })
            .transpose()?;
        Ok(WorkingTable {
            scan: limit_offset_scan(input.scan, limit, offset),
            ..input
        })
    }
}

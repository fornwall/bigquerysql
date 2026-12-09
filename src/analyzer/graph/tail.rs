use std::rc::Rc;

use crate::ast;
use crate::error::Result;
use crate::resolved as r;

use super::super::{
    AnalyticContext, Analyzer, ExprContext, LimitOperandClause, NameList, OrderByOrdinals,
    SharedNames, types, wrap_in_order_by,
};
use super::operator::WorkingTable;

impl Analyzer<'_> {
    pub(super) fn resolve_graph_order_page(
        &mut self,
        order_page: &ast::GqlOrderByAndPage,
        input: WorkingTable,
    ) -> Result<WorkingTable> {
        let resolved = self.resolve_graph_order(order_page.order_by.as_ref(), input)?;
        match &order_page.page {
            Some(page) => self.resolve_graph_page(page, resolved),
            None => Ok(resolved),
        }
    }

    pub(super) fn resolve_graph_order(
        &mut self,
        order_by: Option<&ast::OrderBy>,
        input: WorkingTable,
    ) -> Result<WorkingTable> {
        let Some(order_by) = order_by else {
            return Ok(input);
        };
        let scope = self.graph_scope(&input.names);
        let select_names: SharedNames = Rc::new(NameList::new(input.names.clone()));
        let context = ExprContext {
            clause: "GQL standalone ORDER BY",
            analytic: AnalyticContext::Allowed,
            ..ExprContext::default()
        };
        let plan = self.in_graph_context(context, |analyzer| {
            analyzer.resolve_order_by(
                order_by,
                &scope,
                &select_names,
                OrderByOrdinals::RejectedInGql,
            )
        })?;
        let column_list = input
            .names
            .iter()
            .map(|named| named.column.clone())
            .collect();
        let scan = wrap_in_order_by(input.scan, plan, column_list);

        Ok(WorkingTable {
            scan,
            names: input.names,
            names_span: input.names_span,
        })
    }

    pub(super) fn resolve_graph_page(
        &mut self,
        page: &ast::GqlPage,
        input: WorkingTable,
    ) -> Result<WorkingTable> {
        let scope = self.graph_scope(&input.names);
        let limit = page
            .limit
            .as_ref()
            .map(|limit| {
                self.resolve_limit_operand(&limit.value, &scope, LimitOperandClause::Limit)
            })
            .transpose()?
            .unwrap_or_else(|| {
                types::lit(r::Value::Int64(i64::MAX / 2), crate::types::Type::Int64)
            });
        let offset = page
            .offset
            .as_ref()
            .map(|offset| {
                self.resolve_limit_operand(&offset.value, &scope, LimitOperandClause::Offset)
            })
            .transpose()?;
        let column_list = input.scan.column_list().to_vec();
        Ok(WorkingTable {
            scan: r::Scan::LimitOffset(Box::new(r::LimitOffsetScan {
                is_ordered: input.scan.is_ordered(),
                input: r::ScanSpine::new(input.scan),
                limit,
                offset,
                column_list,
            })),
            names: input.names,
            names_span: input.names_span,
        })
    }
}

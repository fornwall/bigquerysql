use super::index::HashIndex;
use super::{Analyzer, Scope, SharedNames, aggregate, types, wrap_in_project};
use crate::ast;
use crate::error::{Error, Result};
use crate::resolved as r;

pub(super) struct OrderByPlan {
    pub(super) hints: Vec<r::ResolvedOption>,
    pub(super) items: Vec<r::OrderByItem>,
    pub(super) computed: Vec<r::ComputedColumn>,
}

pub(super) const ORDER_BY_PRODUCER: &str = "$orderby";

pub(super) enum SortKey {
    Ordinal(i64),
    Expr(r::Expr),
}

/// Whether an ORDER BY integer literal names a select-list column by position.
#[derive(Clone, Copy, Default)]
pub(super) enum OrderByOrdinals {
    #[default]
    Allowed,
    /// GQL sorts only by expressions.
    RejectedInGql,
}

pub(super) fn classify_sort_key(
    expr: r::Expr,
    span: crate::Span,
    ordinals: OrderByOrdinals,
) -> Result<SortKey> {
    let ordinal = match &expr {
        r::Expr::Literal {
            has_explicit_type: true,
            ..
        } => return Ok(SortKey::Expr(expr)),
        r::Expr::Literal {
            value: r::Value::Int64(n),
            ..
        } => match ordinals {
            OrderByOrdinals::Allowed => *n,
            OrderByOrdinals::RejectedInGql => {
                return Err(Error::invalid_clause_argument(
                    Some(span),
                    "ORDER BY ordinal is not allowed in GQL",
                ));
            }
        },
        r::Expr::Literal { .. } => {
            return Err(Error::invalid_clause_argument(
                Some(span),
                "Cannot ORDER BY literal values",
            ));
        }
        _ => return Ok(SortKey::Expr(expr)),
    };
    if ordinal < 1 {
        return Err(Error::invalid_clause_argument(
            Some(span),
            format!(
                "ORDER BY column number item is out of range. Column numbers must be greater than or equal to one. Found : {ordinal}"
            ),
        ));
    }
    Ok(SortKey::Ordinal(ordinal))
}

pub(super) fn reject_order_by_collate(item: &ast::OrderingExpression) -> Result<()> {
    match &item.collate {
        None => Ok(()),
        Some(collate) => Err(Error::feature_not_enabled(
            Some(collate.span),
            "COLLATE is not supported",
        )),
    }
}

pub(super) fn order_by_item(
    column_ref: r::KeyColumnRef,
    direction: ast::OrderingDirection,
    null_order: Option<&ast::NullOrder>,
) -> r::OrderByItem {
    r::OrderByItem {
        collation: column_ref.column.collation.clone(),
        column_ref,
        is_descending: direction == ast::OrderingDirection::Desc,
        null_order: match null_order.map(|order| order.nulls_first) {
            None => r::NullOrderMode::Unspecified,
            Some(true) => r::NullOrderMode::NullsFirst,
            Some(false) => r::NullOrderMode::NullsLast,
        },
    }
}

pub(super) fn wrap_in_order_by(
    input: r::Scan,
    plan: OrderByPlan,
    column_list: Vec<r::ResolvedColumn>,
) -> r::Scan {
    r::Scan::OrderBy(r::OrderByScan {
        hint_list: plan.hints,
        input: r::ScanSpine::new(wrap_in_project(input, plan.computed)),
        items: plan.items,
        column_list,
        is_ordered: true,
    })
}

impl Analyzer<'_> {
    pub(super) fn resolve_order_by(
        &mut self,
        order_by: &ast::OrderBy,
        scope: &Scope,
        select_columns: &SharedNames,
        ordinals: OrderByOrdinals,
    ) -> Result<OrderByPlan> {
        let hints = self.resolve_hint(order_by.hint.as_ref())?;
        let keys = self.resolve_order_by_keys(order_by, scope, select_columns, ordinals)?;
        self.finish_order_by(order_by, select_columns, keys, hints)
    }

    pub(super) fn resolve_order_by_keys(
        &mut self,
        order_by: &ast::OrderBy,
        scope: &Scope,
        select_columns: &SharedNames,
        ordinals: OrderByOrdinals,
    ) -> Result<Vec<SortKey>> {
        let ob_scope = scope.with_select_aliases(select_columns);
        let mut keys = Vec::with_capacity(order_by.items.len());
        for item in &order_by.items {
            let expr = self.resolve_ordering_expr(&item.expr, &ob_scope)?;
            keys.push(classify_sort_key(expr, item.span, ordinals)?);
        }
        Ok(keys)
    }

    pub(super) fn finish_order_by(
        &mut self,
        order_by: &ast::OrderBy,
        select_columns: &SharedNames,
        keys: Vec<SortKey>,
        hints: Vec<r::ResolvedOption>,
    ) -> Result<OrderByPlan> {
        let mut plan = OrderByPlan {
            hints,
            items: Vec::with_capacity(order_by.items.len()),
            computed: Vec::new(),
        };
        // The computed expressions by hash.
        let mut index = HashIndex::default();
        for (idx, (item, key)) in order_by.items.iter().zip(keys).enumerate() {
            let column = match key {
                SortKey::Ordinal(n) => {
                    let at = usize::try_from(n - 1).ok();
                    let Some(named) = at.and_then(|at| select_columns.get(at)) else {
                        return Err(Error::invalid_clause_argument(
                            Some(item.span),
                            format!("ORDER BY is out of SELECT column number range: {n}"),
                        ));
                    };
                    named.column.clone()
                }
                SortKey::Expr(expr) => {
                    let hash = aggregate::group_key_hash(&expr);
                    let equal = |&at: &usize| {
                        aggregate::same_expression_for_group_by(&plan.computed[at].expr, &expr)
                    };
                    if let Some(at) = hash.and_then(|hash| index.positions(hash).find(equal)) {
                        plan.computed[at].column.clone()
                    } else {
                        let name = format!("$orderbycol{}", idx + 1);
                        let (column, computed) =
                            self.passthrough_or_compute(expr, ORDER_BY_PRODUCER, name);
                        if let (Some(hash), Some(_)) = (hash, &computed) {
                            index.insert(hash, plan.computed.len());
                        }
                        plan.computed.extend(computed);
                        column
                    }
                }
            };
            reject_order_by_collate(item)?;
            types::reject_unorderable_order_by(&column.ty, item.span)?;
            plan.items.push(order_by_item(
                r::KeyColumnRef::local(column),
                item.direction,
                item.null_order.as_ref(),
            ));
        }
        Ok(plan)
    }
}

use super::*;

pub(super) struct OrderByPlan {
    pub(super) hints: Vec<r::ResolvedOption>,
    pub(super) items: Vec<r::OrderByItem>,
    pub(super) computed: Vec<r::ComputedColumn>,
}

pub(super) const ORDER_BY_PRODUCER: &str = "$orderby";

pub(super) const PIPE_ORDER_BY: &str = "pipe ORDER BY clause";

pub(super) enum SortKey {
    Ordinal(i64),
    Expr(r::Expr),
}

/// `is_gql` for an ORDER BY of GQL, where no integer literal names a column by position.
pub(super) fn classify_sort_key(expr: r::Expr, span: Span, is_gql: bool) -> Result<SortKey> {
    match types::literal_value(&expr) {
        None => Ok(SortKey::Expr(expr)),
        Some(r::Value::Int64(_)) if is_gql => {
            reject!(span, "ORDER BY ordinal is not allowed in GQL")
        }
        Some(r::Value::Int64(ordinal @ 1..)) => Ok(SortKey::Ordinal(*ordinal)),
        Some(r::Value::Int64(ordinal)) => reject!(
            span,
            "ORDER BY column number item is out of range. Column numbers must be greater than or \
             equal to one. Found : {ordinal}"
        ),
        Some(_) => reject!(span, "Cannot ORDER BY literal values"),
    }
}

pub(super) fn reject_order_by_collate(item: &ast::OrderingExpression) -> Result<()> {
    match &item.collate {
        None => Ok(()),
        Some(collate) => Err(invalid!(collate.span, "COLLATE is not supported")),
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
        input: r::Spine::new(wrap_in_project(input, plan.computed)),
        items: plan.items,
        column_list,
    })
}

impl Analyzer<'_> {
    pub(super) fn resolve_order_by(
        &mut self,
        order_by: &ast::OrderBy,
        scope: &Scope,
        select_columns: &SharedNames,
        is_gql: bool,
    ) -> Result<OrderByPlan> {
        let keys = self.resolve_order_by_keys(order_by, scope, is_gql)?;
        self.finish_order_by(order_by, select_columns, keys)
    }

    pub(super) fn resolve_order_by_keys(
        &mut self,
        order_by: &ast::OrderBy,
        scope: &Scope,
        is_gql: bool,
    ) -> Result<Vec<SortKey>> {
        let mut keys = Vec::with_capacity(order_by.items.len());
        for item in &order_by.items {
            let expr = self.resolve_ordering_expr(&item.expr, scope)?;
            keys.push(classify_sort_key(expr, item.span, is_gql)?);
        }
        Ok(keys)
    }

    /// Computes the resolved `keys`, then resolves the hint, whose errors BigQuery reports last.
    pub(super) fn finish_order_by(
        &mut self,
        order_by: &ast::OrderBy,
        select_columns: &SharedNames,
        keys: Vec<SortKey>,
    ) -> Result<OrderByPlan> {
        let mut plan = OrderByPlan {
            hints: Vec::new(),
            items: Vec::with_capacity(order_by.items.len()),
            computed: Vec::new(),
        };
        for (idx, (item, key)) in order_by.items.iter().zip(keys).enumerate() {
            let column = match key {
                SortKey::Ordinal(n) => {
                    let at = usize::try_from(n - 1).ok();
                    let Some(named) = at.and_then(|at| select_columns.get(at)) else {
                        let count = select_columns.len();
                        let problem = if self.expr_context.clause == PIPE_ORDER_BY {
                            format!(
                                "column number exceeds input table column count: {n} vs {count}"
                            )
                        } else {
                            format!("is out of SELECT column number range: {n}")
                        };
                        reject!(item.span, "ORDER BY {problem}");
                    };
                    named.column.clone()
                }
                SortKey::Expr(expr) => {
                    let mut earlier = plan.computed.iter();
                    let equal = earlier.find(|computed| {
                        aggregate::same_expression_for_group_by(&computed.expr, &expr)
                    });
                    if let Some(computed) = equal {
                        computed.column.clone()
                    } else {
                        let name = numbered_name("$orderbycol", idx + 1);
                        let (column, computed) =
                            self.passthrough_or_compute(expr, ORDER_BY_PRODUCER, name);
                        plan.computed.extend(computed);
                        column
                    }
                }
            };
            reject_order_by_collate(item)?;
            types::reject_unorderable_order_by(&column.ty, item.span)?;
            let (key, null_order) = (r::KeyColumnRef::local(column), item.null_order.as_ref());
            plan.items
                .push(order_by_item(key, item.direction, null_order));
        }
        plan.hints = self.resolve_hint(order_by.hint.as_ref())?;
        Ok(plan)
    }
}

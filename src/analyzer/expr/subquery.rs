use crate::analyzer::aggregate::{Aggregation, EnclosingQuery};
use crate::analyzer::query::QueryRole;
use crate::analyzer::scope::CorrelationScope;
use crate::analyzer::types::{self, add_cast_or_convert_literal};
use crate::analyzer::{
    AnalyticContext, Analyzer, ExprContext, NamedColumn, Scope, SharedNames, functions,
    project_scan,
};
use crate::ast;
use crate::error::{Error, Result};
use crate::hash::FastMap;
use crate::lexer::keyword::to_identifier_literal;
use crate::resolved as r;
use crate::resolved::visit::{Node, Visitable};
use crate::stable_sort;
use crate::types::Type;
use std::rc::Rc;
use std::sync::Arc;

const EXPR_SUBQUERY_PRODUCER: &str = "$expr_subquery";

/// The expression subqueries that the first pass over a SELECT list resolved, for the second
/// pass to reuse.
///
/// Resolving them again would make the work exponential in how deeply such SELECTs nest. An
/// aggregating second pass reuses only uncorrelated subqueries, since correlated ones may read
/// grouped columns; an analytic one resolves in the first pass's scope and reuses them all. A
/// subquery is known by its address: the analyzer neither builds nor copies parse nodes, so
/// both passes resolve subqueries of the borrowed parse tree, where each keeps one address.
#[derive(Default)]
pub(in crate::analyzer) struct SelectSubqueries {
    recording: bool,
    replaying: bool,
    queries: FastMap<usize, ResolvedSubquery>,
}

struct ResolvedSubquery {
    span: crate::Span,
    scan: r::Scan,
    names: SharedNames,
    correlated: bool,
}

impl SelectSubqueries {
    pub(in crate::analyzer) fn recording(enabled: bool) -> Self {
        Self {
            recording: enabled,
            ..Self::default()
        }
    }

    pub(in crate::analyzer) fn pause(&mut self) {
        self.recording = false;
    }

    /// Starts reusing the recorded subqueries, except those `retained` first-pass expressions
    /// still hold and, unless the second pass resolves in the first pass's scope, correlated ones.
    pub(in crate::analyzer) fn replay<'a>(
        &mut self,
        retained: impl Iterator<Item = &'a r::Expr>,
        same_scope: bool,
    ) {
        if self.queries.is_empty() {
            return;
        }
        let mut produced = crate::analyzer::prune::ColumnIdSet::default();
        for expr in retained {
            for node in expr.descendants() {
                if let Node::Scan(scan) = node {
                    produced.extend(scan.column_list().iter().map(|column| column.id));
                }
            }
        }
        self.queries.retain(|_, resolved| {
            (same_scope || !resolved.correlated)
                && !resolved
                    .scan
                    .column_list()
                    .iter()
                    .any(|column| produced.contains(column.id))
        });
        self.replaying = true;
    }

    fn take(&mut self, query: &ast::Query) -> Option<(r::Scan, SharedNames)> {
        if !self.replaying {
            return None;
        }
        let resolved = self.queries.remove(&std::ptr::from_ref(query).addr())?;
        debug_assert_eq!(resolved.span, query.span, "one address holds one subquery");
        Some((resolved.scan, resolved.names))
    }

    fn record(&mut self, query: &ast::Query, scan: &r::Scan, names: &SharedNames) {
        if self.recording {
            self.queries.insert(
                std::ptr::from_ref(query).addr(),
                ResolvedSubquery {
                    span: query.span,
                    scan: scan.clone(),
                    names: Rc::clone(names),
                    correlated: !free_columns(scan.as_node()).is_empty(),
                },
            );
        }
    }
}

impl Analyzer<'_> {
    pub(in crate::analyzer) fn resolve_expression_subquery(
        &mut self,
        modifier: ast::SubqueryModifier,
        hint: Option<&ast::Hint>,
        query: &ast::Query,
        span: crate::Span,
        scope: &Scope,
    ) -> Result<r::Expr> {
        if let Some(message) = self.enclosing.subquery_error {
            return Err(Error::invalid_clause(Some(span), message));
        }
        self.reject_horizontal_aggregate_subquery(span)?;
        let hint_list = self.resolve_hint(hint)?;

        let subquery_type = match modifier {
            ast::SubqueryModifier::Scalar | ast::SubqueryModifier::Value => r::SubqueryType::Scalar,
            ast::SubqueryModifier::Exists => r::SubqueryType::Exists,
            ast::SubqueryModifier::Array => r::SubqueryType::Array,
        };
        let (subquery, namelist) = self.resolve_subquery(query, scope)?;
        self.finish_expression_subquery(subquery_type, hint_list, span, subquery, namelist)
    }

    fn finish_expression_subquery(
        &mut self,
        subquery_type: r::SubqueryType,
        hint_list: Vec<r::ResolvedOption>,
        span: crate::Span,
        mut subquery: r::Scan,
        namelist: SharedNames,
    ) -> Result<r::Expr> {
        let ty = if subquery_type == r::SubqueryType::Exists {
            Type::Bool
        } else {
            let [only] = &namelist[..] else {
                return Err(Error::invalid_clause(
                    Some(span),
                    format!(
                        "{} subquery cannot have more than one column unless using SELECT AS \
                         STRUCT to build STRUCT values",
                        if subquery_type == r::SubqueryType::Array {
                            "ARRAY"
                        } else {
                            "Scalar"
                        }
                    ),
                ));
            };
            let ty = only.column.ty.clone();
            self.prune_subquery_to_namelist(&mut subquery, &namelist);
            ty
        };

        let ty = match subquery_type {
            r::SubqueryType::Array => Type::Array(Arc::new(array_element_type(ty, span)?)),
            _ => ty,
        };

        Ok(r::Expr::SubqueryExpr(Box::new(r::SubqueryExpr {
            hint_list,
            subquery_type,
            parameter_list: self.correlation_parameters(&subquery),
            in_expr: None,
            subquery: Box::new(subquery),
            ty,
            in_collation: Default::default(),
        })))
    }

    pub(in crate::analyzer) fn resolve_in_subquery(
        &mut self,
        lhs: &ast::Expr,
        query: &ast::Query,
        hint: Option<&ast::Hint>,
        negated: bool,
        in_loc: crate::Span,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let hint_list = self.resolve_hint(hint)?;
        let resolved_lhs = self.resolve_expr(lhs, scope)?;
        let (mut subquery, namelist) = self.resolve_subquery(query, scope)?;

        let [only] = &namelist[..] else {
            return Err(Error::invalid_clause(
                Some(query.span),
                format!(
                    "Subquery of type {} must have only one output column",
                    r::SubqueryType::In.label()
                ),
            ));
        };
        let column_ty = only.column.ty.clone();
        let lhs_collation = resolved_lhs.value_collation();
        let column_collation = only.column.collation.clone();
        self.prune_subquery_to_namelist(&mut subquery, &namelist);

        let (in_expr, subquery) =
            self.unify_in_operands(resolved_lhs, subquery, &namelist, &column_ty, lhs.span())?;
        let mut in_collation = lhs_collation.clone();
        if let Err((incoming, accumulated)) =
            functions::merge_collation(&mut in_collation, &column_collation)
        {
            return Err(Error::type_mismatch(
                Some(query.span),
                format!(
                    "Collation conflict: \"{}\" vs. \"{}\". Collation for IN operator is \
                     different on input expr ({}) and subquery column ({})",
                    functions::scalar_collation_name(&accumulated),
                    functions::scalar_collation_name(&incoming),
                    functions::collation_debug(&lhs_collation),
                    functions::collation_debug(&column_collation),
                ),
            ));
        }

        let expr = r::Expr::SubqueryExpr(Box::new(r::SubqueryExpr {
            hint_list,
            subquery_type: r::SubqueryType::In,
            parameter_list: self.correlation_parameters(&subquery),
            in_expr: Some(Box::new(in_expr)),
            subquery: Box::new(subquery),
            ty: Type::Bool,
            in_collation,
        }));
        self.negate_if(negated, expr, in_loc)
    }

    fn resolve_subquery(
        &mut self,
        query: &ast::Query,
        scope: &Scope,
    ) -> Result<(r::Scan, SharedNames)> {
        if let Some(resolved) = self.select_projects.subqueries.take(query) {
            return Ok(resolved);
        }
        let outer_correlation = self.enter_subquery_scope(scope);
        self.match_recognize.enter_subquery();
        let mut outer_analytic = std::mem::take(&mut self.analytic);
        let mut outer_horizontal_input = self.horizontal_aggregate_input.take();
        let resolved = self.in_context(ExprContext::default(), |analyzer| {
            analyzer.resolve_query(query, EXPR_SUBQUERY_PRODUCER, QueryRole::ExpressionSubquery)
        });
        let resolved = resolved.map(|(scan, scope)| (scan, scope.columns));
        self.restore_subquery_aggregation();
        self.match_recognize.leave_subquery();
        // Swapping back, unlike assigning, adds no temporary copy to this recursive
        // frame in unoptimized builds.
        std::mem::swap(&mut self.analytic, &mut outer_analytic);
        std::mem::swap(
            &mut self.horizontal_aggregate_input,
            &mut outer_horizontal_input,
        );
        self.correlation = outer_correlation;
        if let Ok((scan, names)) = &resolved {
            self.select_projects.subqueries.record(query, scan, names);
        }
        resolved
    }

    fn enter_subquery_scope(&mut self, scope: &Scope) -> Option<Rc<CorrelationScope>> {
        let mut scope = scope.clone();
        if self.expr_context.analytic != AnalyticContext::Allowed {
            // BigQuery fails with an internal error.
            let calls = self.select_column_calls.iter();
            for (id, _) in calls.filter(|(_, calls)| calls.analytic) {
                let mut aliases = scope.select_aliases.iter();
                let Some(alias) = aliases.find(|alias| alias.column.id == *id) else {
                    continue;
                };
                let message = format!(
                    "Column {} contains an analytic function, which is computed after this subquery",
                    to_identifier_literal(&alias.name)
                );
                let error = (alias.name.to_string(), message.into());
                Rc::make_mut(&mut scope.name_errors).push(error);
            }
        }
        let entered_from = Rc::new(CorrelationScope::new(scope));
        let outer_correlation = self.correlation.replace(Rc::clone(&entered_from));
        self.enclosing_queries.push(EnclosingQuery {
            scope: entered_from,
            aggregation: self.aggregation.take(),
            post_group_by: self.expr_context.post_group_by,
        });
        outer_correlation
    }

    fn restore_subquery_aggregation(&mut self) {
        let entered = self
            .enclosing_queries
            .pop()
            .expect("the level this subquery pushed is popped by the same call");
        self.aggregation = entered.aggregation;
    }

    fn correlation_parameters(&self, subquery: &r::Scan) -> Vec<r::KeyColumnRef> {
        free_columns(subquery.as_node())
            .into_iter()
            .map(|column| r::KeyColumnRef {
                is_correlated: self.is_correlated_column(column),
                column: column.clone(),
            })
            .collect()
    }

    pub(in crate::analyzer) fn is_correlated_column(&self, column: &r::ResolvedColumn) -> bool {
        let mut scope = self.correlation.as_deref();
        while let Some(outer) = scope {
            if outer.holds(column) {
                return true;
            }
            scope = outer.correlated.as_deref();
        }
        self.enclosing_queries
            .iter()
            .filter_map(EnclosingQuery::grouping)
            .any(|aggregation| aggregation.produces(column.id))
    }

    pub(in crate::analyzer) fn enclosing_grouping_rewrite_of(
        &self,
        column: &r::ResolvedColumn,
    ) -> Option<&Aggregation> {
        self.enclosing_queries
            .iter()
            .rev()
            .find(|level| level.scope.holds(column))?
            .grouping()
    }

    fn prune_subquery_to_namelist(&mut self, scan: &mut r::Scan, namelist: &[NamedColumn]) {
        let keep: Vec<r::ResolvedColumn> = scan
            .column_list()
            .iter()
            .filter(|c| namelist.iter().any(|nc| nc.column.id == c.id))
            .cloned()
            .collect();
        if keep.len() != scan.column_list().len() {
            let input = std::mem::replace(scan, r::Scan::SingleRow);
            *scan = project_scan(input, Vec::new(), keep);
        }
        self.recorded_column_access
            .extend(scan.column_list().iter().map(|c| c.id));
    }

    fn unify_in_operands(
        &mut self,
        lhs: r::Expr,
        subquery: r::Scan,
        namelist: &[NamedColumn],
        column_ty: &Type,
        at: crate::Span,
    ) -> Result<(r::Expr, r::Scan)> {
        let lhs_ty = lhs.ty().clone();
        let comparable = types::supports_equality(&lhs_ty) && types::supports_equality(column_ty);
        if !comparable
            || (!lhs_ty.equivalent(column_ty) && !(lhs_ty.is_numeric() && column_ty.is_numeric()))
        {
            return Err(uncomparable_in_subquery(&lhs_ty, column_ty, at));
        }
        if lhs_ty == *column_ty {
            return Ok((lhs, subquery));
        }
        let Some(target) = types::common_supertype(&lhs_ty, column_ty) else {
            return Err(uncomparable_in_subquery(&lhs_ty, column_ty, at));
        };
        let lhs = add_cast_or_convert_literal(lhs, &target, self.fold_env(), None)?;
        if target == *column_ty {
            return Ok((lhs, subquery));
        }
        let old = namelist[0].column.clone();
        let _template = self.new_column_id();
        let casted = self.new_column("$in_subquery_cast", old.name.clone(), target.clone());
        self.recorded_column_access.insert(casted.id);
        let expr = add_cast_or_convert_literal(
            r::Expr::local_column_ref(old),
            &target,
            self.fold_env(),
            None,
        )?;
        let column_list = vec![casted.clone()];
        let exprs = vec![r::ComputedColumn {
            column: casted,
            expr,
        }];
        Ok((lhs, project_scan(subquery, exprs, column_list)))
    }
}

/// The columns `root` reads but does not produce, by id.
pub(crate) fn free_columns(root: Node<'_>) -> Vec<&r::ResolvedColumn> {
    let mut read = Vec::new();
    let mut produced = crate::analyzer::ColumnIdSet::default();
    let mut nodes = vec![root];
    while let Some(node) = nodes.pop() {
        node.referenced_columns(&mut read);
        match node {
            Node::Scan(scan) => produced.extend(scan.column_list().iter().map(|c| c.id)),
            Node::Expr(r::Expr::ArrayAggregate(array)) => {
                produced.insert(array.element_column.id);
            }
            Node::ComputedColumn(cc) => {
                produced.insert(cc.column.id);
            }
            Node::Expr(r::Expr::SubqueryExpr(nested)) => {
                // Its parameters are what its query reads from outside.
                nodes.extend(nested.in_expr.as_deref().map(Node::Expr));
                continue;
            }
            _ => {}
        }
        node.children(&mut nodes);
    }
    read.retain(|column| !produced.contains(column.id));
    stable_sort::sort_by_key(&mut read, |column| column.id);
    read.dedup_by_key(|column| column.id);
    read
}

fn uncomparable_in_subquery(lhs: &Type, rhs: &Type, at: crate::Span) -> Error {
    Error::no_common_supertype(
        Some(at),
        format!(
            "Cannot execute IN subquery with uncomparable types {} and {}",
            lhs.short_type_name(),
            rhs.short_type_name()
        ),
    )
}

fn array_element_type(ty: Type, span: crate::Span) -> Result<Type> {
    if ty.contains_measure() {
        return Err(Error::invalid_clause(
            Some(span),
            format!(
                "Cannot use array subquery with column of type {}",
                ty.short_type_name()
            ),
        ));
    }
    if matches!(ty, Type::Array(_)) {
        return Err(Error::feature_not_enabled(
            Some(span),
            format!(
                "Cannot use array subquery with column of type {} because nested arrays are not \
                 supported",
                ty.short_type_name()
            ),
        ));
    }
    Ok(ty)
}

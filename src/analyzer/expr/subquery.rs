use crate::analyzer::ddl::AssignedColumn;
use crate::analyzer::scope::CorrelationScope;
use crate::analyzer::types::{self, Arg, Operand, add_cast_or_convert_literal};
use crate::analyzer::{
    AnalyticContext, Analyzer, ColumnIdSet, EnclosingQuery, ExprContext, Lookup, NamedColumn,
    Scope, SharedNames, functions, project_scan,
};
use crate::ast;
use crate::error::{Error, Result};
use crate::lexer::keyword::to_identifier_literal;
use crate::resolved as r;
use crate::resolved::visit::{Node, NodeMut, Visitable as _, VisitableMut as _};
use crate::stable_sort;
use crate::types::Type;
use std::rc::Rc;
use std::sync::Arc;

const EXPR_SUBQUERY_PRODUCER: &str = "$expr_subquery";

/// What the subquery or inline graph call `node` reads from outside, and its query.
pub(crate) fn parameter_list<'n>(
    node: &'n mut NodeMut<'_>,
) -> Option<(&'n mut Vec<r::KeyColumnRef>, &'n r::Scan)> {
    match node {
        NodeMut::Expr(r::Expr::SubqueryExpr(nested)) => {
            Some((&mut nested.parameter_list, &nested.subquery))
        }
        NodeMut::Scan(r::Scan::GraphCall(call)) => Some((&mut call.parameter_list, &call.subquery)),
        _ => None,
    }
}

impl Analyzer<'_> {
    pub(crate) fn resolve_expression_subquery(
        &mut self,
        modifier: ast::SubqueryModifier,
        hint: Option<&ast::Hint>,
        query: &ast::Query,
        span: crate::Span,
        scope: &Scope,
    ) -> Result<r::Expr> {
        if let Some(message) = self.enclosing.subquery_error {
            reject!(span, "{message}");
        }
        self.reject_horizontal_aggregate_subquery(span)?;
        let hint_list = self.resolve_hint(hint)?;

        let subquery_type = match modifier {
            ast::SubqueryModifier::Scalar | ast::SubqueryModifier::Value => r::SubqueryType::Scalar,
            ast::SubqueryModifier::Exists => r::SubqueryType::Exists,
            ast::SubqueryModifier::Array => r::SubqueryType::Array,
        };
        let (mut subquery, namelist) = self.resolve_subquery(query, scope)?;
        let ty = if subquery_type == r::SubqueryType::Exists {
            Type::Bool
        } else {
            let [only] = &namelist[..] else {
                reject!(
                    span,
                    "{} subquery cannot have more than one column unless using SELECT AS STRUCT \
                     to build STRUCT values",
                    match subquery_type {
                        r::SubqueryType::Array => "ARRAY",
                        _ => "Scalar",
                    }
                );
            };
            self.prune_subquery_to_namelist(&mut subquery, &namelist);
            let ty = only.column.ty.clone();
            match subquery_type {
                r::SubqueryType::Array => Type::Array(Arc::new(array_element_type(ty, span)?)),
                _ => ty,
            }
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

    pub(crate) fn resolve_in_subquery(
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
            reject!(
                query.span,
                "Subquery of type {} must have only one output column",
                r::SubqueryType::In.label()
            );
        };
        let lhs_collation = resolved_lhs.value_collation();
        let column_collation = only.column.collation.clone();
        self.prune_subquery_to_namelist(&mut subquery, &namelist);

        let (in_expr, subquery) =
            self.unify_in_operands(resolved_lhs, subquery, &only.column, lhs.span())?;
        let mut in_collation = lhs_collation.clone();
        if let Err((incoming, accumulated)) =
            functions::merge_collation(&mut in_collation, &column_collation)
        {
            return Err(Error::type_mismatch(
                query.span,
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
        let outer_correlation = self.enter_subquery(scope);
        let resolved = self.in_context(ExprContext::default(), |analyzer| {
            analyzer.resolve_query(query, EXPR_SUBQUERY_PRODUCER)
        });
        let resolved = resolved.map(|(scan, scope)| (scan, scope.columns));
        self.leave_subquery(outer_correlation);
        resolved
    }

    fn enter_subquery(&mut self, scope: &Scope) -> Option<Rc<CorrelationScope>> {
        let mut scope = scope.clone();
        if self.expr_context.analytic != AnalyticContext::Allowed {
            // BigQuery fails with an internal error.
            for alias in Rc::clone(&scope.select_aliases).iter() {
                if !self.column_calls(&alias.column).analytic
                    || matches!(scope.select_aliases.lookup(&alias.name), Lookup::Ambiguous)
                {
                    continue;
                }
                let message = format!(
                    "Column {} contains an analytic function, which is computed after this \
                     subquery",
                    to_identifier_literal(&alias.name)
                );
                let error = (alias.name.to_string(), message.into());
                Rc::make_mut(&mut scope.name_errors).push(error);
            }
        }
        let entered_from = Rc::new(CorrelationScope::new(scope));
        self.enclosing_queries.push(EnclosingQuery {
            scope: Rc::clone(&entered_from),
            block: std::mem::take(&mut self.block),
            stage: self.expr_context.stage,
        });
        self.correlation.replace(entered_from)
    }

    fn leave_subquery(&mut self, outer_correlation: Option<Rc<CorrelationScope>>) {
        self.correlation = outer_correlation;
        let enclosing = self.enclosing_queries.pop();
        self.block = enclosing.expect("the query enter_subquery pushed").block;
    }

    pub(crate) fn correlation_parameters(&self, subquery: &r::Scan) -> Vec<r::KeyColumnRef> {
        free_columns(subquery.as_node())
            .into_iter()
            .map(|column| r::KeyColumnRef {
                is_correlated: self.is_correlated_column(column),
                column: column.clone(),
            })
            .collect()
    }

    pub(crate) fn is_correlated_column(&self, column: &r::ResolvedColumn) -> bool {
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
        self.recorded_column_access.extend(scan.column_list());
    }

    /// Converts `lhs` or the one column of `subquery` where their types differ. A literal on the
    /// left takes the type of the column if it can.
    fn unify_in_operands(
        &mut self,
        lhs: r::Expr,
        subquery: r::Scan,
        column: &r::ResolvedColumn,
        at: crate::Span,
    ) -> Result<(r::Expr, r::Scan)> {
        let (lhs_ty, column_ty) = (lhs.ty(), &column.ty);
        let is_comparable = types::supports_equality(lhs_ty)
            && types::supports_equality(column_ty)
            && (lhs_ty.equivalent(column_ty) || lhs_ty.is_numeric() && column_ty.is_numeric());
        let operands = [Arg::of(&lhs), Arg::Typed(Operand::plain(column_ty))];
        let target = is_comparable.then(|| types::unify_args(operands.into()));
        let Some(target) = target.flatten() else {
            reject!(
                at,
                "Cannot execute IN subquery with uncomparable types {} and {}",
                lhs_ty.short_type_name(),
                column_ty.short_type_name()
            );
        };
        let lhs = add_cast_or_convert_literal(lhs, &target, self.fold_env(), Some(at))?;
        if target == *column_ty {
            return Ok((lhs, subquery));
        }
        let _template = self.new_column_id();
        let assignment = AssignedColumn {
            source: column,
            ty: &target,
            collation: column.collation.clone(),
        };
        let producer = "$in_subquery_cast";
        let (subquery, _) =
            self.cast_query_output_to_assigned_types(subquery, producer, [assignment].into_iter())?;
        Ok((lhs, subquery))
    }
}

/// The columns `root` reads but does not produce, by id.
pub(crate) fn free_columns(root: Node<'_>) -> Vec<&r::ResolvedColumn> {
    let mut read = Vec::new();
    let mut produced = ColumnIdSet::default();
    let mut nodes = vec![root];
    while let Some(node) = nodes.pop() {
        node.referenced_columns(&mut read);
        match node {
            Node::Scan(scan) => produced.extend(scan.column_list()),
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

/// Puts the columns that a subquery reads from outside in the order of their ids, each once.
pub(crate) fn sort_parameters(parameters: &mut Vec<r::KeyColumnRef>) {
    stable_sort::sort_by_key(parameters, |parameter| parameter.column.id);
    parameters.dedup_by_key(|parameter| parameter.column.id);
}

/// Marks the reads of `parameters` in `subquery` as reads of an enclosing query.
pub(crate) fn mark_parameter_references_correlated(
    subquery: &mut r::Scan,
    parameters: &[r::KeyColumnRef],
) {
    let ids: ColumnIdSet = parameters
        .iter()
        .map(|parameter| &parameter.column)
        .collect();
    subquery.for_each_node_mut(|node| {
        for_each_column_reference(node, &mut |column, is_correlated| {
            *is_correlated |= ids.contains(column.id);
        });
    });
}

/// Calls `change` with the column of each key of `node`, or of the column expression that it is,
/// and whether that is correlated. No other field holds a column from outside a subquery.
pub(crate) fn for_each_column_reference(
    node: &mut NodeMut<'_>,
    change: &mut dyn FnMut(&mut r::ResolvedColumn, &mut bool),
) {
    let keys = match node {
        NodeMut::Expr(r::Expr::ColumnRef {
            column,
            is_correlated,
        }) => return change(column, is_correlated),
        NodeMut::Expr(r::Expr::SubqueryExpr(nested)) => &mut nested.parameter_list[..],
        NodeMut::Scan(r::Scan::GraphCall(call)) => &mut call.parameter_list,
        NodeMut::OrderByItem(item) => std::slice::from_mut(&mut item.column_ref),
        NodeMut::AnalyticFunctionGroup(group) => match &mut group.partition_by {
            Some(partition) => &mut partition.partition_by_list,
            None => return,
        },
        _ => return,
    };
    for key in keys {
        change(&mut key.column, &mut key.is_correlated);
    }
}

fn array_element_type(ty: Type, span: crate::Span) -> Result<Type> {
    if ty.contains_measure() {
        reject!(
            span,
            "Cannot use array subquery with column of type {}",
            ty.short_type_name()
        );
    }
    if matches!(ty, Type::Array(_)) {
        reject!(
            span,
            "Cannot use array subquery with column of type {} because nested arrays are not \
             supported",
            ty.short_type_name()
        );
    }
    Ok(ty)
}

use crate::analyzer::aggregate::{Aggregation, field_path_root};
use crate::analyzer::ddl::AssignedColumn;
use crate::analyzer::prune::referenced_column_ids;
use crate::analyzer::scope::CorrelationScope;
use crate::analyzer::types::{self, Arg, Operand, add_cast_or_convert_literal};
use crate::analyzer::{
    AnalyticContext, Analyzer, ColumnIdSet, EnclosingQuery, ExprContext, Lookup, NamedColumn,
    Scope, SharedNames, Stage, functions, project_scan,
};
use crate::ascii::AsciiCase as _;
use crate::ast;
use crate::error::{Error, Result};
use crate::hash::HashMap;
use crate::lexer::keyword::to_identifier_literal;
use crate::resolved as r;
use crate::resolved::visit::{Node, NodeMut, Visitable, VisitableMut as _};
use crate::stable_sort;
use crate::types::Type;
use std::rc::Rc;
use std::sync::Arc;

const EXPR_SUBQUERY_PRODUCER: &str = "$expr_subquery";

/// The expression subqueries that the first pass over a SELECT list or QUALIFY resolved, for the
/// second pass to reuse, and the columns of the WITH expression variables that they may read.
///
/// Resolving them again would make the work exponential in how deeply such SELECTs nest. Only one
/// that is cheap to resolve is resolved again, which gives its columns GoogleSQL's numbers, and
/// one that reads something else in the second pass: a column of the SELECT itself that is not a
/// grouping key, or no field of it that is one. Where a reused subquery reads a variable, that has
/// the column of the first pass. A subquery and the value of a variable are known by their
/// addresses: the analyzer neither builds nor copies parse nodes, so both passes resolve nodes of
/// the borrowed parse tree, where each keeps one address.
#[derive(Default)]
pub(crate) struct SelectSubqueries {
    reuse: Reuse,
    /// `None` for what the second pass must resolve again or has taken.
    queries: HashMap<usize, Option<ResolvedSubquery>>,
    variables: HashMap<usize, Option<r::ResolvedColumn>>,
}

#[derive(Default, PartialEq, Eq)]
enum Reuse {
    #[default]
    Off,
    Recording,
    Replaying,
}

pub(crate) struct ResolvedSubquery {
    span: crate::Span,
    scan: r::Scan,
    names: SharedNames,
    /// The columns of the SELECT, WITH expression variables among them, that the subquery reads.
    reads: Vec<usize>,
    /// Whether it reads the rows of the FROM clause in QUALIFY.
    reads_rows: bool,
}

impl ResolvedSubquery {
    /// Whether more than one SELECT list in the subquery may have resolved twice.
    fn is_costly(&self) -> bool {
        let scans = self.scan.descendants().filter_map(Node::as_scan);
        let mut twice = scans
            .filter(|scan| scan.aggregate_base().is_some() || matches!(scan, r::Scan::Analytic(_)));
        twice.nth(1).is_some()
    }

    /// Makes the subquery read the columns of `grouping` instead of what they replace, or returns
    /// `false` if it reads another column or field of the SELECT that is not in `variables`.
    pub(crate) fn read_grouped(
        &mut self,
        variables: &ColumnIdSet,
        grouping: &Aggregation,
        fields_read_from_an_expression: &ColumnIdSet,
    ) -> bool {
        let mut replaced = Vec::new();
        let mut with_fields = Vec::new();
        for &id in &self.reads {
            if variables.contains(id) {
                continue;
            }
            if let Some(grouped) = grouping.grouped_column(id) {
                replaced.push((id, grouped.clone()));
            } else if grouping.groups_by_field_of(id)
                && !fields_read_from_an_expression.contains(id)
            {
                with_fields.push(id);
            } else {
                return false;
            }
        }
        self.read_instead(&replaced);
        if with_fields.is_empty() {
            return true;
        }
        let fields = read_grouped_fields(&mut self.scan, grouping);
        self.reads.retain(|id| !with_fields.contains(id));
        self.reads.extend(fields.iter().map(|field| field.id));
        for_each_parameter_list(&mut self.scan, &mut |parameters, subquery| {
            let has_fields = |read: &r::KeyColumnRef| with_fields.contains(&read.column.id);
            if let Some(at) = parameters.iter().position(has_fields) {
                let is_correlated = parameters[at].is_correlated;
                parameters.retain(|read| !has_fields(read));
                // The parameters of the queries in this one still name what the fields replace.
                let mut read = ColumnIdSet::default();
                referenced_column_ids(subquery.as_node(), &mut read);
                let read = fields.iter().filter(|field| read.contains(field.id));
                parameters.extend(read.map(|field| r::KeyColumnRef {
                    column: field.clone(),
                    is_correlated,
                }));
            }
        });
        let mut read = ColumnIdSet::default();
        referenced_column_ids(self.scan.as_node(), &mut read);
        !with_fields.iter().any(|id| read.contains(*id))
    }

    /// Makes a subquery of QUALIFY read the columns that take the place of the `provisional` ones.
    pub(crate) fn read_selected(
        &mut self,
        variables: &ColumnIdSet,
        provisional: &[(usize, r::ResolvedColumn)],
    ) {
        let is_provisional = |id| provisional.iter().any(|(old, _)| *old == id);
        let mut reads = self.reads.iter();
        self.reads_rows = reads.any(|&id| !variables.contains(id) && !is_provisional(id));
        self.read_instead(provisional);
    }

    /// Makes the subquery read the second column of each pair of `replaced` instead of the first.
    fn read_instead(&mut self, replaced: &[(usize, r::ResolvedColumn)]) {
        let replacement = |id: usize| replaced.iter().find(|(old, _)| *old == id);
        let mut reads_one = false;
        for id in &mut self.reads {
            if let Some((_, column)) = replacement(*id) {
                *id = column.id;
                reads_one = true;
            }
        }
        if !reads_one {
            return;
        }
        for_each_column_reference(&mut self.scan, &mut |column, _| {
            if let Some((_, replacement)) = replacement(column.id) {
                column.clone_from(replacement);
            }
        });
        for_each_parameter_list(&mut self.scan, &mut |_, _| {});
    }
}

/// Calls `change` with what each subquery and inline graph call in `scan` reads from outside, and
/// its query, and sorts the changed list.
fn for_each_parameter_list(
    scan: &mut r::Scan,
    change: &mut dyn FnMut(&mut Vec<r::KeyColumnRef>, &r::Scan),
) {
    scan.for_each_node_mut(|node| {
        let (parameters, subquery) = match node {
            NodeMut::Expr(r::Expr::SubqueryExpr(nested)) => {
                (&mut nested.parameter_list, &nested.subquery)
            }
            NodeMut::Scan(r::Scan::GraphCall(call)) => (&mut call.parameter_list, &call.subquery),
            _ => return,
        };
        change(parameters, subquery);
        sort_parameters(parameters);
    });
}

/// Makes `scan` read the columns of `grouping` instead of the fields that they replace, and
/// returns those that it reads now.
fn read_grouped_fields(scan: &mut r::Scan, grouping: &Aggregation) -> Vec<r::ResolvedColumn> {
    let mut read: Vec<r::ResolvedColumn> = Vec::new();
    // `s.a.b` comes before the `s.a` in it, so that the longest path is replaced.
    scan.for_each_node_mut(|node| {
        if let NodeMut::Expr(expr) = node
            && let Some(key) = grouping.grouped_field(expr)
            && let Some(&r::Expr::ColumnRef { is_correlated, .. }) = field_path_root(expr)
        {
            if !read.iter().any(|field| field.id == key.id) {
                read.push(key.clone());
            }
            let column = key.clone();
            **expr = r::Expr::ColumnRef {
                column,
                is_correlated,
            };
        }
    });
    read
}

impl SelectSubqueries {
    pub(crate) fn recording() -> Self {
        Self {
            reuse: Reuse::Recording,
            ..Self::default()
        }
    }

    pub(crate) fn pause(&mut self) {
        self.reuse = Reuse::Off;
    }

    pub(crate) fn resume(&mut self) {
        self.reuse = Reuse::Recording;
    }

    /// Starts reusing the costly ones of the recorded subqueries that `keeps` returns `true` for,
    /// given the ids of the recorded variables, and the variables that they read. What the
    /// `retained` expressions of the first pass hold is not reused.
    pub(crate) fn replay<'a>(
        &mut self,
        retained: impl Iterator<Item = &'a r::Expr>,
        keeps: &mut dyn FnMut(&mut ResolvedSubquery, &ColumnIdSet) -> bool,
    ) {
        if self.queries.is_empty() {
            return;
        }
        let mut produced = ColumnIdSet::default();
        for expr in retained {
            for node in expr.descendants() {
                match node {
                    Node::Scan(scan) => {
                        produced.extend(scan.column_list());
                    }
                    Node::Expr(r::Expr::WithExpr(with)) => {
                        produced.extend(with.assignment_list.iter().map(|value| &value.column));
                    }
                    _ => {}
                }
            }
        }
        for variable in self.variables.values_mut() {
            variable.take_if(|column| produced.contains(column.id));
        }
        let variables: ColumnIdSet = self.variables.values().flatten().collect();
        for query in self.queries.values_mut() {
            query.take_if(|resolved| {
                let mut columns = resolved.scan.column_list().iter();
                columns.any(|column| produced.contains(column.id))
                    || !resolved.is_costly()
                    || !keeps(resolved, &variables)
            });
        }
        let queries = self.queries.values().flatten();
        let read: ColumnIdSet = queries.flat_map(|query| &query.reads).copied().collect();
        for variable in self.variables.values_mut() {
            variable.take_if(|column| !read.contains(column.id));
        }
        self.reuse = Reuse::Replaying;
    }

    fn take(&mut self, query: &ast::Query) -> Option<ResolvedSubquery> {
        if self.reuse != Reuse::Replaying {
            return None;
        }
        let resolved = self
            .queries
            .get_mut(&std::ptr::from_ref(query).addr())?
            .take()?;
        debug_assert_eq!(resolved.span, query.span, "one address holds one subquery");
        Some(resolved)
    }

    /// The first pass's column for the variable that `value` defines.
    pub(super) fn take_variable(&mut self, value: &ast::Expr) -> Option<r::ResolvedColumn> {
        if self.reuse != Reuse::Replaying {
            return None;
        }
        let variable = self.variables.get_mut(&std::ptr::from_ref(value).addr())?;
        variable.take()
    }

    pub(super) fn record_variable(&mut self, value: &ast::Expr, column: &r::ResolvedColumn) {
        if self.reuse == Reuse::Recording {
            let address = std::ptr::from_ref(value).addr();
            self.variables.insert(address, Some(column.clone()));
        }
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
        if let Some(resolved) = self.block.subqueries.take(query)
            && self.still_reads(&resolved, query, scope)
        {
            self.recorded_column_access.extend(resolved.reads);
            return Ok((resolved.scan, resolved.names));
        }
        let outer_correlation = self.enter_subquery(scope);
        let resolved = self.in_context(ExprContext::default(), |analyzer| {
            analyzer.resolve_query(query, EXPR_SUBQUERY_PRODUCER)
        });
        let resolved = resolved.map(|(scan, scope)| (scan, scope.columns));
        self.leave_subquery(outer_correlation);
        if let Ok((scan, names)) = &resolved
            && self.block.subqueries.reuse == Reuse::Recording
        {
            self.record_subquery(query, scan, names);
        }
        resolved
    }

    /// Whether `query` names in the second pass what `resolved` reads. That can differ in QUALIFY
    /// for the alias of an item that calls a window function, and if only QUALIFY aggregates, which
    /// its first pass has yet to find out.
    fn still_reads(&self, resolved: &ResolvedSubquery, query: &ast::Query, scope: &Scope) -> bool {
        let analytic = &self.block.analytic_columns;
        if self.expr_context.analytic != AnalyticContext::Allowed
            && resolved.reads.iter().any(|id| analytic.contains(*id))
        {
            return false;
        }
        if !self.aggregates() {
            return true;
        }
        if self.expr_context.stage != Stage::BeforeGrouping {
            return !resolved.reads_rows;
        }
        let is_alias = |name: &str| {
            let mut errors = scope.name_errors.iter();
            !matches!(scope.select_aliases.lookup(name), Lookup::NotFound)
                || errors.any(|(unreadable, _)| unreadable.eq_ignore_case(name))
        };
        let mut nodes = ast::visit::Node::Query(query).descendants();
        !nodes.any(|node| {
            matches!(node, ast::visit::Node::PathExpression(path) if is_alias(&path.names[0].name))
        })
    }

    // Out of line, as are the two after it, to keep what they hold off the recursion.
    fn record_subquery(&mut self, query: &ast::Query, scan: &r::Scan, names: &SharedNames) {
        let free = free_columns(scan.as_node());
        let own = (free.iter()).filter(|column| !self.is_correlated_column(column));
        let recorded = ResolvedSubquery {
            span: query.span,
            scan: scan.clone(),
            names: Rc::clone(names),
            reads: own.map(|column| column.id).collect(),
            reads_rows: false,
        };
        let queries = &mut self.block.subqueries.queries;
        queries.insert(std::ptr::from_ref(query).addr(), Some(recorded));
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

    pub(crate) fn enclosing_grouping_rewrite_of(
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
    for_each_column_reference(subquery, &mut |column, is_correlated| {
        *is_correlated |= ids.contains(column.id);
    });
}

/// Calls `change` with the column of each column expression and each key in `scan`, and whether it
/// is correlated. No other field holds a column from outside `scan`.
fn for_each_column_reference(
    scan: &mut r::Scan,
    change: &mut dyn FnMut(&mut r::ResolvedColumn, &mut bool),
) {
    scan.for_each_node_mut(|node| {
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
    });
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

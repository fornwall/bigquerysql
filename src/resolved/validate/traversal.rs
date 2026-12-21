use super::{IdSet, Scope, Validator, ViolationKind};
use crate::ast::MergeMatchType;
use crate::resolved::visit::{Node, Visitable};
use crate::resolved::{AggregateBase, ComputedColumn, Expr, ResolvedOption, Scan, Statement};

/// The nodes still to check and what each can refer to, last first.
struct Pending<'a>(Vec<(Node<'a>, Scope<'a>)>);

impl<'a> Pending<'a> {
    fn push<T: Visitable + 'a>(
        &mut self,
        nodes: impl IntoIterator<Item = &'a T, IntoIter: DoubleEndedIterator>,
        scope: &Scope<'a>,
    ) {
        let nodes = nodes.into_iter().rev();
        self.0
            .extend(nodes.map(|node| (node.as_node(), scope.clone())));
    }

    /// Queues hints, whose values see no columns.
    fn push_hints(&mut self, hints: &'a [ResolvedOption], scope: &Scope<'a>) {
        self.push(hints, &scope.with_params(IdSet::default()));
    }

    fn push_aggregate(
        &mut self,
        input: &'a Scan,
        base: &'a AggregateBase,
        options: &'a [ResolvedOption],
        scope: &Scope<'a>,
    ) {
        let keys = base.group_by_list.iter().map(|key| &key.column);
        let grouped = scope.with_visible(IdSet::of(keys));
        let inner = scope.with_visible(IdSet::of(input.column_list()));
        self.push(options, &inner);
        self.push(&base.grouping_call_list, &grouped);
        self.push(&base.grouping_set_list, &grouped);
        self.push(&base.aggregate_list, &inner);
        self.push(&base.group_by_list, &inner);
        self.push([input], scope);
    }
}

impl<'stmt> Validator<'stmt> {
    /// Records the columns nodes define, and the positions that take only some expressions.
    pub(super) fn collect_definitions(&mut self, stmt: &'stmt Statement) {
        for node in stmt.descendants() {
            match node {
                Node::Scan(scan) => self.collect_from_scan(scan),
                Node::TableScan(t) => self.define("TableScan", &t.column_list),
                Node::ComputedColumn(computed) => self.define("ComputedColumn", [&computed.column]),
                Node::GroupingCall(call) => self.define("GroupingCall", [&call.output_column]),
                Node::PivotColumn(pivoted) => self.define("PivotColumn", [&pivoted.column]),
                Node::ColumnDefinition(cd) => self.define("ColumnDefinition", [&cd.column]),
                Node::CreateTableStmt(c) => {
                    self.define("CreateTableStmt", &c.base.pseudo_column_list);
                }
                Node::CreateTableAsSelectStmt(c) => {
                    self.define("CreateTableAsSelectStmt", &c.base.pseudo_column_list);
                }
                Node::CreateExternalTableStmt(c) => {
                    self.define("CreateExternalTableStmt", &c.base.pseudo_column_list);
                }
                Node::WithEntry(entry) => {
                    let columns = entry.subquery.column_list();
                    let previous = self.with_entries.insert(&entry.name, columns);
                    report! { self, "WithEntry",
                        BadWithReference if previous.is_some() =>
                            "duplicate resolved WITH entry name: {}", entry.name;
                    }
                }
                Node::Expr(Expr::ArrayAggregate(array)) => {
                    self.define("ArrayAggregate", [&array.element_column]);
                    self.aggregate_calls.insert(&array.aggregate);
                }
                Node::Expr(Expr::AggregateFunctionCall(call)) => {
                    if let Some(grouping) = &call.multi_level {
                        self.allow_aggregates(&grouping.aggregate_list);
                    }
                }
                Node::AnalyticFunctionGroup(group) => {
                    let calls = group.analytic_function_list.iter();
                    self.analytic_calls
                        .extend(calls.map(|computed| &raw const computed.expr));
                }
                Node::CreateFunctionStmt(c) => {
                    self.allow_aggregates(&c.aggregate_expression_list);
                }
                Node::GraphPropertyDefinition(definition) if definition.is_measure => {
                    for expr in definition.expr.descendants().filter_map(Node::as_expr) {
                        self.measure_properties.insert(expr);
                        self.aggregate_calls.insert(expr);
                    }
                }
                // `check_node` lists every node.
                _ => {}
            }
        }
    }

    fn collect_from_scan(&mut self, scan: &'stmt Scan) {
        if let Some(base) = scan.aggregate_base() {
            self.allow_aggregates(&base.aggregate_list);
        }
        match scan {
            Scan::Table(s) => self.define("TableScan", &s.column_list),
            Scan::RelationArgument(s) => self.define("RelationArgumentScan", &s.column_list),
            Scan::Tvf(s) => self.define("TvfScan", &s.column_list),
            Scan::Array(s) => {
                let columns = s.element_column_list.iter().chain(&s.array_offset_column);
                self.define("ArrayScan", columns);
            }
            Scan::Sample(s) => self.define("SampleScan", &s.weight_column),
            Scan::Pivot(s) => {
                let calls = s.pivot_expr_list.iter().map(|pivot| &raw const pivot.expr);
                self.aggregate_calls.extend(calls);
            }
            Scan::Unpivot(s) => {
                let columns = s.value_column_list.iter().chain([&s.label_column]);
                self.define("UnpivotScan", columns);
            }
            Scan::MatchRecognize(s) => {
                self.define("MatchRecognizeScan", s.function_columns());
                for group in &s.measure_group_list {
                    self.allow_aggregates(&group.aggregate_list);
                }
            }
            Scan::SetOperation(s) => self.define("SetOperationScan", &s.column_list),
            Scan::Recursive(s) => self.define("RecursiveScan", &s.column_list),
            Scan::RecursiveRef(s) => self.define("RecursiveRefScan", &s.column_list),
            Scan::WithRef(s) => self.define("WithRefScan", &s.column_list),
            Scan::GraphNode(s) => self.define("GraphNodeScan", &s.column_list),
            Scan::GraphEdge(s) => self.define("GraphEdgeScan", &s.column_list),
            Scan::GraphPath(s) => {
                self.define("GraphPathScan", &s.path);
                if s.quantifier.is_some() {
                    let arrays = s.group_variable_list.iter().map(|variable| &variable.array);
                    self.define("GraphPathScan", arrays.chain([&s.head, &s.tail]));
                }
            }
            // `check_scan` lists every scan.
            _ => {}
        }
    }

    fn allow_aggregates(&mut self, computed: &[ComputedColumn]) {
        let calls = computed.iter().map(|computed| &raw const computed.expr);
        self.aggregate_calls.extend(calls);
    }

    /// Checks every node, giving each the scope its position has.
    pub(super) fn walk(&mut self, stmt: &'stmt Statement) {
        let mut pending = Pending(vec![(stmt.as_node(), Scope::default())]);
        let mut children = Vec::new();
        while let Some((node, scope)) = pending.0.pop() {
            #[cfg(test)]
            self.walked.push((node.kind(), node.address()));
            let inner = scope.with_visible(self.check_node(node, &scope));
            match node {
                _ if let Some(table) = node.base_table() => {
                    let snapshot = table.for_system_time_expr.as_deref();
                    pending.push(snapshot, &scope.with_params(IdSet::default()));
                    pending.push_hints(&table.hint_list, &scope);
                }
                Node::Expr(Expr::AggregateFunctionCall(call))
                    if let Some(grouping) = &call.multi_level =>
                {
                    let computed = grouping
                        .group_by_list
                        .iter()
                        .chain(&grouping.aggregate_list);
                    let grouped = scope.with_visible(IdSet::of(computed.map(|cc| &cc.column)));
                    pending.push(&call.order_by_item_list, &grouped);
                    pending.push(call.limit.as_deref(), &grouped);
                    let having = call.having_modifier.iter().map(|having| &having.expr);
                    pending.push(having, &grouped);
                    pending.push(grouping.having_expr.as_deref(), &grouped);
                    pending.push(&call.args, &grouped);
                    pending.push(&grouping.aggregate_list, &scope);
                    pending.push(&grouping.group_by_list, &scope);
                    pending.push(call.where_expr.as_deref(), &scope);
                    pending.push_hints(&grouping.hint_list, &scope);
                    pending.push_hints(&call.hint_list, &scope);
                }
                Node::Expr(Expr::ArrayAggregate(array)) => {
                    let computed = &array.pre_aggregate_computed_column_list;
                    let element = scope.with_visible(scope.visible.with([&array.element_column]));
                    let columns = computed.iter().map(|cc| &cc.column);
                    let aggregated = scope.with_visible(element.visible.with(columns));
                    pending.push([&array.aggregate], &aggregated);
                    pending.push(computed, &element);
                    pending.push([&array.array], &scope);
                }
                Node::Expr(Expr::SubqueryExpr(subquery)) => {
                    let passed = subquery
                        .parameter_list
                        .iter()
                        .map(|parameter| &parameter.column);
                    pending.push([&*subquery.subquery], &scope.with_params(IdSet::of(passed)));
                    pending.push(subquery.in_expr.as_deref(), &scope);
                    pending.push_hints(&subquery.hint_list, &scope);
                }
                Node::Expr(Expr::WithExpr(with)) => {
                    let mut scope = scope;
                    let first = pending.0.len();
                    for assignment in &with.assignment_list {
                        pending.push([assignment], &scope);
                        scope.visible.insert(assignment.column.id);
                    }
                    pending.push([&with.expr], &scope);
                    pending.0[first..].reverse();
                }
                Node::MergeStmt(merge) => {
                    let target = &merge.table_scan.column_list;
                    let source = merge.from_scan.column_list();
                    let both = scope.with_visible(IdSet::of(target.iter().chain(source)));
                    for when in merge.when_clause_list.iter().rev() {
                        let visible = match when.match_type {
                            MergeMatchType::Matched => both.clone(),
                            MergeMatchType::NotMatchedBySource => {
                                scope.with_visible(IdSet::of(target))
                            }
                            MergeMatchType::NotMatchedByTarget => {
                                scope.with_visible(IdSet::of(source))
                            }
                        };
                        pending.push([when], &visible);
                    }
                    pending.push([&merge.merge_expr], &both);
                    pending.push([&merge.from_scan], &scope);
                    pending.push([&merge.table_scan], &scope);
                    pending.push_hints(&merge.hint_list, &scope);
                }
                Node::Scan(Scan::Aggregate(s)) => {
                    pending.push_aggregate(&s.input, &s.base, &[], &scope);
                    pending.push_hints(&s.hint_list, &scope);
                }
                Node::Scan(Scan::DifferentialPrivacyAggregate(s)) => {
                    pending.push_aggregate(&s.input, &s.base, &s.option_list, &scope);
                    pending.push_hints(&s.hint_list, &scope);
                }
                Node::Scan(Scan::AggregationThresholdAggregate(s)) => {
                    pending.push_aggregate(&s.input, &s.base, &s.option_list, &scope);
                    pending.push_hints(&s.hint_list, &scope);
                }
                Node::Scan(Scan::Array(s)) => {
                    let input = s.input.as_deref().map_or_default(Scan::column_list);
                    let input = scope.with_visible(IdSet::of(input));
                    let columns = s.element_column_list.iter().chain(&s.array_offset_column);
                    let joined = scope.with_visible(input.visible.with(columns));
                    pending.push(&s.join_expr, &joined);
                    pending.push(&s.array_expr_list, &input);
                    pending.push(s.input.as_deref(), &scope);
                    pending.push_hints(&s.hint_list, &scope);
                }
                Node::Scan(Scan::Recursive(s)) => {
                    let recursive = Scope {
                        recursive_scan: Some(s),
                        ..inner.clone()
                    };
                    pending.push([&*s.recursive_term], &recursive);
                    pending.push([&*s.non_recursive_term], &inner);
                    pending.push(&s.hint_list, &inner);
                }
                Node::Scan(Scan::GraphLinear(s)) => {
                    let first = pending.0.len();
                    let mut graph_input = scope.graph_input;
                    for operator in &s.scan_list {
                        let operator_scope = Scope {
                            graph_input,
                            ..inner.clone()
                        };
                        pending.push([operator], &operator_scope);
                        graph_input = Some(operator.column_list());
                    }
                    pending.0[first..].reverse();
                }
                Node::Scan(Scan::GraphCall(s)) => {
                    let passed = s.parameter_list.iter().map(|parameter| &parameter.column);
                    pending.push([&*s.subquery], &scope.with_params(IdSet::of(passed)));
                    pending.push([&*s.input_scan], &scope);
                }
                _ => {
                    node.children(&mut children);
                    let children = children.drain(..).rev();
                    pending
                        .0
                        .extend(children.map(|child| (child, inner.clone())));
                }
            }
        }
    }
}

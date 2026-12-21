use super::{IdSet, Scope, Validator, ViolationKind};
use crate::resolved::visit::{Node, Visitable};
use crate::resolved::{
    AggregateBase, ComputedColumn, Expr, MergeMatchType, ResolvedOption, Scan, Statement,
};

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

#[cfg(test)]
mod tests {
    use crate::resolved::validate::test_support::*;
    use crate::resolved::validate::{Violation, ViolationKind, validate};
    use crate::resolved::visit::NodeMut;
    use crate::resolved::{Expr, KeyColumnRef, Scan};
    use crate::types::Type;

    #[test]
    fn an_array_expression_sees_input_but_not_its_element_or_offset() {
        for read_offset in [false, true] {
            let stmt = perturbed!(
                "SELECT a FROM t JOIN UNNEST([x]) AS a WITH OFFSET off ON a = x + off",
                NodeMut::Scan(Scan::Array(array)) => {
                    let column = if read_offset {
                        array.array_offset_column.as_ref().expect("WITH OFFSET").clone()
                    } else {
                        array.element_column_list[0].clone()
                    };
                    let Expr::FunctionCall { args, .. } = &mut array.array_expr_list[0] else {
                        panic!("the array constructor must resolve as a function call")
                    };
                    args[0] = Expr::local_column_ref(column);
                }
            );
            assert_eq!(kinds(&stmt), vec![ViolationKind::ColumnNotVisible]);
        }
    }

    #[test]
    fn an_array_join_condition_sees_input_element_and_offset_but_not_unrelated_columns() {
        let stmt = perturbed!(
            "SELECT a FROM t JOIN UNNEST([x]) AS a WITH OFFSET off ON a = x + off",
            NodeMut::Scan(Scan::Array(array)) => {
                let Some(Expr::FunctionCall { args, .. }) = &mut array.join_expr else {
                    panic!("the join condition must resolve as a function call")
                };
                args[0] = Expr::local_column_ref(fabricated(NOWHERE, Type::Int64));
            }
        );
        assert_eq!(kinds(&stmt), vec![ViolationKind::ColumnNotVisible]);
    }

    #[test]
    fn with_expr_assignments_become_visible_in_declaration_order() {
        let stmt = perturbed!(
            "SELECT WITH(a AS 1, b AS a + 1, b)",
            NodeMut::Expr(Expr::WithExpr(with_expr)) => {
                let later = with_expr.assignment_list[1].column.clone();
                with_expr.assignment_list[0].expr = Expr::local_column_ref(later);
            }
        );
        assert_eq!(
            kinds(&stmt),
            vec![ViolationKind::ColumnNotVisible],
            "an assignment is validated before its own column becomes visible; the unperturbed \
             fixture proves the later assignment and output expression read earlier ones"
        );
    }

    #[test]
    fn a_correlated_reference_is_legal_only_while_its_parameter_list_carries_it() {
        for sql in [
            "SELECT (SELECT x) FROM t",
            "SELECT (SELECT COUNT(*) OVER (PARTITION BY o.x) FROM u LIMIT 1) FROM t o",
        ] {
            let stmt = perturbed!(sql,
                NodeMut::Expr(Expr::SubqueryExpr(subquery)) => subquery.parameter_list.clear());
            assert_eq!(kinds(&stmt), vec![ViolationKind::ColumnNotVisible], "{sql}");
        }
    }

    #[test]
    fn a_correlation_bit_that_disagrees_with_where_the_column_is_produced_is_reported() {
        for (sql, mark, why) in [
            (
                "SELECT x FROM t WHERE x > 0",
                true,
                "a plain reference wearing the bit is looked for among the visible parameters",
            ),
            (
                "SELECT (SELECT x) FROM t",
                false,
                "a reference the analyzer failed to mark is looked for among the subquery's owncolumns",
            ),
        ] {
            let stmt = perturbed!(sql,
                NodeMut::Expr(Expr::ColumnRef { is_correlated, .. }) => *is_correlated = mark);
            assert_eq!(
                kinds(&stmt),
                vec![ViolationKind::ColumnNotVisible],
                "{sql}: {why}"
            );
        }
    }

    #[test]
    fn a_subquery_parameter_marked_correlated_where_the_enclosing_query_produces_it_is_reported() {
        let stmt = perturbed!(
            "SELECT (SELECT x) FROM t",
            NodeMut::Expr(Expr::SubqueryExpr(subquery)) => {
                subquery.parameter_list[0].is_correlated = true;
            }
        );
        assert_eq!(
            kinds(&stmt),
            vec![ViolationKind::ColumnNotVisible],
            "the bit says the enclosing level passed the column down rather than produced it, \
             and `t.x` here comes straight off the TableScan one level out",
        );
    }

    #[test]
    fn a_parameter_the_enclosing_scope_does_not_have_is_reported() {
        let stmt = perturbed!(
            "SELECT (SELECT x) FROM t",
            NodeMut::Expr(Expr::SubqueryExpr(subquery)) => {
                subquery.parameter_list = vec![KeyColumnRef {
                    column: fabricated(NOWHERE, Type::Int64),
                    is_correlated: false,
                }];
            }
        );
        assert_eq!(kinds(&stmt), vec![ViolationKind::ColumnNotVisible; 2]);
    }

    #[test]
    fn a_subquery_exprs_collation_must_fit_its_type() {
        let stmt = perturbed!("SELECT (SELECT COLLATE('a', 'und:ci'))",
            NodeMut::Expr(Expr::SubqueryExpr(subquery)) => subquery.ty = Type::Int64);
        assert_eq!(
            validate(&stmt),
            vec![
                Violation {
                    kind: ViolationKind::TypeMismatch,
                    node: "ComputedColumn",
                    detail: "expr has type INT64, not STRING".to_string(),
                },
                Violation {
                    kind: ViolationKind::TypeMismatch,
                    node: "Expr",
                    detail: "collation UndCi cannot annotate type INT64".to_string(),
                },
                Violation {
                    kind: ViolationKind::TypeMismatch,
                    node: "SubqueryExpr",
                    detail: "SCALAR subquery result has type INT64, not STRING".to_string(),
                },
            ],
        );
    }

    #[test]
    fn a_tvf_scan_registers_the_output_columns_it_mints() {
        let mut stmt = perturbed!("SELECT v + 1 AS w FROM one_row()",
            NodeMut::ComputedColumn(cc) => cc.column.id = NOWHERE);
        perturb(&mut stmt, |node| match node {
            NodeMut::Scan(Scan::Tvf(scan)) => {
                scan.column_list[0].id = NOWHERE;
                true
            }
            _ => false,
        });
        assert!(
            kinds(&stmt).contains(&ViolationKind::DuplicateColumnId),
            "a TvfScan's column_list is minted there, so CheckUniqueColumnId runs over it",
        );
    }

    #[test]
    fn an_unpivot_scan_registers_the_value_and_label_columns_it_mints() {
        let stmt = perturbed!(
            "SELECT * FROM t UNPIVOT (v FOR n IN (x))",
            NodeMut::Scan(Scan::Unpivot(scan)) => {
                scan.value_column_list[0].id = scan.label_column.id;
            }
        );
        assert!(
            kinds(&stmt).contains(&ViolationKind::DuplicateColumnId),
            "an UnpivotScan mints its value columns and its label column, so \
             CheckUniqueColumnId runs over both",
        );
    }

    #[test]
    fn a_recursive_reference_must_match_its_enclosing_recursive_scan() {
        let stmt = perturbed!(
            "WITH RECURSIVE r AS (SELECT 1 AS n UNION ALL SELECT n + 1 FROM r WHERE n < 3) \
             SELECT n FROM r",
            NodeMut::Scan(Scan::RecursiveRef(reference)) => {
                reference.column_list.push(fabricated(NOWHERE, Type::String));
            }
        );
        assert_eq!(
            validate(&stmt),
            vec![Violation {
                kind: ViolationKind::BadRecursiveReference,
                node: "RecursiveRefScan",
                detail: "exposes 2 column(s) where the recursive scan has 1 data column(s)"
                    .to_string(),
            }],
        );
    }

    #[test]
    fn a_parameter_list_out_of_column_id_order_is_reported() {
        let stmt = perturbed!(
            "SELECT (SELECT x + k) FROM t, u",
            NodeMut::Expr(Expr::SubqueryExpr(subquery)) => {
                assert_eq!(
                    subquery.parameter_list.len(),
                    2,
                    "the fixture must correlate on two columns for order to mean anything",
                );
                subquery.parameter_list.reverse();
            }
        );
        assert_eq!(kinds(&stmt), vec![ViolationKind::UnorderedParameterList]);
    }
}

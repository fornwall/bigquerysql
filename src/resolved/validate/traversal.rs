use super::{Ctx, IdSet, Named, Validator, ViolationKind, address};
use crate::resolved::visit::{Node, Visitable};
use crate::resolved::{
    AggregateBase, AggregateCall, AggregateGrouping, AggregateHavingModifier, AggregateScan,
    AggregationThresholdAggregateScan, AnalyticFunctionGroup, ArrayScan, ComputedColumn,
    DifferentialPrivacyAggregateScan, Expr, GraphCallScan, GraphLinearScan, MergeMatchType,
    MergeStmt, PivotColumn, RecursiveScan, ResolvedOption, Scan, Statement, SubqueryExpr,
    TableScan, WithExpr,
};
use std::rc::Rc;

impl<'stmt> Validator<'stmt> {
    pub(super) fn collect_introductions(&mut self, stmt: &'stmt Statement) {
        for node in stmt.descendants() {
            self.collect_from_node(node);
        }
        self.catalog_property_positions.sort_unstable();
        self.aggregate_positions.sort_unstable();
        self.analytic_positions.sort_unstable();
    }

    fn collect_from_node(&mut self, node: Node<'stmt>) {
        match node {
            Node::Expr(Expr::ArrayAggregate(array)) => {
                self.introduce_one("ArrayAggregate", &array.element_column);
                self.aggregate_positions.push(address(&array.aggregate));
            }
            Node::Expr(Expr::AggregateFunctionCall(call)) => {
                if let Some(grouping) = &call.multi_level {
                    self.record_aggregate_positions(&grouping.aggregate_list);
                }
            }
            Node::GraphPropertyDefinition(definition) => {
                if definition.is_measure {
                    for node in definition.expr.descendants() {
                        match node.as_expr() {
                            Some(expr @ Expr::CatalogColumnRef { .. }) => {
                                self.catalog_property_positions.push(address(expr));
                            }
                            Some(expr @ Expr::AggregateFunctionCall(_)) => {
                                self.aggregate_positions.push(address(expr));
                            }
                            _ => {}
                        }
                    }
                }
            }
            Node::Scan(scan) => self.collect_from_scan(scan),
            Node::TableScan(t) => self.introduce("TableScan", &t.column_list),
            Node::ComputedColumn(cc) => self.introduce_one("ComputedColumn", &cc.column),
            Node::GroupingCall(call) => self.introduce_one("GroupingCall", &call.output_column),
            Node::PivotColumn(PivotColumn { column, .. }) => {
                self.introduce_one("PivotColumn", column);
            }
            Node::ColumnDefinition(cd) => self.introduce_one("ColumnDefinition", &cd.column),
            Node::CreateTableStmt(c) => {
                self.introduce("CreateTableStmt", &c.base.pseudo_column_list);
            }
            Node::CreateTableAsSelectStmt(c) => {
                self.introduce("CreateTableAsSelectStmt", &c.base.pseudo_column_list);
            }
            Node::CreateExternalTableStmt(c) => {
                self.introduce("CreateExternalTableStmt", &c.base.pseudo_column_list);
            }
            Node::WithEntry(entry) => {
                if self
                    .with_entries
                    .insert(&entry.name, entry.subquery.column_list())
                    .is_some()
                {
                    self.report(
                        ViolationKind::BadWithReference,
                        "WithEntry",
                        format!("duplicate resolved WITH entry name: {}", entry.name),
                    );
                }
            }
            Node::AnalyticFunctionGroup(group) => {
                self.record_analytic_positions(group);
            }
            Node::Statement(_)
            | Node::QueryStmt(_)
            | Node::InsertStmt(_)
            | Node::DeleteStmt(_)
            | Node::UpdateStmt(_)
            | Node::MergeStmt(_)
            | Node::TruncateStmt(_)
            | Node::MergeWhen(_)
            | Node::AssertRowsModified(_)
            | Node::InsertRow(_)
            | Node::DmlValue(_)
            | Node::UpdateItem(_)
            | Node::CreateModelStmt(_)
            | Node::CreateModelAliasedQuery(_)
            | Node::WithPartitionColumns(_)
            | Node::Connection(_)
            | Node::CreateViewStmt(_)
            | Node::CreateMaterializedViewStmt(_)
            | Node::CreateSnapshotTableStmt(_)
            | Node::CreateSchemaStmt(_)
            | Node::CreateEntityStmt(_)
            | Node::AlterEntityStmt(_)
            | Node::CreateIndexStmt(_)
            | Node::IndexItem(_)
            | Node::AlterIndexStmt(_)
            | Node::DropIndexStmt(_)
            | Node::ExportDataStmt(_)
            | Node::ExportModelStmt(_)
            | Node::LoadDataStmt(_)
            | Node::CreateConnectionStmt(_)
            | Node::CreateExternalSchemaStmt(_)
            | Node::UndropStmt(_)
            | Node::CreateTableFunctionStmt(_)
            | Node::CreateProcedureStmt(_)
            | Node::CreatePropertyGraphStmt(_)
            | Node::GraphElementTable(_)
            | Node::GraphNodeTableReference(_)
            | Node::GraphElementLabel(_)
            | Node::GraphPropertyDeclaration(_)
            | Node::CreateRowAccessPolicyStmt(_)
            | Node::DropStmt(_)
            | Node::DropFunctionStmt(_)
            | Node::DropTableFunctionStmt(_)
            | Node::DropMaterializedViewStmt(_)
            | Node::DropSnapshotTableStmt(_)
            | Node::DropRowAccessPolicyStmt(_)
            | Node::GrantStmt(_)
            | Node::RevokeStmt(_)
            | Node::Privilege(_)
            | Node::ObjectUnit(_)
            | Node::AlterObjectStmt(_)
            | Node::AlterTableSetOptionsStmt(_)
            | Node::AssertStmt(_)
            | Node::BeginStmt(_)
            | Node::CommitStmt(_)
            | Node::RollbackStmt(_)
            | Node::AlterAction(_)
            | Node::ColumnAnnotations(_)
            | Node::ColumnDefaultValue(_)
            | Node::PrimaryKey(_)
            | Node::ForeignKey(_)
            | Node::ResolvedOption(_)
            | Node::OutputColumn(_)
            | Node::SetOperationItem(_)
            | Node::TvfArgument(_)
            | Node::UnpivotArg(_)
            | Node::OrderByItem(_)
            | Node::MatchRecognizeVariableDefinition(_)
            | Node::MeasureGroup(_)
            | Node::MatchRecognizePatternExpr(_)
            | Node::GroupingSet(_)
            | Node::GroupingSetMultiColumn(_)
            | Node::CallStmt(_)
            | Node::CallArgument(_)
            | Node::Expr(_) => {}
            Node::CreateFunctionStmt(c) => {
                self.record_aggregate_positions(&c.aggregate_expression_list);
            }
        }
    }

    fn collect_from_scan(&mut self, scan: &'stmt Scan) {
        match scan {
            Scan::Table(t) => self.introduce("TableScan", &t.column_list),
            Scan::RelationArgument(r) => {
                self.introduce("RelationArgumentScan", &r.column_list);
            }
            Scan::Tvf(s) => self.introduce("TvfScan", &s.column_list),
            Scan::Array(a) => {
                self.introduce("ArrayScan", &a.element_column_list);
                if let Some(offset) = &a.array_offset_column {
                    self.introduce_one("ArrayScan", offset);
                }
            }
            Scan::Sample(s) => {
                if let Some(weight) = &s.weight_column {
                    self.introduce_one("SampleScan", weight);
                }
            }
            Scan::Aggregate(s) => self.record_aggregate_positions(&s.base.aggregate_list),
            Scan::DifferentialPrivacyAggregate(s) => {
                self.record_aggregate_positions(&s.base.aggregate_list);
            }
            Scan::AggregationThresholdAggregate(s) => {
                self.record_aggregate_positions(&s.base.aggregate_list);
            }
            Scan::Pivot(s) => {
                self.aggregate_positions
                    .extend(s.pivot_expr_list.iter().map(|expr| address(&expr.expr)));
            }
            Scan::Unpivot(s) => {
                self.introduce("UnpivotScan", &s.value_column_list);
                self.introduce_one("UnpivotScan", &s.label_column);
            }
            Scan::MatchRecognize(s) => {
                self.introduce_one("MatchRecognizeScan", &s.match_number_column);
                self.introduce_one("MatchRecognizeScan", &s.match_row_number_column);
                self.introduce_one("MatchRecognizeScan", &s.classifier_column);
                for group in &s.measure_group_list {
                    self.record_aggregate_positions(&group.aggregate_list);
                }
            }
            Scan::SetOperation(s) => self.introduce("SetOperationScan", &s.column_list),
            Scan::Recursive(s) => self.introduce("RecursiveScan", &s.column_list),
            Scan::RecursiveRef(s) => self.introduce("RecursiveRefScan", &s.column_list),
            Scan::WithRef(s) => self.introduce("WithRefScan", &s.column_list),
            Scan::GraphNode(s) => self.introduce("GraphNodeScan", &s.column_list),
            Scan::GraphEdge(s) => self.introduce("GraphEdgeScan", &s.column_list),
            Scan::GraphPath(s) => {
                if let Some(path) = &s.path {
                    self.introduce_one("GraphPathScan", path);
                }
                if s.quantifier.is_some() {
                    self.introduce_one("GraphPathScan", &s.head);
                    self.introduce_one("GraphPathScan", &s.tail);
                    for variable in &s.group_variable_list {
                        self.introduce_one("GraphPathScan", &variable.array);
                    }
                }
            }
            Scan::SingleRow
            | Scan::Filter(_)
            | Scan::Project(_)
            | Scan::Analytic(_)
            | Scan::OrderBy(_)
            | Scan::LimitOffset(_)
            | Scan::Join(_)
            | Scan::With(_)
            | Scan::GraphRef(_)
            | Scan::GraphPattern(_)
            | Scan::GraphLinear(_)
            | Scan::GraphTable(_)
            | Scan::GraphCall(_) => {}
        }
    }

    fn record_aggregate_positions(&mut self, aggregate_list: &[ComputedColumn]) {
        self.aggregate_positions
            .extend(aggregate_list.iter().map(|cc| address(&cc.expr)));
    }

    fn record_analytic_positions(&mut self, group: &AnalyticFunctionGroup) {
        self.analytic_positions.extend(
            group
                .analytic_function_list
                .iter()
                .map(|cc| address(&cc.expr)),
        );
    }

    pub(super) fn walk(&mut self, stmt: &Statement) {
        let empty = Rc::new(IdSet::default());
        let mut stack: Vec<(Node<'_>, Ctx<'_>)> = vec![(stmt.as_node(), Ctx::default())];
        let mut buf: Vec<Node<'_>> = Vec::new();
        while let Some((node, ctx)) = stack.pop() {
            #[cfg(test)]
            self.walked.push((node.kind(), node.address()));
            let visible = self.check_node(node, &ctx);
            match node {
                Node::Expr(Expr::AggregateFunctionCall(call))
                    if let Some(grouping) = &call.multi_level =>
                {
                    let AggregateCall {
                        hint_list,
                        function: _,
                        written_alias: _,
                        args,
                        collation_list: _,
                        distinct: _,
                        null_handling: _,
                        where_expr,
                        having_modifier,
                        order_by_item_list,
                        limit,
                        multi_level: _,
                        ty: _,
                        error_mode: _,
                        signature: _,
                    } = &**call;
                    let AggregateGrouping {
                        group_by_list,
                        hint_list: grouping_hint_list,
                        aggregate_list,
                        having_expr,
                    } = &**grouping;
                    let grouped = ctx.with_visible(IdSet::of(
                        group_by_list
                            .iter()
                            .chain(aggregate_list)
                            .map(|cc| cc.column.id),
                    ));
                    stack.extend(args.iter().map(|expr| (Node::Expr(expr), grouped.clone())));
                    stack.extend(
                        group_by_list
                            .iter()
                            .chain(aggregate_list)
                            .map(|cc| (Node::ComputedColumn(cc), ctx.clone())),
                    );
                    if let Some(predicate) = where_expr {
                        stack.push((Node::Expr(predicate), ctx.clone()));
                    }
                    if let Some(predicate) = having_expr {
                        stack.push((Node::Expr(predicate), grouped.clone()));
                    }
                    if let Some(having) = having_modifier {
                        let AggregateHavingModifier { kind: _, expr } = &**having;
                        stack.push((Node::Expr(expr), grouped.clone()));
                    }
                    if let Some(limit) = limit {
                        stack.push((Node::Expr(limit), grouped.clone()));
                    }
                    stack.extend(
                        order_by_item_list
                            .iter()
                            .map(|item| (Node::OrderByItem(item), grouped.clone())),
                    );
                    Self::push_hints(hint_list, &ctx, &mut stack);
                    Self::push_hints(grouping_hint_list, &ctx, &mut stack);
                }
                Node::Expr(Expr::ArrayAggregate(array)) => {
                    let crate::resolved::ArrayAggregate {
                        array,
                        element_column,
                        pre_aggregate_computed_column_list,
                        aggregate,
                    } = &**array;
                    let mut input = (*ctx.visible).clone();
                    input.insert(element_column.id);
                    let mut aggregated = input.clone();
                    for computed in pre_aggregate_computed_column_list {
                        aggregated.insert(computed.column.id);
                    }
                    stack.push((Node::Expr(aggregate), ctx.with_visible(aggregated)));
                    let input = ctx.with_visible(input);
                    stack.extend(
                        pre_aggregate_computed_column_list
                            .iter()
                            .rev()
                            .map(|cc| (Node::ComputedColumn(cc), input.clone())),
                    );
                    stack.push((Node::Expr(array), ctx.clone()));
                }
                Node::Expr(Expr::SubqueryExpr(subquery)) => {
                    self.push_subquery(subquery, &ctx, &mut stack);
                }
                Node::Expr(Expr::WithExpr(with_expr)) => {
                    Self::push_with_expr(with_expr, &ctx, &mut stack);
                }
                Node::MergeStmt(merge) => self.push_merge(merge, &ctx, &mut stack),
                Node::Scan(Scan::Table(table)) => Self::push_table(table, &ctx, &mut stack),
                Node::TableScan(table) => Self::push_table(table, &ctx, &mut stack),
                Node::Scan(Scan::Aggregate(aggregate)) => {
                    let AggregateScan {
                        hint_list,
                        input,
                        base,
                    } = &**aggregate;
                    Self::push_aggregate_parts(input, base, hint_list, &[], &ctx, &mut stack);
                }
                Node::Scan(Scan::DifferentialPrivacyAggregate(aggregate)) => {
                    let DifferentialPrivacyAggregateScan {
                        hint_list,
                        input,
                        base,
                        option_list,
                    } = &**aggregate;
                    Self::push_aggregate_parts(
                        input,
                        base,
                        hint_list,
                        option_list,
                        &ctx,
                        &mut stack,
                    );
                }
                Node::Scan(Scan::AggregationThresholdAggregate(aggregate)) => {
                    let AggregationThresholdAggregateScan {
                        hint_list,
                        input,
                        base,
                        option_list,
                    } = &**aggregate;
                    Self::push_aggregate_parts(
                        input,
                        base,
                        hint_list,
                        option_list,
                        &ctx,
                        &mut stack,
                    );
                }
                Node::Scan(Scan::GraphCall(call)) => self.push_graph_call(call, &ctx, &mut stack),
                Node::Scan(Scan::Array(array)) => Self::push_array(array, &ctx, &mut stack),
                Node::Scan(Scan::Recursive(recursive)) => {
                    let RecursiveScan {
                        hint_list,
                        op_type: _,
                        non_recursive_term,
                        recursive_term,
                        column_list: _,
                    } = &**recursive;
                    let child =
                        ctx.with_visible_shared(visible.unwrap_or_else(|| Rc::clone(&empty)));
                    let recursive_ctx = Ctx {
                        recursive_scan: Some(recursive),
                        ..child.clone()
                    };
                    stack.push((Node::SetOperationItem(recursive_term), recursive_ctx));
                    stack.push((Node::SetOperationItem(non_recursive_term), child.clone()));
                    Self::push_options(hint_list, &child, &mut stack);
                }
                Node::Scan(Scan::GraphLinear(linear)) => {
                    let GraphLinearScan {
                        scan_list,
                        column_list: _,
                    } = linear;
                    let child =
                        ctx.with_visible_shared(visible.unwrap_or_else(|| Rc::clone(&empty)));
                    for (index, scan) in scan_list.iter().enumerate().rev() {
                        let graph_input = match index {
                            0 => ctx.graph_input,
                            _ => Some(scan_list[index - 1].column_list()),
                        };
                        let input_ctx = Ctx {
                            graph_input,
                            ..child.clone()
                        };
                        stack.push((Node::Scan(scan), input_ctx));
                    }
                }
                _ => {
                    let child =
                        ctx.with_visible_shared(visible.unwrap_or_else(|| Rc::clone(&empty)));
                    buf.clear();
                    node.children(&mut buf);
                    stack.extend(buf.drain(..).rev().map(|c| (c, child.clone())));
                }
            }
        }
    }

    fn push_table<'a>(table: &'a TableScan, ctx: &Ctx<'a>, stack: &mut Vec<(Node<'a>, Ctx<'a>)>) {
        let TableScan {
            hint_list,
            table: _,
            written_path: _,
            for_system_time_expr,
            alias: _,
            column_list: _,
            column_index_list: _,
            node_source: _,
        } = table;
        if let Some(expr) = for_system_time_expr {
            stack.push((Node::Expr(expr), ctx.with_params(IdSet::default())));
        }
        Self::push_hints(hint_list, ctx, stack);
    }

    fn push_array<'a>(array: &'a ArrayScan, ctx: &Ctx<'a>, stack: &mut Vec<(Node<'a>, Ctx<'a>)>) {
        let ArrayScan {
            hint_list,
            input: input_scan,
            array_expr_list,
            element_column_list,
            array_offset_column,
            join_expr,
            is_outer: _,
            column_list: _,
        } = array;
        let mut visible =
            IdSet::from_columns(input_scan.as_deref().map_or_default(Scan::column_list));
        let input = ctx.with_visible(visible.clone());
        for column in element_column_list {
            visible.insert(column.id);
        }
        if let Some(offset) = array_offset_column {
            visible.insert(offset.id);
        }
        if let Some(join_expr) = join_expr {
            stack.push((Node::Expr(join_expr), ctx.with_visible(visible)));
        }
        stack.extend(
            array_expr_list
                .iter()
                .rev()
                .map(|expr| (Node::Expr(expr), input.clone())),
        );
        if let Some(input) = input_scan.as_deref() {
            stack.push((Node::Scan(input), ctx.clone()));
        }
        Self::push_hints(hint_list, ctx, stack);
    }

    fn push_with_expr<'a>(
        with_expr: &'a WithExpr,
        ctx: &Ctx<'a>,
        stack: &mut Vec<(Node<'a>, Ctx<'a>)>,
    ) {
        let WithExpr {
            assignment_list,
            expr,
            ty: _,
        } = with_expr;
        let mut visible = (*ctx.visible).clone();
        let mut assignments = Vec::with_capacity(assignment_list.len());
        for assignment in assignment_list {
            assignments.push((
                Node::ComputedColumn(assignment),
                ctx.with_visible(visible.clone()),
            ));
            visible.insert(assignment.column.id);
        }
        stack.push((Node::Expr(expr), ctx.with_visible(visible)));
        stack.extend(assignments.into_iter().rev());
    }

    fn push_subquery<'a>(
        &mut self,
        subquery: &'a SubqueryExpr,
        ctx: &Ctx<'a>,
        stack: &mut Vec<(Node<'a>, Ctx<'a>)>,
    ) {
        let SubqueryExpr {
            hint_list,
            subquery_type: _,
            parameter_list,
            in_expr,
            in_collation: _,
            subquery,
            ty: _,
        } = subquery;
        if parameter_list
            .windows(2)
            .any(|pair| pair[0].column.id >= pair[1].column.id)
        {
            let ids: Vec<usize> = parameter_list.iter().map(|p| p.column.id).collect();
            self.report(
                ViolationKind::UnorderedParameterList,
                "SubqueryExpr",
                format!("parameter_list is not strictly increasing by column id: {ids:?}"),
            );
        }
        for p in parameter_list {
            self.check_type("SubqueryExpr", &p.column);
            let (set, expected) = if p.is_correlated {
                (&ctx.params, "passed down as a correlated parameter")
            } else {
                (&ctx.visible, "produced")
            };
            if !set.contains(p.column.id) {
                self.report(
                    ViolationKind::ColumnNotVisible,
                    "SubqueryExpr",
                    format!(
                        "correlated parameter {} is marked is_correlated={} and so must be \
                         {expected} where the subquery sits",
                        Named(&p.column),
                        p.is_correlated,
                    ),
                );
            }
        }
        let inner = ctx.with_params(IdSet::of(parameter_list.iter().map(|p| p.column.id)));
        stack.push((Node::Scan(subquery), inner));
        if let Some(in_expr) = in_expr {
            stack.push((Node::Expr(in_expr), ctx.clone()));
        }
        Self::push_hints(hint_list, ctx, stack);
    }

    fn push_graph_call<'a>(
        &mut self,
        call: &'a GraphCallScan,
        ctx: &Ctx<'a>,
        stack: &mut Vec<(Node<'a>, Ctx<'a>)>,
    ) {
        let GraphCallScan {
            optional: _,
            subquery,
            input_scan,
            parameter_list,
            column_list: _,
        } = call;
        for parameter in parameter_list {
            if parameter.is_correlated
                && !ctx.visible.contains(parameter.column.id)
                && !ctx.params.contains(parameter.column.id)
            {
                self.report(
                    ViolationKind::ColumnNotVisible,
                    "CorrelatedParameter",
                    format!(
                        "correlated parameter {} is not in the enclosing scope",
                        Named(&parameter.column),
                    ),
                );
            }
        }
        let inner = ctx.with_params(IdSet::of(
            parameter_list.iter().map(|parameter| parameter.column.id),
        ));
        stack.push((Node::Scan(subquery), inner));
        stack.push((Node::Scan(input_scan), ctx.clone()));
    }

    fn push_aggregate_parts<'a>(
        input_scan: &'a Scan,
        base: &'a AggregateBase,
        hint_list: &'a [ResolvedOption],
        option_list: &'a [ResolvedOption],
        ctx: &Ctx<'a>,
        stack: &mut Vec<(Node<'a>, Ctx<'a>)>,
    ) {
        let AggregateBase {
            group_by_list,
            aggregate_list,
            grouping_set_list,
            grouping_call_list,
            column_list: _,
        } = base;
        let input = ctx.with_visible(IdSet::from_columns(input_scan.column_list()));
        let grouped = ctx.with_visible(IdSet::of(group_by_list.iter().map(|cc| cc.column.id)));
        Self::push_options(option_list, &input, stack);
        stack.extend(
            grouping_call_list
                .iter()
                .rev()
                .map(|call| (Node::GroupingCall(call), grouped.clone())),
        );
        stack.extend(
            grouping_set_list
                .iter()
                .rev()
                .map(|set| (Node::GroupingSet(set), grouped.clone())),
        );
        stack.extend(
            aggregate_list
                .iter()
                .rev()
                .map(|cc| (Node::ComputedColumn(cc), input.clone())),
        );
        stack.extend(
            group_by_list
                .iter()
                .rev()
                .map(|cc| (Node::ComputedColumn(cc), input.clone())),
        );
        stack.push((Node::Scan(input_scan), ctx.clone()));
        Self::push_hints(hint_list, ctx, stack);
    }

    fn push_merge<'a>(
        &mut self,
        merge: &'a MergeStmt,
        ctx: &Ctx<'a>,
        stack: &mut Vec<(Node<'a>, Ctx<'a>)>,
    ) {
        let MergeStmt {
            hint_list,
            table_scan,
            column_access_list: _,
            from_scan,
            merge_expr,
            when_clause_list,
        } = merge;
        let target = Rc::new(IdSet::from_columns(&table_scan.column_list));
        let source = Rc::new(IdSet::from_columns(from_scan.column_list()));
        let all = Rc::new(IdSet::union_of(
            &table_scan.column_list,
            from_scan.column_list(),
        ));
        let merged = ctx.with_visible_shared(Rc::clone(&all));
        for when in when_clause_list.iter().rev() {
            let visible = match when.match_type {
                MergeMatchType::Matched => Rc::clone(&all),
                MergeMatchType::NotMatchedBySource => Rc::clone(&target),
                MergeMatchType::NotMatchedByTarget => Rc::clone(&source),
            };
            stack.push((Node::MergeWhen(when), ctx.with_visible_shared(visible)));
        }
        stack.push((Node::Expr(merge_expr), merged));
        stack.push((Node::Scan(from_scan), ctx.clone()));
        stack.push((Node::TableScan(table_scan), ctx.clone()));
        Self::push_hints(hint_list, ctx, stack);
    }

    fn push_options<'a>(
        options: &'a [ResolvedOption],
        ctx: &Ctx<'a>,
        stack: &mut Vec<(Node<'a>, Ctx<'a>)>,
    ) {
        stack.extend(
            options
                .iter()
                .rev()
                .map(|option| (Node::ResolvedOption(option), ctx.clone())),
        );
    }

    fn push_hints<'a>(
        hints: &'a [ResolvedOption],
        ctx: &Ctx<'a>,
        stack: &mut Vec<(Node<'a>, Ctx<'a>)>,
    ) {
        Self::push_options(hints, &ctx.with_params(IdSet::default()), stack);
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

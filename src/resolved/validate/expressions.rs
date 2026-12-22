use super::{ColumnName, IdSet, Scope, Validator};
use crate::ascii::AsciiCase as _;
use crate::function::FunctionKind;
use crate::resolved::visit::Visitable as _;
use crate::resolved::*;
use crate::types::Type;
use std::ptr;

impl Validator<'_> {
    pub(super) fn check_expr(&mut self, expr: &Expr, scope: &Scope) {
        self.check_collation(expr.ty(), &expr.value_collation());
        match expr {
            Expr::Parameter { .. } | Expr::SystemVariable { .. } => {}
            Expr::Literal { value, ty, .. } => report! { self,
                if !value.has_type(ty) => "value does not match type {ty}";
            },
            Expr::Constant { constant, ty } => report! { self,
                if constant.ty() != ty =>
                    "node type is {ty}, but constant {} has type {}",
                    constant.full_name(), constant.ty();
            },
            Expr::CatalogColumnRef { name, .. } => report! { self,
                if name.is_empty() || !self.measure_properties.contains(&ptr::from_ref(expr)) =>
                    "a named graph property reference belongs to a measure definition";
            },
            Expr::ArgumentRef {
                name,
                argument_kind,
                parse_location,
                ..
            } => {
                let is_aggregate = *argument_kind == ArgumentKind::Aggregate;
                report! { self,
                    if is_aggregate != parse_location.is_some() =>
                        "only an aggregate argument keeps its position, which the check for \
                         arguments outside an aggregate reports";
                    if name.is_empty() => "the reference names no argument";
                }
            }
            Expr::ColumnRef {
                column,
                is_correlated,
            } => self.check_column_ref(column, *is_correlated, scope),
            Expr::MakeStruct { fields, ty } => self.check_make_struct(fields, ty),
            Expr::GetStructField {
                expr,
                field_idx,
                ty,
                ..
            } => self.check_get_struct_field(expr.ty(), *field_idx, ty),
            Expr::GetJsonField { expr, ty, .. } => report! { self,
                if *expr.ty() != Type::Json => "input type is {}, not JSON", expr.ty();
                if *ty != Type::Json => "node type is {ty}, not JSON";
            },
            Expr::WithExpr(with) => report! { self,
                if with.assignment_list.is_empty() => "assignment_list is empty";
                if with.ty != *with.expr.ty() =>
                    "node type is {} but the output expression has {}", with.ty, with.expr.ty();
            },
            Expr::GraphGetElementProperty(property) => self.check_graph_property(property),
            Expr::ArrayAggregate(array) => self.check_array_aggregate(array),
            Expr::AggregateFunctionCall(call) => {
                self.check_hint_list(&call.hint_list);
                self.check_call(
                    FunctionKind::Aggregate,
                    &call.function,
                    &call.args,
                    &call.ty,
                    &call.signature,
                );
                report! { self,
                    if !self.aggregate_calls.contains(&ptr::from_ref(expr)) =>
                        "{} stands outside an AggregateScan's aggregate_list, where only a \
                         ColumnRef to the computed column is legal", call.function;
                }
                self.check_aggregate_call(call, scope);
            }
            Expr::AnalyticFunctionCall(call) => {
                self.check_hint_list(&call.hint_list);
                self.check_call(
                    FunctionKind::Analytic,
                    &call.function,
                    &call.args,
                    &call.ty,
                    &call.signature,
                );
                report! { self,
                    if !self.analytic_calls.contains(&ptr::from_ref(expr)) =>
                        "{} stands outside an AnalyticFunctionGroup's analytic_function_list, \
                         where only a ColumnRef to the computed column is legal", call.function;
                }
                if let Some(WindowFrame { start, end, .. }) = call.window_frame.as_deref() {
                    report! { self,
                        if start.boundary_type() == BoundaryType::UnboundedFollowing =>
                            "start_expr is UNBOUNDED FOLLOWING";
                        if end.boundary_type() == BoundaryType::UnboundedPreceding =>
                            "end_expr is UNBOUNDED PRECEDING";
                    }
                }
                if let Some(predicate) = &call.where_expr {
                    self.check_expr_type("where_expr", predicate, &Type::Bool);
                }
            }
            Expr::Cast { format, .. } => {
                if let Some(CastFormat { format, time_zone }) = format.as_deref() {
                    self.check_expr_type("FORMAT", format, &Type::String);
                    if let Some(time_zone) = time_zone {
                        self.check_expr_type("AT TIME ZONE", time_zone, &Type::String);
                    }
                }
            }
            Expr::FunctionCall {
                hint_list,
                signature,
                function,
                args,
                ty,
                ..
            } => {
                self.check_hint_list(hint_list);
                self.check_call(FunctionKind::Scalar, function, args, ty, signature);
            }
            Expr::SubqueryExpr(subquery) => {
                self.check_hint_list(&subquery.hint_list);
                self.check_subquery_expr(subquery, scope);
            }
        }
    }

    fn check_array_aggregate(&mut self, array: &ArrayAggregate) {
        let element = &array.element_column;
        let call = array.aggregate.as_aggregate_call();
        let is_plain =
            |call: &AggregateCall| call.where_expr.is_none() && call.multi_level.is_none();
        self.check_type(element);
        report! { self,
            if array.array.ty().array_element() != Some(&element.ty) =>
                "element_column must have the input array's element type";
            if call.is_none() => "aggregate must be an AggregateFunctionCall";
            if call.is_some_and(|call| !is_plain(call)) =>
                "horizontal aggregates cannot filter rows or group multiple levels";
            if element.collation != array.array.value_collation().child(0) =>
                "element_column must have the input array's element collation";
        }
    }

    fn check_aggregate_call(&mut self, call: &AggregateCall, scope: &Scope) {
        let visible = if let Some(grouping) = &call.multi_level {
            report! { self,
                if grouping.group_by_list.is_empty() || call.having_modifier.is_some() =>
                    "multi-level aggregate fields require grouping keys and exclude HAVING MAX/MIN";
            }
            if let Some(predicate) = &grouping.having_expr {
                self.check_expr_type("having_expr", predicate, &Type::Bool);
            }
            self.check_hint_list(&grouping.hint_list);
            for computed in &grouping.aggregate_list {
                report! { self,
                    if computed.expr.as_aggregate_call().is_none() =>
                        "aggregate_list entry is not an AggregateFunctionCall";
                }
            }
            let computed = grouping
                .group_by_list
                .iter()
                .chain(&grouping.aggregate_list);
            IdSet::of(computed.map(|computed| &computed.column))
        } else {
            scope.visible.clone()
        };
        for item in &call.order_by_item_list {
            self.check_order_by_item(item);
            let KeyColumnRef {
                column,
                is_correlated,
            } = &item.column_ref;
            report! { self,
                if *is_correlated =>
                    "aggregate sort key {} is correlated, but an aggregate ORDER BY computes an \
                     outer key into a local column", ColumnName(column);
                if !is_correlated && !visible.contains(column.id) =>
                    "aggregate sort key {} is not visible at the aggregate call", ColumnName(column);
            }
        }
        if let Some(limit) = &call.limit {
            self.check_expr_type("limit", limit, &Type::Int64);
        }
        if let Some(predicate) = &call.where_expr {
            self.check_expr_type("where_expr", predicate, &Type::Bool);
        }
    }

    fn check_make_struct(&mut self, fields: &[Expr], ty: &Type) {
        let Type::Struct(declared) = ty else {
            report! { self, "type is {ty}, not a STRUCT" }
            return;
        };
        check_len! { self, "fields": fields, "struct type fields": declared }
        for (index, (field, expr)) in declared.iter().zip(fields).enumerate() {
            report! { self,
                if field.ty != *expr.ty() =>
                    "field {index} has type {} but its expression has {}", field.ty, expr.ty();
            }
        }
    }

    fn check_get_struct_field(&mut self, input: &Type, index: usize, ty: &Type) {
        let Type::Struct(fields) = input else {
            report! { self, "input type is {input}, not a STRUCT" }
            return;
        };
        match fields.get(index) {
            Some(field) => report! { self,
                if field.ty != *ty =>
                    "field {index} has type {} but the node reports {ty}", field.ty;
            },
            None => report! { self,
                "field_idx {index} is out of range for a {}-field STRUCT", fields.len();
            },
        }
    }

    pub(super) fn check_column_ref(
        &mut self,
        column: &ResolvedColumn,
        is_correlated: bool,
        scope: &Scope,
    ) {
        self.check_type(column);
        let (columns, expected) = if is_correlated {
            (&scope.params, "passed down as a correlated parameter")
        } else {
            (&scope.visible, "produced below")
        };
        report! { self,
            if !columns.contains(column.id) =>
                "{} is marked is_correlated={is_correlated} and so must be {expected}",
                ColumnName(column);
        }
    }

    pub(super) fn check_analytic_group(&mut self, group: &AnalyticFunctionGroup, scope: &Scope) {
        if let Some(partitioning) = &group.partition_by {
            let keys = &partitioning.partition_by_list;
            self.check_hint_list(&partitioning.hint_list);
            for (collation, key) in partitioning.key_collations().zip(keys) {
                self.check_collation(&key.column.ty, collation);
            }
            for key in keys {
                self.check_column_ref(&key.column, key.is_correlated, scope);
            }
            report! { self, if keys.is_empty() => "partition_by_list is empty" }
        }
        if let Some(ordering) = &group.order_by {
            self.check_hint_list(&ordering.hint_list);
            for item in &ordering.order_by_item_list {
                let key = &item.column_ref;
                self.check_column_ref(&key.column, key.is_correlated, scope);
                self.check_collation(&key.column.ty, &item.collation);
            }
            report! { self,
                if ordering.order_by_item_list.is_empty() => "order_by_item_list is empty";
            }
        }
    }

    pub(super) fn check_aggregate(&mut self, base: &AggregateBase) {
        let keys = base.group_by_list.iter().map(|key| &key.column);
        for (collation, key) in base.key_collations().zip(keys.clone()) {
            self.check_collation(&key.ty, collation);
        }
        let grouped = IdSet::of(keys.clone());
        for call in &base.grouping_call_list {
            let key = &call.group_by_column;
            self.check_type(key);
            self.check_column_type("output", &call.output_column, &Type::Int64);
            report! { self,
                if !grouped.contains(key.id) =>
                    "argument {} is not produced by group_by_list", ColumnName(key);
            }
        }
        let aggregates = base.aggregate_list.iter().map(|computed| &computed.column);
        let calls = base
            .grouping_call_list
            .iter()
            .map(|call| &call.output_column);
        let exposed = grouped.with(aggregates.chain(calls));
        self.check_exposed(&base.column_list, &exposed);
        if base.grouping_set_list.is_empty() {
            return;
        }
        let mut covered = IdSet::default();
        for set in &base.grouping_set_list {
            match set {
                GroupingSet::Set(columns) => {
                    self.check_grouping_set(columns, &grouped, &mut covered);
                }
                GroupingSet::Rollup(items) | GroupingSet::Cube(items) => {
                    for GroupingSetMultiColumn { column_list, .. } in items {
                        report! { self,
                            if column_list.is_empty() => "a grouping set item has no columns";
                        }
                        self.check_grouping_set(column_list, &grouped, &mut covered);
                    }
                }
            }
        }
        for key in keys {
            report! { self,
                if !covered.contains(key.id) =>
                    "group-by column {} is not referenced by any grouping set", ColumnName(key);
            }
        }
    }

    fn check_grouping_set(&mut self, columns: &[Expr], grouped: &IdSet, covered: &mut IdSet) {
        let mut seen = IdSet::default();
        for expr in columns {
            let Expr::ColumnRef { column, .. } = expr else {
                report! { self, "column list entry is not a ColumnRef" }
                continue;
            };
            self.check_type(column);
            report! { self,
                if !grouped.contains(column.id) =>
                    "column {} is not in AggregateScan.group_by_list", ColumnName(column);
                if !seen.insert(column.id) =>
                    "column #{} occurs more than once in one grouping set", column.id;
            }
            covered.insert(column.id);
        }
    }

    pub(super) fn check_hint_list(&mut self, hints: &[ResolvedOption]) {
        for hint in hints {
            let mut nodes = hint.value.descendants();
            let reads_a_column =
                nodes.any(|node| matches!(node.as_expr(), Some(Expr::ColumnRef { .. })));
            report! { self,
                if reads_a_column =>
                    "hint {} reads a column, but a hint value is constant", hint.name;
            }
        }
    }

    pub(super) fn check_option(&mut self, option: &ResolvedOption) {
        let is_compound = option.assignment_op != AssignmentOp::Assign;
        report! { self,
            if option.name.is_empty() => "empty name";
            if option.qualifier.is_some() && is_compound =>
                "qualified option {} has a compound assignment", option.name;
        }
    }

    pub(super) fn check_aggregation_threshold_options(&mut self, options: &[ResolvedOption]) {
        let mut names = Vec::new();
        for option in options {
            let name = option.name.to_lower();
            let ty = option.value.ty();
            let is_known = matches!(
                &*name,
                "threshold"
                    | "max_groups_contributed"
                    | "max_rows_contributed"
                    | "privacy_unit_column"
            );
            report! { self,
                if !is_known => "unknown option {}", option.name;
                if names.contains(&name) => "duplicate option {}", option.name;
                if is_known && name != "privacy_unit_column" && *ty != Type::Int64 =>
                    "option {} has type {ty}, not INT64", option.name;
            }
            names.push(name);
        }
        let has = |name| names.iter().any(|other| *other == name);
        report! { self,
            if has("max_groups_contributed") && has("max_rows_contributed") =>
                "max_groups_contributed and max_rows_contributed are mutually exclusive";
        }
    }
}

use super::{IdSet, Named, Scope, Validator, ViolationKind};
use crate::ascii::AsciiCase as _;
use crate::function::FunctionKind;
use crate::resolved::visit::Visitable as _;
use crate::resolved::*;
use crate::types::{ProtoField, ProtoFieldCardinality, Type};
use std::ptr;

impl Validator<'_> {
    pub(super) fn check_expr(&mut self, expr: &Expr, scope: &Scope) {
        self.check_collation("Expr", expr.ty(), &expr.value_collation());
        match expr {
            Expr::Parameter { .. } | Expr::SystemVariable { .. } => {}
            Expr::Literal { value, ty, .. } => report! { self, "Literal",
                LiteralValueMismatch if !value.has_type(ty) => "value does not match type {ty}";
            },
            Expr::Constant { constant, ty } => report! { self, "Constant",
                InconsistentColumnType if constant.ty() != ty =>
                    "node type is {ty}, but constant {} has type {}",
                    constant.full_name(), constant.ty();
            },
            Expr::CatalogColumnRef { name, .. } => report! { self, "CatalogColumnRef",
                BadGraphReference if name.is_empty()
                    || !self.measure_properties.contains(&ptr::from_ref(expr)) =>
                    "a named graph property reference belongs to a measure definition";
            },
            Expr::ArgumentRef {
                name,
                argument_kind,
                parse_location,
                ..
            } => {
                let is_aggregate = *argument_kind == ArgumentKind::Aggregate;
                report! { self, "ArgumentRef",
                    MissingParseLocation if is_aggregate != parse_location.is_some() =>
                        "only an aggregate argument keeps its position, which the check for \
                         arguments outside an aggregate reports";
                    LengthMismatch if name.is_empty() => "the reference names no argument";
                }
            }
            Expr::ColumnRef {
                column,
                is_correlated,
            } => self.check_column_ref("ColumnRef", column, *is_correlated, scope),
            Expr::MakeStruct { fields, ty } => self.check_make_struct(fields, ty),
            Expr::MakeProto { fields, ty } => self.check_make_proto(fields, ty),
            Expr::GetStructField {
                expr,
                field_idx,
                ty,
                ..
            } => self.check_get_struct_field(expr.ty(), *field_idx, ty),
            Expr::GetProtoField {
                expr,
                field,
                get_has_bit,
                ty,
            } => self.check_get_proto_field(expr.ty(), field, *get_has_bit, ty),
            Expr::GetJsonField { expr, ty, .. } => report! { self, "GetJsonField",
                InconsistentColumnType if *expr.ty() != Type::Json =>
                    "input type is {}, not JSON", expr.ty();
                InconsistentColumnType if *ty != Type::Json => "node type is {ty}, not JSON";
            },
            Expr::WithExpr(with) => report! { self, "WithExpr",
                LengthMismatch if with.assignment_list.is_empty() => "assignment_list is empty";
                InconsistentColumnType if with.ty != *with.expr.ty() =>
                    "node type is {} but the output expression has {}", with.ty, with.expr.ty();
            },
            Expr::GraphGetElementProperty(property) => self.check_graph_property(property),
            Expr::ArrayAggregate(array) => self.check_array_aggregate(array),
            Expr::AggregateFunctionCall(call) => {
                self.check_hint_list("FunctionCall", &call.hint_list);
                self.check_call(
                    "AggregateFunctionCall",
                    FunctionKind::Aggregate,
                    &call.function,
                    &call.args,
                    &call.ty,
                    &call.signature,
                );
                report! { self, "AggregateFunctionCall",
                    MisplacedAggregate if !self.aggregate_calls.contains(&ptr::from_ref(expr)) =>
                        "{} stands outside an AggregateScan's aggregate_list, where only a \
                         ColumnRef to the computed column is legal", call.function;
                }
                self.check_aggregate_call(call, scope);
            }
            Expr::AnalyticFunctionCall(call) => {
                const NODE: &str = "AnalyticFunctionCall";
                self.check_hint_list("FunctionCall", &call.hint_list);
                self.check_call(
                    NODE,
                    FunctionKind::Analytic,
                    &call.function,
                    &call.args,
                    &call.ty,
                    &call.signature,
                );
                report! { self, NODE,
                    MisplacedAnalytic if !self.analytic_calls.contains(&ptr::from_ref(expr)) =>
                        "{} stands outside an AnalyticFunctionGroup's analytic_function_list, \
                         where only a ColumnRef to the computed column is legal", call.function;
                }
                if let Some(WindowFrame { start, end, .. }) = call.window_frame.as_deref() {
                    report! { self, "WindowFrame",
                        BadWindowFrame if start.boundary_type() == BoundaryType::UnboundedFollowing =>
                            "start_expr is UNBOUNDED FOLLOWING";
                        BadWindowFrame if end.boundary_type() == BoundaryType::UnboundedPreceding =>
                            "end_expr is UNBOUNDED PRECEDING";
                    }
                }
                if let Some(predicate) = &call.where_expr {
                    self.check_expr_type(NODE, "where_expr", predicate, &Type::Bool);
                }
            }
            Expr::Cast { format, .. } => {
                if let Some(CastFormat { format, time_zone }) = format.as_deref() {
                    self.check_expr_type("Cast", "FORMAT", format, &Type::String);
                    if let Some(time_zone) = time_zone {
                        self.check_expr_type("Cast", "AT TIME ZONE", time_zone, &Type::String);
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
                self.check_hint_list("FunctionCall", hint_list);
                self.check_call(
                    "FunctionCall",
                    FunctionKind::Scalar,
                    function,
                    args,
                    ty,
                    signature,
                );
            }
            Expr::SubqueryExpr(subquery) => {
                self.check_hint_list("SubqueryExpr", &subquery.hint_list);
                self.check_subquery_expr(subquery, scope);
            }
        }
    }

    fn check_array_aggregate(&mut self, array: &ArrayAggregate) {
        let element = &array.element_column;
        let call = array.aggregate.as_aggregate_call();
        let is_plain =
            |call: &AggregateCall| call.where_expr.is_none() && call.multi_level.is_none();
        self.check_type("ArrayAggregate", element);
        report! { self, "ArrayAggregate",
            InconsistentColumnType if array.array.ty().array_element() != Some(&element.ty) =>
                "element_column must have the input array's element type";
            MisplacedAggregate if call.is_none() => "aggregate must be an AggregateFunctionCall";
            ContradictoryStatementModifiers if call.is_some_and(|call| !is_plain(call)) =>
                "horizontal aggregates cannot filter rows or group multiple levels";
            InconsistentColumnType if element.collation != array.array.value_collation().child(0) =>
                "element_column must have the input array's element collation";
        }
    }

    fn check_aggregate_call(&mut self, call: &AggregateCall, scope: &Scope) {
        const NODE: &str = "AggregateFunctionCall";
        let visible = if let Some(grouping) = &call.multi_level {
            report! { self, NODE,
                ContradictoryStatementModifiers if grouping.group_by_list.is_empty()
                    || call.having_modifier.is_some() =>
                    "multi-level aggregate fields require grouping keys and exclude HAVING MAX/MIN";
            }
            if let Some(predicate) = &grouping.having_expr {
                self.check_expr_type(NODE, "having_expr", predicate, &Type::Bool);
            }
            self.check_hint_list("AggregateGrouping", &grouping.hint_list);
            for computed in &grouping.aggregate_list {
                report! { self, "AggregateGrouping",
                    MisplacedAggregate if computed.expr.as_aggregate_call().is_none() =>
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
            report! { self, "OrderByItem",
                ColumnNotVisible if *is_correlated =>
                    "aggregate sort key {} is correlated, but an aggregate ORDER BY computes an \
                     outer key into a local column", Named(column);
                ColumnNotVisible if !is_correlated && !visible.contains(column.id) =>
                    "aggregate sort key {} is not visible at the aggregate call", Named(column);
            }
        }
        if let Some(limit) = &call.limit {
            self.check_expr_type(NODE, "limit", limit, &Type::Int64);
        }
        if let Some(predicate) = &call.where_expr {
            self.check_expr_type(NODE, "where_expr", predicate, &Type::Bool);
        }
    }

    fn check_make_struct(&mut self, fields: &[Expr], ty: &Type) {
        let Type::Struct(declared) = ty else {
            report! { self, "MakeStruct", LengthMismatch => "type is {ty}, not a STRUCT" }
            return;
        };
        check_len! { self, "MakeStruct", "fields": fields, "struct type fields": declared }
        for (index, (field, expr)) in declared.iter().zip(fields).enumerate() {
            report! { self, "MakeStruct",
                InconsistentColumnType if field.ty != *expr.ty() =>
                    "field {index} has type {} but its expression has {}", field.ty, expr.ty();
            }
        }
    }

    fn check_make_proto(&mut self, fields: &[MakeProtoField], ty: &Type) {
        let Type::Proto(proto) = ty else {
            report! { self, "MakeProto", LengthMismatch => "type is {ty}, not a PROTO" }
            return;
        };
        for (index, MakeProtoField { field, expr }) in fields.iter().enumerate() {
            let (name, number) = (field.name(), field.number());
            let mut earlier = fields[..index].iter();
            report! { self, "MakeProto",
                InconsistentColumnType if !proto.fields().contains(field) =>
                    "field {name} is not declared by {}", proto.descriptor_name();
                InconsistentColumnType if expr.ty() != field.ty() =>
                    "field {name} expects {} but its expression has {}", field.ty(), expr.ty();
                LengthMismatch if earlier.any(|earlier| earlier.field.number() == number) =>
                    "tag number {number} is assigned twice";
            }
        }
        for declared in proto.fields() {
            let is_required = declared.cardinality() == ProtoFieldCardinality::Required;
            let mut assigned = fields.iter().map(|assigned| assigned.field.number());
            report! { self, "MakeProto",
                LengthMismatch if is_required && !assigned.any(|n| n == declared.number()) =>
                    "required field {} is missing", declared.name();
            }
        }
    }

    fn check_get_struct_field(&mut self, input: &Type, index: usize, ty: &Type) {
        let Type::Struct(fields) = input else {
            report! { self, "GetStructField",
                LengthMismatch => "input type is {input}, not a STRUCT";
            }
            return;
        };
        match fields.get(index) {
            Some(field) => report! { self, "GetStructField",
                InconsistentColumnType if field.ty != *ty =>
                    "field {index} has type {} but the node reports {ty}", field.ty;
            },
            None => report! { self, "GetStructField",
                LengthMismatch => "field_idx {index} is out of range for a {}-field STRUCT",
                    fields.len();
            },
        }
    }

    fn check_get_proto_field(
        &mut self,
        input: &Type,
        field: &ProtoField,
        get_has_bit: bool,
        ty: &Type,
    ) {
        let Type::Proto(proto) = input else {
            report! { self, "GetProtoField",
                InconsistentColumnType => "input type is {input}, not a PROTO";
            }
            return;
        };
        let name = field.name();
        let is_repeated = field.cardinality() == ProtoFieldCardinality::Repeated;
        let expected = if get_has_bit { &Type::Bool } else { field.ty() };
        report! { self, "GetProtoField",
            InconsistentColumnType if !proto.fields().contains(field) =>
                "field {name} is not declared by {}", proto.descriptor_name();
            InconsistentColumnType if get_has_bit && is_repeated =>
                "repeated field {name} has no presence bit";
            InconsistentColumnType if ty != expected =>
                "field {name} expects {expected} but the node reports {ty}";
        }
    }

    pub(super) fn check_column_ref(
        &mut self,
        node: &'static str,
        column: &ResolvedColumn,
        is_correlated: bool,
        scope: &Scope,
    ) {
        self.check_type(node, column);
        let (columns, expected) = if is_correlated {
            (&scope.params, "passed down as a correlated parameter")
        } else {
            (&scope.visible, "produced below")
        };
        report! { self, node,
            ColumnNotVisible if !columns.contains(column.id) =>
                "{} is marked is_correlated={is_correlated} and so must be {expected}",
                Named(column);
        }
    }

    pub(super) fn check_analytic_group(&mut self, group: &AnalyticFunctionGroup, scope: &Scope) {
        if let Some(partitioning) = &group.partition_by {
            const NODE: &str = "WindowPartitioning";
            let keys = &partitioning.partition_by_list;
            self.check_hint_list(NODE, &partitioning.hint_list);
            for (collation, key) in partitioning.key_collations().zip(keys) {
                self.check_collation(NODE, &key.column.ty, collation);
            }
            for key in keys {
                self.check_column_ref(NODE, &key.column, key.is_correlated, scope);
            }
            report! { self, NODE,
                LengthMismatch if keys.is_empty() => "partition_by_list is empty";
            }
        }
        if let Some(ordering) = &group.order_by {
            self.check_hint_list("WindowOrdering", &ordering.hint_list);
            for item in &ordering.order_by_item_list {
                let key = &item.column_ref;
                self.check_column_ref("OrderByItem", &key.column, key.is_correlated, scope);
                self.check_collation("OrderByItem", &key.column.ty, &item.collation);
            }
            report! { self, "WindowOrdering",
                LengthMismatch if ordering.order_by_item_list.is_empty() =>
                    "order_by_item_list is empty";
            }
        }
    }

    pub(super) fn check_aggregate(&mut self, node: &'static str, base: &AggregateBase) {
        let keys = base.group_by_list.iter().map(|key| &key.column);
        for (collation, key) in base.key_collations().zip(keys.clone()) {
            self.check_collation(node, &key.ty, collation);
        }
        let grouped = IdSet::of(keys.clone());
        for call in &base.grouping_call_list {
            let key = &call.group_by_column;
            self.check_type("GroupingCall", key);
            self.check_column_type("GroupingCall", "output", &call.output_column, &Type::Int64);
            report! { self, "GroupingCall",
                ColumnNotProduced if !grouped.contains(key.id) =>
                    "argument {} is not produced by group_by_list", Named(key);
            }
        }
        let aggregates = base.aggregate_list.iter().map(|computed| &computed.column);
        let calls = base
            .grouping_call_list
            .iter()
            .map(|call| &call.output_column);
        let exposed = grouped.with(aggregates.chain(calls));
        self.check_exposed(node, &base.column_list, &exposed);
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
                        report! { self, "GroupingSetMultiColumn",
                            LengthMismatch if column_list.is_empty() => "column_list is empty";
                        }
                        self.check_grouping_set(column_list, &grouped, &mut covered);
                    }
                }
            }
        }
        for key in keys {
            report! { self, node,
                ColumnNotVisible if !covered.contains(key.id) =>
                    "group-by column {} is not referenced by any grouping set", Named(key);
            }
        }
    }

    fn check_grouping_set(&mut self, columns: &[Expr], grouped: &IdSet, covered: &mut IdSet) {
        let mut seen = IdSet::default();
        for expr in columns {
            let Expr::ColumnRef { column, .. } = expr else {
                report! { self, "GroupingSet",
                    TypeMismatch => "column list entry is not a ColumnRef";
                }
                continue;
            };
            self.check_type("GroupingSet", column);
            report! { self, "GroupingSet",
                ColumnNotVisible if !grouped.contains(column.id) =>
                    "column {} is not in AggregateScan.group_by_list", Named(column);
                DuplicateColumnId if !seen.insert(column.id) =>
                    "column #{} occurs more than once in one grouping set", column.id;
            }
            covered.insert(column.id);
        }
    }

    pub(super) fn check_hint_list(&mut self, node: &'static str, hints: &[ResolvedOption]) {
        for hint in hints {
            let mut nodes = hint.value.descendants();
            let reads_a_column =
                nodes.any(|node| matches!(node.as_expr(), Some(Expr::ColumnRef { .. })));
            report! { self, node,
                InvalidOption if reads_a_column =>
                    "hint {} reads a column, but a hint value is constant", hint.name;
            }
        }
    }

    pub(super) fn check_option(&mut self, option: &ResolvedOption) {
        let operator = option.assignment_op.compound_label();
        report! { self, "ResolvedOption",
            InvalidOption if option.name.is_empty() => "empty name";
            InvalidOption if option.qualifier.is_some() && operator.is_some() =>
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
            report! { self, "AggregationThresholdAggregateScan",
                InvalidOption if !is_known => "unknown option {}", option.name;
                InvalidOption if names.contains(&name) => "duplicate option {}", option.name;
                InvalidOption if is_known && name != "privacy_unit_column" && *ty != Type::Int64 =>
                    "option {} has type {ty}, not INT64", option.name;
            }
            names.push(name);
        }
        let has = |name| names.iter().any(|other| *other == name);
        report! { self, "AggregationThresholdAggregateScan",
            InvalidOption if has("max_groups_contributed") && has("max_rows_contributed") =>
                "max_groups_contributed and max_rows_contributed are mutually exclusive";
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::resolved::validate::test_support::*;
    use crate::resolved::validate::{Violation, ViolationKind, validate};
    use crate::resolved::visit::NodeMut;
    use crate::resolved::{Expr, Scan, Value};
    use crate::types::{Collation, StructField, Type};

    #[test]
    fn literal_values_must_match_their_declared_type() {
        const NESTED: &str = "SELECT CAST(NULL AS STRUCT<a INT64, b ARRAY<STRING>>)";
        for (sql, replacement) in [
            ("SELECT CAST(NULL AS INT64)", Value::String("wrong".into())),
            (
                "SELECT CAST(NULL AS GEOGRAPHY)",
                Value::String("POINT(1 2)".into()),
            ),
            (
                "SELECT CAST(NULL AS STRING)",
                Value::Geography(crate::encoding::geography::Geography::Empty),
            ),
            (
                "SELECT CAST(NULL AS ARRAY<INT64>)",
                Value::Array(vec![Value::Null, Value::String("wrong".into())]),
            ),
            (NESTED, Value::Array(Vec::new())),
            (NESTED, Value::Struct(vec![Value::Int64(1)])),
            (
                NESTED,
                Value::Struct(vec![Value::String("wrong".into()), Value::Null]),
            ),
            (
                NESTED,
                Value::Struct(vec![Value::Null, Value::Array(vec![Value::Int64(1)])]),
            ),
        ] {
            let statement = perturbed!(sql,
                NodeMut::Expr(Expr::Literal { value, .. }) => *value = replacement.clone());
            assert_eq!(
                kinds(&statement),
                vec![ViolationKind::LiteralValueMismatch],
                "{sql}: {replacement:?}",
            );
        }
    }

    #[test]
    fn literal_values_allow_nulls_and_matching_nested_values() {
        for (sql, replacement) in [
            ("SELECT CAST(NULL AS INT64)", Value::Int64(1)),
            (
                "SELECT CAST(NULL AS GEOGRAPHY)",
                Value::Geography(crate::encoding::geography::Geography::Empty),
            ),
            (
                "SELECT CAST(NULL AS STRUCT<g ARRAY<GEOGRAPHY>>)",
                Value::Struct(vec![Value::Array(vec![
                    Value::Null,
                    Value::Geography(crate::encoding::geography::point(1.0, 2.0).unwrap()),
                ])]),
            ),
            (
                "SELECT CAST(NULL AS ARRAY<INT64>)",
                Value::Array(vec![Value::Null, Value::Int64(1)]),
            ),
            (
                "SELECT CAST(NULL AS ARRAY<INT64>)",
                Value::Array(Vec::new()),
            ),
            (
                "SELECT CAST(NULL AS STRUCT<a INT64, b ARRAY<STRING>>)",
                Value::Struct(vec![
                    Value::Null,
                    Value::Array(vec![Value::Null, Value::String("valid".into())]),
                ]),
            ),
        ] {
            let statement = perturbed!(sql,
                NodeMut::Expr(Expr::Literal { value, .. }) => *value = replacement.clone());
            assert_eq!(validate(&statement), Vec::new(), "{sql}: {replacement:?}");
        }
    }

    #[test]
    fn a_reference_to_a_column_no_scan_produces_is_reported() {
        let stmt = perturbed!("SELECT x FROM t WHERE x > 0",
            NodeMut::Expr(Expr::ColumnRef { column, .. }) => column.id = NOWHERE);
        assert!(kinds(&stmt).contains(&ViolationKind::ColumnNotVisible));
    }

    #[test]
    fn a_grouping_keys_collation_must_fit_its_type() {
        let stmt = perturbed!(
            "SELECT x FROM t GROUP BY x",
            NodeMut::Scan(Scan::Aggregate(aggregate)) => {
                aggregate.base.group_by_list[0].column.collation = Collation::UndCi;
            }
        );
        let found = validate(&stmt);
        assert!(
            found
                .iter()
                .any(|violation| violation.kind == ViolationKind::TypeMismatch
                    && violation.node == "AggregateScan"),
            "the node label is what this asserts on: `introduce_one` checks the same (type, \
             collation) pair when it mints the ComputedColumn, so a bare kind assertion stays \
             green with `check_aggregate_parts`'s loop deleted: {found:#?}"
        );
    }

    #[test]
    fn an_aggregate_scan_may_not_expose_its_inputs_columns() {
        let mut stmt = analyzed("SELECT COUNT(*) FROM t GROUP BY x");
        let leaked = perturb_take(&mut stmt, |node| match node {
            NodeMut::Scan(Scan::Table(t)) => t.column_list.first().cloned(),
            _ => None,
        });
        perturb(&mut stmt, |node| match node {
            NodeMut::Scan(Scan::Aggregate(a)) => {
                a.base.column_list.push(leaked.clone());
                true
            }
            _ => false,
        });
        assert!(kinds(&stmt).contains(&ViolationKind::ColumnNotProduced));
    }

    #[test]
    fn a_window_key_is_found_where_its_correlation_flag_says() {
        const OUTER_KEYS: &str =
            "SELECT (SELECT COUNT(*) OVER (PARTITION BY o.x ORDER BY o.x) FROM u LIMIT 1) FROM t o";
        const LOCAL_KEYS: &str = "SELECT COUNT(*) OVER (PARTITION BY label ORDER BY x) FROM t";
        for (sql, node, now) in [
            (OUTER_KEYS, "WindowPartitioning", false),
            (OUTER_KEYS, "OrderByItem", false),
            (LOCAL_KEYS, "WindowPartitioning", true),
            (LOCAL_KEYS, "OrderByItem", true),
        ] {
            let stmt = perturbed!(sql, NodeMut::AnalyticFunctionGroup(group) => {
                let key = if node == "WindowPartitioning" {
                    &mut group.partition_by.as_mut().expect("the fixture partitions")
                        .partition_by_list[0]
                } else {
                    &mut group.order_by.as_mut().expect("the fixture orders")
                        .order_by_item_list[0].column_ref
                };
                key.is_correlated = now;
            });
            let found = validate(&stmt);
            assert!(
                found.iter().any(
                    |violation| violation.kind == ViolationKind::ColumnNotVisible
                        && violation.node == node
                        && violation
                            .detail
                            .contains(&format!("is marked is_correlated={now}"))
                ),
                "`{sql}` with its {node} key marked is_correlated={now}: {found:#?}"
            );
        }
    }

    #[test]
    fn an_aggregate_sort_key_is_never_correlated() {
        let stmt = perturbed!("SELECT ARRAY_AGG(x ORDER BY x) FROM t",
            NodeMut::OrderByItem(item) => item.column_ref.is_correlated = true);
        let found = validate(&stmt);
        assert!(
            found.iter().any(|violation| {
                violation.kind == ViolationKind::ColumnNotVisible
                && violation.node == "OrderByItem"
                && violation.detail.ends_with(
                    "is correlated, but an aggregate ORDER BY computes an outer key into a local \
                     column"
                )
            }),
            "{found:#?}"
        );
    }

    #[test]
    fn a_local_aggregate_sort_key_must_be_visible_even_when_it_names_a_parameter() {
        let mut stmt = analyzed("SELECT (SELECT ARRAY_AGG(o.x ORDER BY k) FROM u) FROM t o");
        let parameter = perturb_take(&mut stmt, |node| match node {
            NodeMut::Expr(Expr::SubqueryExpr(subquery)) => {
                subquery.parameter_list.first().map(|p| p.column.clone())
            }
            _ => None,
        });
        perturb(&mut stmt, |node| match node {
            NodeMut::OrderByItem(item) => {
                item.column_ref.column = parameter.clone();
                true
            }
            _ => false,
        });
        let found = validate(&stmt);
        assert!(
            found.iter().any(
                |violation| violation.kind == ViolationKind::ColumnNotVisible
                    && violation.node == "OrderByItem"
                    && violation
                        .detail
                        .ends_with("is not visible at the aggregate call")
            ),
            "{found:#?}"
        );
    }

    #[test]
    fn a_constant_whose_node_type_left_its_constant_behind_is_reported() {
        let stmt = perturbed!("SELECT c",
            NodeMut::Expr(Expr::Constant { ty, .. }) => *ty = Type::String);
        assert!(kinds(&stmt).contains(&ViolationKind::InconsistentColumnType));
    }

    #[test]
    fn grouping_calls_must_name_a_group_by_column_and_produce_int64() {
        const SQL: &str = "SELECT x, GROUPING(x) FROM t GROUP BY ROLLUP(x)";
        let stmt = perturbed!(SQL,
            NodeMut::GroupingCall(call) => call.group_by_column = fabricated(NOWHERE, Type::Int64));
        assert!(kinds(&stmt).contains(&ViolationKind::ColumnNotProduced));

        let stmt = perturbed!(SQL,
            NodeMut::GroupingCall(call) => call.output_column.ty = Type::String);
        assert!(kinds(&stmt).contains(&ViolationKind::TypeMismatch));
    }

    #[test]
    fn a_hint_value_reading_a_column_is_reported() {
        for sql in [
            "SELECT LENGTH(label) @{h='v'} FROM t",
            "SELECT 1 IN @{h='v'} (SELECT 1)",
            "SELECT SUM(x) OVER (ORDER @{h='v'} BY label) FROM t",
            "CREATE VIEW v AS SELECT @{h='v'} 1 AS y",
            "CREATE VIEW v AS SELECT x FROM t @{h='v'}",
            "@{h='v'} DELETE FROM t WHERE true",
        ] {
            let column = fabricated(NOWHERE, Type::Int64);
            let stmt = perturbed!(
                sql,
                NodeMut::ResolvedOption(option) if option.name == "h" => {
                    option.value = Expr::local_column_ref(column.clone());
                }
            );
            assert!(
                kinds(&stmt).contains(&ViolationKind::InvalidOption),
                "`{sql}`: a hint value is validated with no visible columns and no visible \
                 parameters at all, whichever node the hint hangs on",
            );
        }
    }

    #[test]
    fn hint_options_on_special_case_nodes_are_validated() {
        for sql in [
            "CREATE VIEW v AS SELECT x FROM t GROUP @{h=1} BY x",
            "SELECT 1 IN @{h=1} (SELECT 1)",
            "@{h=1} MERGE t USING u ON t.x = u.k WHEN MATCHED THEN DELETE",
        ] {
            let stmt = perturbed!(sql,
                NodeMut::ResolvedOption(option) if option.name == "h" => option.name.clear());
            assert_eq!(
                validate(&stmt),
                vec![Violation {
                    kind: ViolationKind::InvalidOption,
                    node: "ResolvedOption",
                    detail: "empty name".to_string(),
                }],
                "{sql}",
            );
        }
    }

    #[test]
    fn a_struct_constructor_disagreeing_with_its_type_is_reported() {
        let stmt = perturbed!("SELECT (x, label) FROM t",
            NodeMut::Expr(Expr::MakeStruct { fields, .. }) => fields.pop());
        assert!(kinds(&stmt).contains(&ViolationKind::LengthMismatch));

        let stmt = perturbed!(
            "SELECT (x, label) FROM t",
            NodeMut::Expr(Expr::MakeStruct { ty, .. }) => {
                *ty = Type::Struct(
                    vec![
                        StructField { name: None, ty: Type::String },
                        StructField { name: None, ty: Type::String },
                    ]
                    .into(),
                );
            }
        );
        assert!(
            kinds(&stmt).contains(&ViolationKind::InconsistentColumnType),
            "each struct field type is checked against its expression, not only the field \
             count: retyping a MakeStruct without casting the fields reaches \
             `smallquery-engine` as `query result Arrow type does not match logical type`, \
             which is the wrong end of the pipeline to hear about it",
        );
    }

    #[test]
    fn an_aggregate_call_outside_the_aggregate_list_is_reported() {
        let mut stmt = analyzed("SELECT COUNT(*) FROM t GROUP BY x");
        let call = perturb_take(&mut stmt, |node| match node {
            NodeMut::Scan(Scan::Aggregate(a)) => Some(a.base.aggregate_list[0].expr.clone()),
            _ => None,
        });
        assert!(
            call.as_aggregate_call().is_some(),
            "the fixture must put an aggregate call where one belongs, got {call:?}",
        );
        perturb(&mut stmt, |node| match node {
            NodeMut::Scan(Scan::Aggregate(a)) => {
                a.base.group_by_list[0].expr = call.clone();
                true
            }
            _ => false,
        });
        assert_eq!(kinds(&stmt), vec![ViolationKind::MisplacedAggregate]);
    }

    #[test]
    fn an_option_needs_a_name_and_a_qualified_one_needs_the_default_assignment_operator() {
        const SQL: &str = "ALTER TABLE t SET OPTIONS(tags += [('a','b')])";

        let stmt = perturbed!(SQL, NodeMut::ResolvedOption(option) => option.name = String::new());
        assert_eq!(
            kinds(&stmt),
            vec![ViolationKind::InvalidOption],
            "an empty option name is exempt only under the `OPTIONS (FROM <struct>)` spelling, \
             which this port has no `AssignmentOp::From` for, so the check is unconditional",
        );

        let stmt = perturbed!(SQL,
            NodeMut::ResolvedOption(option) => option.qualifier = Some("engine".to_string()));
        assert_eq!(
            kinds(&stmt),
            vec![ViolationKind::InvalidOption],
            "a qualifier is set only for hints and a hint's operator is always the default one, \
             so a node carrying both cannot come from any input. `dump_graph_hints` renders a \
             hint as `qualifier.name = value` without ever consulting `assignment_op`, which is \
             truthful only because `resolve_hint_entry` hardcodes `ast::AssignmentOp::Assign`; \
             break that and this assertion is the only thing that fails.",
        );
    }

    #[test]
    fn differential_privacy_scan_validates_option_scope_and_aggregate_position() {
        const SQL: &str = "SELECT WITH DIFFERENTIAL_PRIVACY \
                           OPTIONS(epsilon=1.0, delta=1e-5, privacy_unit_column=x) COUNT(*) \
                           FROM t";

        let stmt = perturbed!(
            SQL,
            NodeMut::ResolvedOption(option) if option.name == "privacy_unit_column" => {
                option.value = Expr::ColumnRef {
                    column: fabricated(NOWHERE, Type::Int64),
                    is_correlated: false,
                }
            }
        );
        assert!(kinds(&stmt).contains(&ViolationKind::ColumnNotVisible));

        let mut stmt = analyzed(SQL);
        let call = perturb_take(&mut stmt, |node| match node {
            NodeMut::Scan(Scan::DifferentialPrivacyAggregate(scan)) => {
                Some(scan.base.aggregate_list[0].expr.clone())
            }
            _ => None,
        });
        perturb(&mut stmt, |node| match node {
            NodeMut::ResolvedOption(option) if option.name == "epsilon" => {
                option.value = call.clone();
                true
            }
            _ => false,
        });
        assert!(kinds(&stmt).contains(&ViolationKind::MisplacedAggregate));
    }

    #[test]
    fn aggregation_threshold_scan_validates_option_scope_contract_and_aggregate_position() {
        const SQL: &str = "SELECT WITH AGGREGATION_THRESHOLD \
                           OPTIONS(threshold=1, privacy_unit_column=x) COUNT(*) FROM t";

        let stmt = perturbed!(
            SQL,
            NodeMut::ResolvedOption(option) if option.name == "privacy_unit_column" => {
                option.value = Expr::ColumnRef {
                    column: fabricated(NOWHERE, Type::Int64),
                    is_correlated: false,
                }
            }
        );
        assert!(kinds(&stmt).contains(&ViolationKind::ColumnNotVisible));

        let mut stmt = analyzed(SQL);
        let call = perturb_take(&mut stmt, |node| match node {
            NodeMut::Scan(Scan::AggregationThresholdAggregate(scan)) => {
                Some(scan.base.aggregate_list[0].expr.clone())
            }
            _ => None,
        });
        perturb(&mut stmt, |node| match node {
            NodeMut::ResolvedOption(option) if option.name == "threshold" => {
                option.value = call.clone();
                true
            }
            _ => false,
        });
        assert!(kinds(&stmt).contains(&ViolationKind::MisplacedAggregate));

        let stmt = perturbed!(
            SQL,
            NodeMut::Scan(Scan::AggregationThresholdAggregate(scan)) => {
                scan.option_list.push(scan.option_list[0].clone());
            }
        );
        assert!(kinds(&stmt).contains(&ViolationKind::InvalidOption));
    }
}

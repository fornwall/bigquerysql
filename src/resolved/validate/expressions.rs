use super::{Ctx, IdSet, Named, Validator, ViolationKind, address, aggregate_output_ids};
use crate::function::FunctionKind;
use crate::resolved::visit::Node;
use crate::resolved::{
    AggregateBase, AggregateCall, AnalyticCall, AnalyticFunctionGroup, ArgumentKind, BoundaryType,
    ComputedColumn, Expr, GroupingSet, ResolvedColumn, ResolvedOption, WindowFrame,
};
use crate::types::Type;

impl Validator<'_> {
    pub(super) fn check_expr(&mut self, expr: &Expr, ctx: &Ctx) {
        self.check_collation("Expr", expr.ty(), &expr.value_collation());
        match expr {
            Expr::CatalogColumnRef { name, .. } => {
                self.report_if(
                    name.is_empty()
                        || self
                            .catalog_property_positions
                            .binary_search(&address(expr))
                            .is_err(),
                    ViolationKind::BadGraphReference,
                    "CatalogColumnRef",
                    || "a named graph property reference belongs to a measure definition",
                );
            }
            Expr::ArgumentRef {
                name,
                ty: _,
                argument_kind,
                parse_location,
            } => {
                if (*argument_kind == ArgumentKind::Aggregate) != parse_location.is_some() {
                    self.report(
                        ViolationKind::MissingParseLocation,
                        "ArgumentRef",
                        "an aggregate argument keeps the position the deferred \
                         outside-an-aggregate check reports, and no other kind carries one",
                    );
                }
                if name.is_empty() {
                    self.report(
                        ViolationKind::LengthMismatch,
                        "ArgumentRef",
                        "the reference names the declared argument it reads, and a function \
                         declaration cannot declare an unnamed one",
                    );
                }
            }
            Expr::ColumnRef {
                column,
                is_correlated,
            } => self.check_column_ref("ColumnRef", column, *is_correlated, ctx),
            Expr::MakeStruct { fields, ty } => self.check_make_struct(fields, ty),
            Expr::MakeProto { fields, ty } => self.check_make_proto(fields, ty),
            Expr::GetStructField {
                expr: input,
                field_idx,
                ty,
                ..
            } => self.check_get_struct_field(input, *field_idx, ty),
            Expr::GetProtoField {
                expr: input,
                field,
                get_has_bit,
                ty,
            } => self.check_get_proto_field(input, field, *get_has_bit, ty),
            Expr::GetJsonField {
                expr: input, ty, ..
            } => self.check_get_json_field(input, ty),
            Expr::WithExpr(with_expr) => self.check_with_expr(with_expr),
            Expr::GraphGetElementProperty(property) => {
                self.check_graph_get_element_property(property);
            }
            Expr::ArrayAggregate(array) => {
                self.check_type("ArrayAggregate", &array.element_column);
                self.report_if(
                    array.array.ty().array_element() != Some(&array.element_column.ty),
                    ViolationKind::InconsistentColumnType,
                    "ArrayAggregate",
                    || "element_column must have the input array's element type".to_owned(),
                );
                self.report_if(
                    !matches!(array.aggregate, Expr::AggregateFunctionCall(_)),
                    ViolationKind::MisplacedAggregate,
                    "ArrayAggregate",
                    || "aggregate must be an AggregateFunctionCall".to_owned(),
                );
                self.report_if(
                    matches!(&array.aggregate, Expr::AggregateFunctionCall(call)
                        if call.where_expr.is_some() || call.multi_level.is_some()),
                    ViolationKind::ContradictoryStatementModifiers,
                    "ArrayAggregate",
                    || {
                        "horizontal aggregates cannot filter rows or group multiple levels"
                            .to_owned()
                    },
                );
                let element_collation = array.array.value_collation().child(0);
                self.report_if(
                    array.element_column.collation != element_collation,
                    ViolationKind::InconsistentColumnType,
                    "ArrayAggregate",
                    || "element_column must have the input array's element collation".to_owned(),
                );
            }
            Expr::AggregateFunctionCall(call) => {
                let AggregateCall {
                    hint_list,
                    function,
                    where_expr,
                    order_by_item_list,
                    limit,
                    multi_level,
                    having_modifier,
                    signature,
                    args,
                    ty,
                    ..
                } = &**call;
                self.check_hint_list("FunctionCall", hint_list);
                if let Some(grouping) = multi_level {
                    self.check_hint_list("AggregateGrouping", &grouping.hint_list);
                    for computed in &grouping.aggregate_list {
                        self.report_if(
                            computed.expr.as_aggregate_call().is_none(),
                            ViolationKind::MisplacedAggregate,
                            "AggregateGrouping",
                            || "aggregate_list entry is not an AggregateFunctionCall".to_owned(),
                        );
                    }
                }
                self.check_call(
                    "AggregateFunctionCall",
                    FunctionKind::Aggregate,
                    function,
                    args,
                    ty,
                    signature,
                );
                if self
                    .aggregate_positions
                    .binary_search(&address(expr))
                    .is_err()
                {
                    self.report(
                        ViolationKind::MisplacedAggregate,
                        "AggregateFunctionCall",
                        format!(
                            "{function} stands outside an AggregateScan's aggregate_list, where only \
                             a ColumnRef to the computed column is legal",
                        ),
                    );
                }
                let contradictory_multi_level = multi_level.as_ref().is_some_and(|grouping| {
                    grouping.group_by_list.is_empty() || having_modifier.is_some()
                });
                self.report_if(
                    contradictory_multi_level,
                    ViolationKind::ContradictoryStatementModifiers,
                    "AggregateFunctionCall",
                    || {
                        "multi-level aggregate fields require grouping keys and exclude HAVING \
                         MAX/MIN"
                            .to_owned()
                    },
                );
                for item in order_by_item_list {
                    let column = &item.column_ref.column;
                    self.check_type("OrderByItem", column);
                    self.check_collation("OrderByItem", &column.ty, &item.collation);
                    let visible = multi_level.as_ref().map_or_else(
                        || ctx.visible.contains(column.id),
                        |grouping| {
                            grouping
                                .group_by_list
                                .iter()
                                .chain(&grouping.aggregate_list)
                                .any(|cc| cc.column.id == column.id)
                        },
                    );
                    if item.column_ref.is_correlated {
                        self.report(
                            ViolationKind::ColumnNotVisible,
                            "OrderByItem",
                            format!(
                                "aggregate sort key {} is correlated, but an aggregate ORDER BY \
                                 computes an outer key into a local column",
                                Named(column)
                            ),
                        );
                    } else if !visible {
                        self.report(
                            ViolationKind::ColumnNotVisible,
                            "OrderByItem",
                            format!(
                                "aggregate sort key {} is not visible at the aggregate call",
                                Named(column)
                            ),
                        );
                    }
                }
                if let Some(limit) = limit {
                    self.check_expr_type("AggregateFunctionCall", "limit", limit, &Type::Int64);
                }
                if let Some(predicate) = where_expr {
                    self.check_expr_type(
                        "AggregateFunctionCall",
                        "where_expr",
                        predicate,
                        &Type::Bool,
                    );
                }
                if let Some(predicate) = multi_level
                    .as_ref()
                    .and_then(|grouping| grouping.having_expr.as_ref())
                {
                    self.check_expr_type(
                        "AggregateFunctionCall",
                        "having_expr",
                        predicate,
                        &Type::Bool,
                    );
                }
            }
            Expr::AnalyticFunctionCall(call) => {
                let AnalyticCall {
                    hint_list,
                    function,
                    where_expr,
                    window_frame,
                    signature,
                    args,
                    ty,
                    ..
                } = &**call;
                self.check_hint_list("FunctionCall", hint_list);
                self.check_call(
                    "AnalyticFunctionCall",
                    FunctionKind::Analytic,
                    function,
                    args,
                    ty,
                    signature,
                );
                if self
                    .analytic_positions
                    .binary_search(&address(expr))
                    .is_err()
                {
                    self.report(
                        ViolationKind::MisplacedAnalytic,
                        "AnalyticFunctionCall",
                        format!(
                            "{function} stands outside an AnalyticFunctionGroup's \
                             analytic_function_list, where only a ColumnRef to the computed \
                             column is legal",
                        ),
                    );
                }
                if let Some(frame) = window_frame {
                    self.check_window_frame(frame);
                }
                if let Some(predicate) = where_expr {
                    self.check_expr_type(
                        "AnalyticFunctionCall",
                        "where_expr",
                        predicate,
                        &Type::Bool,
                    );
                }
            }
            Expr::Constant { constant, ty } => {
                if constant.ty() != ty {
                    self.report(
                        ViolationKind::InconsistentColumnType,
                        "Constant",
                        format!(
                            "node type is {}, but constant {} has type {}",
                            ty.debug_string(),
                            constant.full_name(),
                            constant.ty().debug_string(),
                        ),
                    );
                }
            }
            Expr::Cast { format, .. } => {
                if let Some(format) = format {
                    self.check_expr_type("Cast", "FORMAT", &format.format, &Type::String);
                    if let Some(time_zone) = &format.time_zone {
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
                self.check_subquery_expr(subquery);
            }
            Expr::Literal { value, ty, .. } => self.report_if(
                !value.has_type(ty),
                ViolationKind::LiteralValueMismatch,
                "Literal",
                || format!("value does not match type {}", ty.debug_string()),
            ),
            Expr::Parameter { .. } | Expr::SystemVariable { .. } => {}
        }
    }

    fn check_make_struct(&mut self, fields: &[Expr], ty: &Type) {
        if let Type::Struct(declared) = ty {
            self.check_len(
                "MakeStruct",
                "fields",
                fields.len(),
                "struct type fields",
                declared.len(),
            );
            for (index, (field, expr)) in declared.iter().zip(fields).enumerate() {
                if field.ty != *expr.ty() {
                    self.report(
                        ViolationKind::InconsistentColumnType,
                        "MakeStruct",
                        format!(
                            "field {index} has type {} but its expression has {}",
                            field.ty.debug_string(),
                            expr.ty().debug_string(),
                        ),
                    );
                }
            }
        } else {
            self.report(
                ViolationKind::LengthMismatch,
                "MakeStruct",
                format!("type is {}, not a STRUCT", ty.debug_string()),
            );
        }
    }

    fn check_make_proto(&mut self, fields: &[crate::resolved::MakeProtoField], ty: &Type) {
        let Type::Proto(proto) = ty else {
            self.report(
                ViolationKind::LengthMismatch,
                "MakeProto",
                format!("type is {}, not a PROTO", ty.debug_string()),
            );
            return;
        };
        for (index, field) in fields.iter().enumerate() {
            if !proto.fields().contains(&field.field) {
                self.report(
                    ViolationKind::InconsistentColumnType,
                    "MakeProto",
                    format!(
                        "field {} is not declared by {}",
                        field.field.name(),
                        proto.descriptor_name(),
                    ),
                );
            }
            if field.expr.ty() != field.field.ty() {
                self.report(
                    ViolationKind::InconsistentColumnType,
                    "MakeProto",
                    format!(
                        "field {} expects {} but its expression has {}",
                        field.field.name(),
                        field.field.ty().debug_string(),
                        field.expr.ty().debug_string(),
                    ),
                );
            }
            if fields[..index]
                .iter()
                .any(|earlier| earlier.field.number() == field.field.number())
            {
                self.report(
                    ViolationKind::LengthMismatch,
                    "MakeProto",
                    format!("tag number {} is assigned twice", field.field.number()),
                );
            }
        }
        for required in proto
            .fields()
            .iter()
            .filter(|field| field.cardinality() == crate::types::ProtoFieldCardinality::Required)
        {
            if !fields
                .iter()
                .any(|assigned| assigned.field.number() == required.number())
            {
                self.report(
                    ViolationKind::LengthMismatch,
                    "MakeProto",
                    format!("required field {} is missing", required.name()),
                );
            }
        }
    }

    fn check_get_struct_field(&mut self, input: &Expr, field_idx: usize, ty: &Type) {
        let Type::Struct(fields) = input.ty() else {
            self.report(
                ViolationKind::LengthMismatch,
                "GetStructField",
                format!("input type is {}, not a STRUCT", input.ty().debug_string()),
            );
            return;
        };
        match fields.get(field_idx) {
            None => self.report(
                ViolationKind::LengthMismatch,
                "GetStructField",
                format!(
                    "field_idx {field_idx} is out of range for a {}-field STRUCT",
                    fields.len(),
                ),
            ),
            Some(field) if field.ty != *ty => self.report(
                ViolationKind::InconsistentColumnType,
                "GetStructField",
                format!(
                    "field {field_idx} has type {} but the node reports {}",
                    field.ty.debug_string(),
                    ty.debug_string(),
                ),
            ),
            Some(_) => {}
        }
    }

    fn check_get_proto_field(
        &mut self,
        input: &Expr,
        field: &crate::types::ProtoField,
        get_has_bit: bool,
        ty: &Type,
    ) {
        let Type::Proto(proto) = input.ty() else {
            self.report(
                ViolationKind::InconsistentColumnType,
                "GetProtoField",
                format!("input type is {}, not a PROTO", input.ty().debug_string()),
            );
            return;
        };
        if !proto.fields().contains(field) {
            self.report(
                ViolationKind::InconsistentColumnType,
                "GetProtoField",
                format!(
                    "field {} is not declared by {}",
                    field.name(),
                    proto.descriptor_name(),
                ),
            );
        }
        let expected = if get_has_bit {
            self.report_if(
                field.cardinality() == crate::types::ProtoFieldCardinality::Repeated,
                ViolationKind::InconsistentColumnType,
                "GetProtoField",
                || format!("repeated field {} has no presence bit", field.name()),
            );
            &Type::Bool
        } else {
            field.ty()
        };
        if ty != expected {
            self.report(
                ViolationKind::InconsistentColumnType,
                "GetProtoField",
                format!(
                    "field {} expects {} but the node reports {}",
                    field.name(),
                    expected.debug_string(),
                    ty.debug_string(),
                ),
            );
        }
    }

    fn check_get_json_field(&mut self, input: &Expr, ty: &Type) {
        self.report_if(
            *input.ty() != Type::Json,
            ViolationKind::InconsistentColumnType,
            "GetJsonField",
            || format!("input type is {}, not JSON", input.ty().debug_string()),
        );
        self.report_if(
            *ty != Type::Json,
            ViolationKind::InconsistentColumnType,
            "GetJsonField",
            || format!("node type is {}, not JSON", ty.debug_string()),
        );
    }

    fn check_with_expr(&mut self, with_expr: &crate::resolved::WithExpr) {
        if with_expr.assignment_list.is_empty() {
            self.report(
                ViolationKind::LengthMismatch,
                "WithExpr",
                "the grammar requires at least one `name AS value` before the output \
                 expression, so an empty assignment_list is a node no query can write",
            );
        }
        if with_expr.ty != *with_expr.expr.ty() {
            self.report(
                ViolationKind::InconsistentColumnType,
                "WithExpr",
                format!(
                    "node type is {} but the output expression has {}",
                    with_expr.ty.debug_string(),
                    with_expr.expr.ty().debug_string(),
                ),
            );
        }
    }

    fn check_column_ref(
        &mut self,
        node: &'static str,
        column: &ResolvedColumn,
        is_correlated: bool,
        ctx: &Ctx,
    ) {
        self.check_type(node, column);
        let (set, expected) = if is_correlated {
            (&ctx.params, "passed down as a correlated parameter")
        } else {
            (&ctx.visible, "produced below")
        };
        if !set.contains(column.id) {
            self.report(
                ViolationKind::ColumnNotVisible,
                node,
                format!(
                    "{} is marked is_correlated={is_correlated} and so must be {expected}",
                    Named(column),
                ),
            );
        }
    }

    pub(super) fn check_analytic_group(&mut self, group: &AnalyticFunctionGroup, ctx: &Ctx) {
        if let Some(p) = &group.partition_by {
            for (collation, key) in p.key_collations().zip(&p.partition_by_list) {
                self.check_collation("WindowPartitioning", &key.column.ty, collation);
            }
            for key in &p.partition_by_list {
                self.check_column_ref("WindowPartitioning", &key.column, key.is_correlated, ctx);
            }
        }
        if let Some(o) = &group.order_by {
            for item in &o.order_by_item_list {
                let key = &item.column_ref;
                self.check_column_ref("OrderByItem", &key.column, key.is_correlated, ctx);
                self.check_collation("OrderByItem", &key.column.ty, &item.collation);
            }
            self.report_if(
                o.order_by_item_list.is_empty(),
                ViolationKind::LengthMismatch,
                "WindowOrdering",
                || "order_by_item_list is empty",
            );
        }
        if let Some(p) = &group.partition_by
            && p.partition_by_list.is_empty()
        {
            self.report(
                ViolationKind::LengthMismatch,
                "WindowPartitioning",
                "partition_by_list is empty",
            );
        }
    }

    fn check_window_frame(&mut self, frame: &WindowFrame) {
        self.report_if(
            frame.start.boundary_type() == BoundaryType::UnboundedFollowing,
            ViolationKind::BadWindowFrame,
            "WindowFrame",
            || "start_expr is UNBOUNDED FOLLOWING",
        );
        self.report_if(
            frame.end.boundary_type() == BoundaryType::UnboundedPreceding,
            ViolationKind::BadWindowFrame,
            "WindowFrame",
            || "end_expr is UNBOUNDED PRECEDING",
        );
    }

    pub(super) fn check_aggregate_parts(&mut self, node: &'static str, base: &AggregateBase) {
        for (collation, key) in base.key_collations().zip(&base.group_by_list) {
            self.check_collation(node, &key.column.ty, collation);
        }
        let grouped = IdSet::of(base.group_by_list.iter().map(|cc| cc.column.id));
        for call in &base.grouping_call_list {
            self.check_type("GroupingCall", &call.group_by_column);
            self.check_type("GroupingCall", &call.output_column);
            if !grouped.contains(call.group_by_column.id) {
                self.report(
                    ViolationKind::ColumnNotProduced,
                    "GroupingCall",
                    format!(
                        "argument {} is not produced by group_by_list",
                        Named(&call.group_by_column),
                    ),
                );
            }
            if call.output_column.ty != Type::Int64 {
                self.report(
                    ViolationKind::TypeMismatch,
                    "GroupingCall",
                    format!(
                        "output #{} has type {}, not INT64",
                        call.output_column.id,
                        call.output_column.ty.debug_string(),
                    ),
                );
            }
        }
        let exposed = aggregate_output_ids(base);
        self.check_exposed(node, &base.column_list, &exposed);
        self.check_grouping_sets(node, &base.group_by_list, &base.grouping_set_list);
    }

    fn check_grouping_sets(
        &mut self,
        node: &'static str,
        group_by_list: &[ComputedColumn],
        grouping_set_list: &[GroupingSet],
    ) {
        if grouping_set_list.is_empty() {
            return;
        }
        let group_columns = IdSet::of(group_by_list.iter().map(|cc| cc.column.id));
        let mut covered = IdSet::default();
        for set in grouping_set_list {
            match set {
                GroupingSet::Set(columns) => {
                    self.check_grouping_set_columns(columns, &group_columns, &mut covered);
                }
                GroupingSet::Rollup(items) | GroupingSet::Cube(items) => {
                    for item in items {
                        self.report_if(
                            item.column_list.is_empty(),
                            ViolationKind::LengthMismatch,
                            "GroupingSetMultiColumn",
                            || "column_list is empty",
                        );
                        self.check_grouping_set_columns(
                            &item.column_list,
                            &group_columns,
                            &mut covered,
                        );
                    }
                }
            }
        }
        for cc in group_by_list {
            if !covered.contains(cc.column.id) {
                self.report(
                    ViolationKind::ColumnNotVisible,
                    node,
                    format!(
                        "group-by column {} is not referenced by any grouping set",
                        Named(&cc.column)
                    ),
                );
            }
        }
    }

    fn check_grouping_set_columns(
        &mut self,
        columns: &[Expr],
        group_columns: &IdSet,
        covered: &mut IdSet,
    ) {
        let mut in_element = IdSet::default();
        for expr in columns {
            let Expr::ColumnRef { column, .. } = expr else {
                self.report(
                    ViolationKind::TypeMismatch,
                    "GroupingSet",
                    "column list entry is not a ColumnRef",
                );
                continue;
            };
            self.check_type("GroupingSet", column);
            if !group_columns.contains(column.id) {
                self.report(
                    ViolationKind::ColumnNotVisible,
                    "GroupingSet",
                    format!(
                        "column {} is not in AggregateScan.group_by_list",
                        Named(column)
                    ),
                );
            }
            if in_element.contains(column.id) {
                self.report(
                    ViolationKind::DuplicateColumnId,
                    "GroupingSet",
                    format!(
                        "column #{} occurs more than once in one grouping set",
                        column.id
                    ),
                );
            }
            in_element.insert(column.id);
            covered.insert(column.id);
        }
    }

    pub(super) fn check_hint_list(&mut self, node: &'static str, hints: &[ResolvedOption]) {
        for hint in hints {
            let references_a_column = Node::Expr(&hint.value)
                .descendants()
                .any(|node| matches!(node.as_expr(), Some(Expr::ColumnRef { .. })));
            if references_a_column {
                self.report(
                    ViolationKind::InvalidOption,
                    node,
                    format!(
                        "hint {} reads a column, and upstream's `ValidateHintList` validates a \
                         hint value with no visible columns at all (`ValidateResolvedExpr({{}}, \
                         {{}}, hint->value())`) because a hint value must be constant",
                        hint.name
                    ),
                );
            }
        }
    }

    pub(super) fn check_option_shape(&mut self, option: &ResolvedOption) {
        self.report_if(
            option.name.is_empty(),
            ViolationKind::InvalidOption,
            "ResolvedOption",
            || "empty name",
        );
        if option.qualifier.is_some()
            && let Some(op) = option.assignment_op.compound_label()
        {
            self.report(
                ViolationKind::InvalidOption,
                "ResolvedOption",
                format!("qualified option {} carries {op}", option.name),
            );
        }
    }

    pub(super) fn check_aggregation_threshold_options(&mut self, options: &[ResolvedOption]) {
        let mut seen = Vec::<String>::new();
        let mut has_max_groups = false;
        let mut has_max_rows = false;
        for option in options {
            let name = option.name.to_ascii_lowercase();
            has_max_groups |= name == "max_groups_contributed";
            has_max_rows |= name == "max_rows_contributed";
            if seen.contains(&name) {
                self.report(
                    ViolationKind::InvalidOption,
                    "AggregationThresholdAggregateScan",
                    format!("duplicate option {}", option.name),
                );
            } else {
                seen.push(name.clone());
            }
            match name.as_str() {
                "threshold" | "max_groups_contributed" | "max_rows_contributed"
                    if option.value.ty() != &Type::Int64 =>
                {
                    self.report(
                        ViolationKind::InvalidOption,
                        "AggregationThresholdAggregateScan",
                        format!(
                            "option {} has type {}, not INT64",
                            option.name,
                            option.value.ty().debug_string(),
                        ),
                    );
                }
                "threshold"
                | "max_groups_contributed"
                | "max_rows_contributed"
                | "privacy_unit_column" => {}
                _ => self.report(
                    ViolationKind::InvalidOption,
                    "AggregationThresholdAggregateScan",
                    format!("unknown option {}", option.name),
                ),
            }
        }
        if has_max_groups && has_max_rows {
            self.report(
                ViolationKind::InvalidOption,
                "AggregationThresholdAggregateScan",
                "max_groups_contributed and max_rows_contributed are mutually exclusive",
            );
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

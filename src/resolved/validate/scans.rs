use super::{Ctx, IdSet, Named, Validator, ViolationKind};
use crate::ascii::EqIgnoreCase as _;
use crate::resolved::{
    BuiltinTableValuedFunction, ConcreteTvfArgument, Expr, HistoryInput, PivotScan, SampleUnit,
    Scan, SetOperationItem, TableScan, TableValuedFunctionIdentity, TvfArgument, TvfScan,
    UnpivotScan,
};
use crate::types::{GraphElementKind, Type};
use std::rc::Rc;

impl Validator<'_> {
    pub(super) fn check_scan(&mut self, scan: &Scan, ctx: &Ctx) -> Option<Rc<IdSet>> {
        match scan {
            Scan::SingleRow => None,
            Scan::Table(t) => {
                self.check_table_scan(t);
                None
            }
            Scan::RelationArgument(r) => self.check_relation_argument_scan(r),
            Scan::Tvf(tvf) => {
                self.check_tvf_scan(tvf);
                None
            }
            Scan::Array(s) => {
                self.check_array_scan(s);
                None
            }
            Scan::Sample(s) => self.check_sample_scan(s),
            Scan::Filter(s) => {
                self.check_expr_type("FilterScan", "predicate", &s.predicate, &Type::Bool);
                let visible = Rc::new(IdSet::from_columns(s.input.column_list()));
                self.check_exposed("FilterScan", &s.column_list, &visible);
                Some(visible)
            }
            Scan::Project(s) => {
                let visible = Rc::new(IdSet::from_columns(s.input.column_list()));
                let exposed = IdSet::of(
                    s.input
                        .column_list()
                        .iter()
                        .chain(s.exprs.iter().map(|cc| &cc.column))
                        .map(|c| c.id),
                );
                self.check_exposed("ProjectScan", &s.column_list, &exposed);
                Some(visible)
            }
            Scan::Aggregate(s) => {
                self.check_aggregate_parts("AggregateScan", &s.base);
                None
            }
            Scan::DifferentialPrivacyAggregate(s) => {
                self.check_aggregate_parts("DifferentialPrivacyAggregateScan", &s.base);
                None
            }
            Scan::AggregationThresholdAggregate(s) => {
                self.check_aggregate_parts("AggregationThresholdAggregateScan", &s.base);
                self.check_aggregation_threshold_options(&s.option_list);
                None
            }
            Scan::Pivot(s) => self.check_pivot_scan(s),
            Scan::Unpivot(s) => self.check_unpivot_scan(s),
            Scan::Analytic(s) => self.check_analytic_scan(s),
            Scan::MatchRecognize(s) => self.check_match_recognize_scan(s),
            Scan::OrderBy(s) => self.check_order_by_scan(s),
            Scan::LimitOffset(s) => {
                self.check_expr_type("LimitOffsetScan", "limit", &s.limit, &Type::Int64);
                if let Some(offset) = &s.offset {
                    self.check_expr_type("LimitOffsetScan", "offset", offset, &Type::Int64);
                }
                let visible = IdSet::from_columns(s.input.column_list());
                self.check_exposed("LimitOffsetScan", &s.column_list, &visible);
                None
            }
            Scan::Join(s) => {
                if let Some(condition) = &s.join_expr {
                    self.check_expr_type("JoinScan", "join_expr", condition, &Type::Bool);
                }
                let visible = Rc::new(IdSet::union_of(s.left.column_list(), s.right.column_list()));
                self.check_exposed("JoinScan", &s.column_list, &visible);
                Some(visible)
            }
            Scan::SetOperation(s) => self.check_set_operation_scan(s),
            Scan::Recursive(s) => self.check_recursive_scan(s),
            Scan::RecursiveRef(s) => {
                self.check_recursive_reference(s, ctx.recursive_scan);
                for column in &s.column_list {
                    self.check_type("RecursiveRefScan", column);
                }
                None
            }
            Scan::With(s) => {
                let produced = IdSet::from_columns(s.query.column_list());
                self.check_exposed("WithScan", &s.column_list, &produced);
                None
            }
            Scan::WithRef(s) => self.check_with_ref_scan(s),
            Scan::GraphRef(s) => {
                self.check_graph_reference(s, ctx.graph_input);
                for column in &s.column_list {
                    self.check_type("GraphRefScan", column);
                }
                None
            }
            Scan::GraphPattern(s) => self.check_graph_pattern_scan(s),
            Scan::GraphNode(s) => {
                self.check_graph_element_scan(
                    "GraphNodeScan",
                    &s.column_list,
                    &s.label_expr,
                    s.target_element_table_list
                        .iter()
                        .map(|table| table.element()),
                    GraphElementKind::Node,
                );
                Some(Rc::new(IdSet::from_columns(&s.column_list)))
            }
            Scan::GraphEdge(s) => self.check_graph_edge_scan(s),
            Scan::GraphPath(s) => self.check_graph_path_scan(s),
            Scan::GraphLinear(s) => {
                let Some(last) = s.scan_list.last() else {
                    self.report(
                        ViolationKind::LengthMismatch,
                        "GraphLinearScan",
                        "scan_list is empty",
                    );
                    return None;
                };
                let produced = IdSet::from_columns(last.column_list());
                self.check_exposed("GraphLinearScan", &s.column_list, &produced);
                None
            }
            Scan::GraphTable(s) => self.check_graph_table_scan(s),
            Scan::GraphCall(s) => {
                self.check_graph_call_scan(s);
                None
            }
        }
    }

    pub(super) fn check_snapshot_is_evaluable(&mut self, node: &'static str, expr: &Expr) {
        self.report_if(
            crate::product::time_travel::unsupported_snapshot_expression(expr).is_some(),
            ViolationKind::NonConstantSnapshot,
            node,
            || "a FOR SYSTEM_TIME AS OF expression the service cannot evaluate",
        );
    }

    pub(super) fn check_table_scan(&mut self, t: &TableScan) {
        if let Some(expr) = &t.for_system_time_expr {
            self.report_if(
                *expr.ty() != Type::Timestamp,
                ViolationKind::TypeMismatch,
                "TableScan",
                || {
                    format!(
                        "for_system_time_expr has type {}, expected TIMESTAMP",
                        expr.ty().debug_string()
                    )
                },
            );
            self.check_snapshot_is_evaluable("TableScan", expr);
        }
        self.check_len(
            "TableScan",
            "column_list",
            t.column_list.len(),
            "column_index_list",
            t.column_index_list.len(),
        );
        let catalog = t.table.columns();
        for (c, &at) in t.column_list.iter().zip(&t.column_index_list) {
            let Some(declared) = catalog.get(at) else {
                self.report(
                    ViolationKind::TableIndexMismatch,
                    "TableScan",
                    format!(
                        "{} has catalog ordinal {at}, past the end of {}'s {} column(s)",
                        Named(c),
                        t.table.name(),
                        catalog.len(),
                    ),
                );
                continue;
            };
            if *declared.name != *c.name
                || declared.ty != c.ty
                || declared.collation() != &c.collation
            {
                self.report(
                    ViolationKind::TableIndexMismatch,
                    "TableScan",
                    format!(
                        "#{} is {}:{} {:?} but its catalog ordinal {at} is {}:{} {:?}",
                        c.id,
                        c.name,
                        c.ty.debug_string(),
                        c.collation,
                        declared.name,
                        declared.ty.debug_string(),
                        declared.collation(),
                    ),
                );
            }
        }
    }

    fn check_history_bounds(&mut self, tvf: &TvfScan) {
        let reads_history = matches!(
            tvf.tvf,
            TableValuedFunctionIdentity::Builtin(
                BuiltinTableValuedFunction::Appends | BuiltinTableValuedFunction::Changes
            )
        );
        self.report_if(
            reads_history != tvf.history_bounds.is_some(),
            ViolationKind::MisplacedHistoryBounds,
            "TvfScan",
            || {
                format!(
                    "history bounds are {} on a call that {} change history",
                    if tvf.history_bounds.is_some() {
                        "present"
                    } else {
                        "absent"
                    },
                    if reads_history {
                        "reads"
                    } else {
                        "does not read"
                    },
                )
            },
        );
        let Some(bounds) = tvf.history_bounds else {
            return;
        };
        let reads_a_table = tvf
            .argument_list
            .first()
            .and_then(TvfArgument::as_relation)
            .is_some_and(|relation| matches!(&*relation.scan, Scan::Table(_)));
        self.report_if(
            bounds.input != HistoryInput::NotABaseTable && !reads_a_table,
            ViolationKind::MisplacedHistoryBounds,
            "TvfScan",
            || {
                format!(
                    "a history call whose input is a {} does not read a table scan",
                    bounds.input.label()
                )
            },
        );
    }

    fn check_tvf_scan(&mut self, tvf: &TvfScan) {
        self.check_len(
            "TvfScan",
            "column_list",
            tvf.column_list.len(),
            "column_index_list",
            tvf.column_index_list.len(),
        );
        self.check_len(
            "TvfScan",
            "argument_list",
            tvf.argument_list.len(),
            "signature arguments",
            tvf.signature.arguments.len(),
        );
        self.check_history_bounds(tvf);
        if let TableValuedFunctionIdentity::GraphExpand(call) = &tvf.tvf {
            self.check_len(
                "TvfScan",
                "GRAPH_EXPAND input columns",
                call.result_width(),
                "result_schema",
                tvf.signature.result_schema.len(),
            );
        }
        if !matches!(tvf.tvf, TableValuedFunctionIdentity::Catalog(_))
            || tvf.argument_list.len() > tvf.function_call_signature.arguments.len()
            || tvf
                .function_call_signature
                .arguments
                .iter()
                .skip(tvf.argument_list.len())
                .any(|argument| !argument.optional || argument.default_value.is_some())
        {
            self.check_len(
                "TvfScan",
                "argument_list",
                tvf.argument_list.len(),
                "function_call_signature arguments",
                tvf.function_call_signature.arguments.len(),
            );
        }
        for (index, (argument, expected)) in tvf
            .argument_list
            .iter()
            .zip(&tvf.signature.arguments)
            .enumerate()
        {
            match (argument, expected) {
                (TvfArgument::Omitted, ConcreteTvfArgument::Omitted) => {
                    if !tvf
                        .function_call_signature
                        .arguments
                        .get(index)
                        .is_some_and(|argument| argument.optional)
                    {
                        self.report(
                            ViolationKind::TypeMismatch,
                            "TvfScan",
                            format!("required argument {} is omitted", index + 1),
                        );
                    }
                }
                (TvfArgument::Expr(expr), ConcreteTvfArgument::Scalar { ty, literal_value }) => {
                    if expr.ty() != ty {
                        self.report(
                            ViolationKind::TypeMismatch,
                            "TvfScan",
                            format!(
                                "argument has type {}, signature argument has type {}",
                                expr.ty().debug_string(),
                                ty.debug_string()
                            ),
                        );
                    }
                    let expr_value = match expr {
                        Expr::Literal { value, .. } => Some(value),
                        _ => None,
                    };
                    let agrees = match (literal_value.as_ref(), expr_value) {
                        (None, None) => true,
                        (Some(slot), Some(argument)) => slot.equals(argument),
                        _ => false,
                    };
                    if !agrees {
                        self.report(
                            ViolationKind::LiteralValueMismatch,
                            "TvfScan",
                            format!(
                                "the concrete signature carries {literal_value:?}, the argument \
                                 expression carries {expr_value:?}"
                            ),
                        );
                    }
                }
                (TvfArgument::Relation(relation), ConcreteTvfArgument::Relation(schema)) => {
                    self.check_len(
                        "TvfScan",
                        "argument_column_list",
                        relation.argument_column_list.len(),
                        "concrete relation schema",
                        schema.len(),
                    );
                    for (column, expected) in relation.argument_column_list.iter().zip(schema) {
                        if &column.ty != expected.ty() {
                            self.report(
                                ViolationKind::TypeMismatch,
                                "TvfScan",
                                format!(
                                    "relation argument column {} has type {}, the concrete \
                                     signature says {}",
                                    column.name,
                                    column.ty.debug_string(),
                                    expected.ty().debug_string()
                                ),
                            );
                        }
                    }
                    let visible = IdSet::from_columns(relation.scan.column_list());
                    for column in &relation.argument_column_list {
                        if !visible.contains(column.id) {
                            self.report(
                                ViolationKind::ColumnNotVisible,
                                "TvfScan",
                                format!(
                                    "relation argument column #{} is not produced by the \
                                     argument's own scan",
                                    column.id
                                ),
                            );
                        }
                    }
                }
                (TvfArgument::Model(_), ConcreteTvfArgument::Model)
                | (TvfArgument::Connection(_), ConcreteTvfArgument::Connection)
                | (TvfArgument::Descriptor(_), ConcreteTvfArgument::Descriptor) => {}
                (argument, expected) => self.report(
                    ViolationKind::TypeMismatch,
                    "TvfScan",
                    format!(
                        "a {} argument fills a {} signature slot",
                        argument.kind_name(),
                        expected.slot_name()
                    ),
                ),
            }
        }
        for argument in &tvf.argument_list {
            let Some(descriptor) = argument.as_descriptor() else {
                continue;
            };
            if descriptor.descriptor_column_list.is_empty() {
                continue;
            }
            self.check_len(
                "TvfScan",
                "descriptor_column_list",
                descriptor.descriptor_column_list.len(),
                "descriptor_column_name_list",
                descriptor.descriptor_column_name_list.len(),
            );
            let projected_by_some_relation = tvf.argument_list.iter().any(|candidate| {
                candidate.as_relation().is_some_and(|relation| {
                    descriptor.descriptor_column_list.iter().all(|column| {
                        relation
                            .argument_column_list
                            .iter()
                            .any(|available| available.id == column.id)
                    })
                })
            });
            if !projected_by_some_relation {
                self.report(
                    ViolationKind::ColumnNotVisible,
                    "TvfScan",
                    "a descriptor argument names a resolved column that no relation argument of \
                     the same call projects",
                );
            }
        }
        for (column, &index) in tvf.column_list.iter().zip(&tvf.column_index_list) {
            self.check_type("TvfScan", column);
            match tvf.signature.result_schema.get(index) {
                Some(expected) => {
                    if expected.ty() != &column.ty {
                        self.report(
                            ViolationKind::TypeMismatch,
                            "TvfScan",
                            format!(
                                "column #{} has type {}, signature column {index} has type {}",
                                column.id,
                                column.ty.debug_string(),
                                expected.ty().debug_string()
                            ),
                        );
                    }
                    if expected.name() != column.name.as_ref() {
                        self.report(
                            ViolationKind::TableIndexMismatch,
                            "TvfScan",
                            format!(
                                "column #{} is named {}, signature column {index} is named {}",
                                column.id,
                                column.name,
                                expected.name()
                            ),
                        );
                    }
                }
                None => self.report(
                    ViolationKind::TableIndexMismatch,
                    "TvfScan",
                    format!("column index {index} is outside the result schema"),
                ),
            }
        }
    }

    fn check_relation_argument_scan(
        &mut self,
        r: &crate::resolved::RelationArgumentScan,
    ) -> Option<Rc<IdSet>> {
        if r.name.is_empty() {
            self.report(
                ViolationKind::LengthMismatch,
                "RelationArgumentScan",
                "the scan names the relation argument it stands for, and a function \
                 declaration cannot declare an unnamed one",
            );
        }
        for column in &r.column_list {
            self.check_type("RelationArgumentScan", column);
        }
        if r.is_value_table && r.column_list.len() != 1 {
            self.report(
                ViolationKind::ValueTableShape,
                "RelationArgumentScan",
                format!(
                    "a value-table relation argument has exactly one column; this one \
                     has {}",
                    r.column_list.len()
                ),
            );
        }
        None
    }

    fn check_array_scan(&mut self, s: &crate::resolved::ArrayScan) {
        self.report_if(
            s.array_expr_list.len() != 1,
            ViolationKind::LengthMismatch,
            "ArrayScan",
            || {
                format!(
                    "array_expr_list has {} entries, but UNNEST requires exactly one",
                    s.array_expr_list.len(),
                )
            },
        );
        self.check_len(
            "ArrayScan",
            "array_expr_list",
            s.array_expr_list.len(),
            "element_column_list",
            s.element_column_list.len(),
        );
        for (expr, column) in s.array_expr_list.iter().zip(&s.element_column_list) {
            self.check_type("ArrayScan", column);
            match expr.ty() {
                Type::Array(element) if **element == column.ty => {}
                Type::Array(element) => self.report(
                    ViolationKind::TypeMismatch,
                    "ArrayScan",
                    format!(
                        "element column {} has type {} where its array's element type \
                         is {}",
                        Named(column),
                        column.ty.debug_string(),
                        element.debug_string(),
                    ),
                ),
                other => self.report(
                    ViolationKind::TypeMismatch,
                    "ArrayScan",
                    format!(
                        "array_expr_list entry has type {}, not an ARRAY",
                        other.debug_string()
                    ),
                ),
            }
        }
        if let Some(offset) = &s.array_offset_column {
            self.check_type("ArrayScan", offset);
            if offset.ty != Type::Int64 {
                self.report(
                    ViolationKind::TypeMismatch,
                    "ArrayScan",
                    format!(
                        "array_offset_column {} has type {}, not INT64",
                        Named(offset),
                        offset.ty.debug_string(),
                    ),
                );
            }
        }
        if let Some(join_expr) = &s.join_expr {
            self.check_expr_type("ArrayScan", "join_expr", join_expr, &Type::Bool);
        }
        let exposed = IdSet::of(
            s.input
                .as_deref()
                .map_or_default(Scan::column_list)
                .iter()
                .chain(&s.element_column_list)
                .chain(&s.array_offset_column)
                .map(|c| c.id),
        );
        self.check_exposed("ArrayScan", &s.column_list, &exposed);
    }

    fn check_sample_scan(&mut self, s: &crate::resolved::SampleScan) -> Option<Rc<IdSet>> {
        self.report_if(
            s.method.is_empty(),
            ViolationKind::LengthMismatch,
            "SampleScan",
            || "method is empty",
        );
        self.report_if(
            s.method.bytes().any(|byte| byte.is_ascii_uppercase()),
            ViolationKind::TypeMismatch,
            "SampleScan",
            || "method is not lower-case",
        );
        match s.unit {
            SampleUnit::Rows => self.check_sample_int_argument("size", &s.size),
            SampleUnit::Percent => self.check_sample_percent(&s.size),
        }
        if let Some(repeatable) = &s.repeatable_argument {
            self.check_sample_int_argument("repeatable_argument", repeatable);
        }
        if let Some(weight) = &s.weight_column {
            self.check_type("SampleScan", weight);
            self.report_if(
                weight.ty != Type::Float64,
                ViolationKind::TypeMismatch,
                "SampleScan",
                || "weight_column is not DOUBLE",
            );
        }
        if !s.partition_by_list.is_empty()
            && (s.unit != SampleUnit::Rows || !s.method.eq_ignore_case("reservoir"))
        {
            self.report(
                ViolationKind::TypeMismatch,
                "SampleScan",
                "partition_by_list requires method RESERVOIR and unit ROWS",
            );
        }
        let exposed = IdSet::of(
            s.input_scan
                .column_list()
                .iter()
                .chain(s.weight_column.iter())
                .map(|column| column.id),
        );
        self.check_exposed("SampleScan", &s.column_list, &exposed);
        Some(Rc::new(IdSet::from_columns(s.input_scan.column_list())))
    }

    fn check_sample_int_argument(&mut self, field: &'static str, expr: &Expr) {
        if !self.check_expr_type("SampleScan", field, expr, &Type::Int64) {
            return;
        }
        let literal_or_parameter =
            |e: &Expr| matches!(e, Expr::Literal { .. } | Expr::Parameter { .. });
        let valid_kind = literal_or_parameter(expr)
            || matches!(expr, Expr::Cast { expr: inner, .. } if literal_or_parameter(inner));
        self.report_if(
            !valid_kind,
            ViolationKind::TypeMismatch,
            "SampleScan",
            || format!("{field} is not a literal, parameter, or permitted cast"),
        );
        if let Expr::Literal { value, .. } = expr {
            match value {
                crate::resolved::Value::Int64(value) if *value >= 0 => {}
                crate::resolved::Value::Int64(_) => self.report(
                    ViolationKind::TypeMismatch,
                    "SampleScan",
                    format!("{field} is negative"),
                ),
                crate::resolved::Value::Null => self.report(
                    ViolationKind::TypeMismatch,
                    "SampleScan",
                    format!("{field} is NULL"),
                ),
                _ => self.report(
                    ViolationKind::TypeMismatch,
                    "SampleScan",
                    format!("{field}'s literal value is not INT64"),
                ),
            }
        }
    }

    fn check_sample_percent(&mut self, expr: &Expr) {
        let literal = match expr {
            Expr::Literal { value, .. } => Some(value),
            Expr::Parameter { .. } => None,
            Expr::ColumnRef { .. }
            | Expr::CatalogColumnRef { .. }
            | Expr::ArgumentRef { .. }
            | Expr::FunctionCall { .. }
            | Expr::AggregateFunctionCall(_)
            | Expr::ArrayAggregate(_)
            | Expr::AnalyticFunctionCall(_)
            | Expr::Constant { .. }
            | Expr::SystemVariable { .. }
            | Expr::Cast { .. }
            | Expr::MakeStruct { .. }
            | Expr::MakeProto { .. }
            | Expr::SubqueryExpr(_)
            | Expr::GetStructField { .. }
            | Expr::GetProtoField { .. }
            | Expr::GetJsonField { .. }
            | Expr::WithExpr(_)
            | Expr::GraphGetElementProperty(_) => {
                self.report(
                    ViolationKind::TypeMismatch,
                    "SampleScan",
                    "PERCENT size is not a literal or parameter",
                );
                return;
            }
        };
        if !matches!(expr.ty(), Type::Int64 | Type::Float64) {
            self.report(
                ViolationKind::TypeMismatch,
                "SampleScan",
                format!(
                    "PERCENT size has type {}, not INT64 or DOUBLE",
                    expr.ty().debug_string(),
                ),
            );
            return;
        }
        let valid = match literal {
            None => true,
            Some(crate::resolved::Value::Int64(value)) => (0..=100).contains(value),
            Some(crate::resolved::Value::Float64(value)) => (0.0..=100.0).contains(value),
            Some(_) => false,
        };
        self.report_if(
            !valid,
            ViolationKind::TypeMismatch,
            "SampleScan",
            || "PERCENT size is outside [0, 100]",
        );
    }

    fn check_analytic_scan(&mut self, s: &crate::resolved::AnalyticScan) -> Option<Rc<IdSet>> {
        let visible = Rc::new(IdSet::from_columns(s.input.column_list()));
        let exposed = IdSet::of(
            s.input
                .column_list()
                .iter()
                .chain(
                    s.function_group_list
                        .iter()
                        .flat_map(|g| g.analytic_function_list.iter())
                        .map(|cc| &cc.column),
                )
                .map(|c| c.id),
        );
        self.check_exposed("AnalyticScan", &s.column_list, &exposed);
        self.report_if(
            s.function_group_list.is_empty(),
            ViolationKind::LengthMismatch,
            "AnalyticScan",
            || "function_group_list is empty",
        );
        for group in &s.function_group_list {
            self.report_if(
                group.analytic_function_list.is_empty(),
                ViolationKind::LengthMismatch,
                "AnalyticFunctionGroup",
                || "analytic_function_list is empty",
            );
        }
        Some(visible)
    }

    fn check_match_recognize_scan(
        &mut self,
        s: &crate::resolved::MatchRecognizeScan,
    ) -> Option<Rc<IdSet>> {
        let input_visible = Rc::new(IdSet::of(
            s.input
                .column_list()
                .iter()
                .map(|column| column.id)
                .chain([
                    s.match_number_column.id,
                    s.match_row_number_column.id,
                    s.classifier_column.id,
                ])
                .chain(
                    s.analytic_function_group_list
                        .iter()
                        .flat_map(|group| &group.analytic_function_list)
                        .map(|computed| computed.column.id),
                ),
        ));
        if s.analytic_function_group_list.len() != 1 {
            self.report(
                ViolationKind::LengthMismatch,
                "MatchRecognizeScan",
                format!(
                    "analytic_function_group_list has {} entries, expected exactly one",
                    s.analytic_function_group_list.len()
                ),
            );
        }
        for (name, column, ty) in [
            ("match_number_column", &s.match_number_column, &Type::Int64),
            (
                "match_row_number_column",
                &s.match_row_number_column,
                &Type::Int64,
            ),
            ("classifier_column", &s.classifier_column, &Type::String),
        ] {
            self.check_type("MatchRecognizeScan", column);
            if &column.ty != ty {
                self.report(
                    ViolationKind::TypeMismatch,
                    "MatchRecognizeScan",
                    format!(
                        "{name} has type {}, not {}",
                        column.ty.debug_string(),
                        ty.debug_string()
                    ),
                );
            }
        }
        let input_produced = IdSet::from_columns(s.input.column_list());
        for group in &s.analytic_function_group_list {
            for key in group.partition_by.iter().flat_map(|p| &p.partition_by_list) {
                if !input_produced.contains(key.column.id) {
                    self.report(
                        ViolationKind::ColumnNotProduced,
                        "MatchRecognizeScan",
                        format!(
                            "partitions by {}, which its input does not produce",
                            Named(&key.column),
                        ),
                    );
                }
            }
            for item in group.order_by.iter().flat_map(|o| &o.order_by_item_list) {
                let key = &item.column_ref;
                if !key.is_correlated && !input_produced.contains(key.column.id) {
                    self.report(
                        ViolationKind::ColumnNotProduced,
                        "MatchRecognizeScan",
                        format!(
                            "orders by {}, which its input does not produce",
                            Named(&key.column),
                        ),
                    );
                }
            }
        }
        let exposed = IdSet::of(
            s.analytic_function_group_list
                .iter()
                .filter_map(|g| g.partition_by.as_ref())
                .flat_map(|p| p.partition_by_list.iter())
                .map(|key| key.column.id)
                .chain(
                    s.measure_group_list
                        .iter()
                        .flat_map(|g| g.aggregate_list.iter())
                        .map(|cc| cc.column.id),
                )
                .chain([
                    s.match_number_column.id,
                    s.match_row_number_column.id,
                    s.classifier_column.id,
                ]),
        );
        self.check_exposed("MatchRecognizeScan", &s.column_list, &exposed);
        Some(input_visible)
    }

    fn check_order_by_scan(&mut self, s: &crate::resolved::OrderByScan) -> Option<Rc<IdSet>> {
        let visible = Rc::new(IdSet::from_columns(s.input.column_list()));
        self.check_exposed("OrderByScan", &s.column_list, &visible);
        for item in &s.items {
            let column = &item.column_ref.column;
            self.check_type("OrderByItem", column);
            self.check_collation("OrderByItem", &column.ty, &item.collation);
            if item.column_ref.is_correlated {
                self.report(
                    ViolationKind::ColumnNotVisible,
                    "OrderByItem",
                    format!(
                        "sort key {} is correlated, but ORDER BY computes an outer key into a \
                         local column",
                        Named(column),
                    ),
                );
            } else if !visible.contains(column.id) {
                self.report(
                    ViolationKind::ColumnNotVisible,
                    "OrderByItem",
                    format!(
                        "sort key {} is not produced by the scan being ordered",
                        Named(column),
                    ),
                );
            }
        }
        Some(visible)
    }

    fn check_set_operation_scan(
        &mut self,
        s: &crate::resolved::SetOperationScan,
    ) -> Option<Rc<IdSet>> {
        for (at, item) in s.input_item_list.iter().enumerate() {
            self.check_len(
                "SetOperationItem",
                "column_list",
                s.column_list.len(),
                &format!("input_item_list[{at}].output_column_list"),
                item.output_column_list.len(),
            );
            self.check_set_operation_item(
                item,
                &format!("branch {at}"),
                "which that branch's scan does not produce",
            );
        }
        None
    }

    fn check_set_operation_item(
        &mut self,
        item: &SetOperationItem,
        mapping: &str,
        not_produced: &str,
    ) {
        let produced = IdSet::from_columns(item.scan.column_list());
        for column in &item.output_column_list {
            self.check_type("SetOperationItem", column);
            if !produced.contains(column.id) {
                self.report(
                    ViolationKind::ColumnNotVisible,
                    "SetOperationItem",
                    format!(
                        "{mapping} maps output column {}, {not_produced}",
                        Named(column),
                    ),
                );
            }
        }
    }

    fn check_recursive_scan(&mut self, s: &crate::resolved::RecursiveScan) -> Option<Rc<IdSet>> {
        for (name, item) in [
            ("non_recursive_term", &*s.non_recursive_term),
            ("recursive_term", &*s.recursive_term),
        ] {
            self.check_len(
                "RecursiveScan",
                "data column_list",
                s.column_list.len(),
                &format!("{name}.output_column_list"),
                item.output_column_list.len(),
            );
            self.check_set_operation_item(item, name, "which its scan does not produce");
            for (index, (output, input)) in s
                .column_list
                .iter()
                .zip(&item.output_column_list)
                .enumerate()
            {
                if output.ty != input.ty || output.collation != input.collation {
                    self.report(
                        ViolationKind::TypeMismatch,
                        "RecursiveScan",
                        format!(
                            "{name}.output_column_list[{index}] does not match the type and \
                             collation of data column_list[{index}]"
                        ),
                    );
                }
            }
        }
        None
    }

    fn check_recursive_reference(
        &mut self,
        reference: &crate::resolved::RecursiveRefScan,
        recursive_scan: Option<&crate::resolved::RecursiveScan>,
    ) {
        let Some(scan) = recursive_scan else {
            self.report(
                ViolationKind::BadRecursiveReference,
                "RecursiveRefScan",
                "appears outside a recursive term",
            );
            return;
        };
        if reference.column_list.len() != scan.column_list.len() {
            self.report(
                ViolationKind::BadRecursiveReference,
                "RecursiveRefScan",
                format!(
                    "exposes {} column(s) where the recursive scan has {} data column(s)",
                    reference.column_list.len(),
                    scan.column_list.len(),
                ),
            );
        }
        for (actual, expected) in reference.column_list.iter().zip(&scan.column_list) {
            if actual.ty != expected.ty {
                self.report(
                    ViolationKind::InconsistentColumnType,
                    "RecursiveRefScan",
                    format!(
                        "column {} has type {} where recursive column #{} has type {}",
                        Named(actual),
                        actual.ty.debug_string(),
                        expected.id,
                        expected.ty.debug_string(),
                    ),
                );
            }
        }
    }

    fn check_with_ref_scan(&mut self, s: &crate::resolved::WithRefScan) -> Option<Rc<IdSet>> {
        match self.with_entries.get(s.with_query_name.as_str()).copied() {
            None => self.report(
                ViolationKind::BadWithReference,
                "WithRefScan",
                format!("names no WITH entry: {}", s.with_query_name),
            ),
            Some(columns) => {
                self.report_if(
                    columns.len() != s.column_list.len(),
                    ViolationKind::BadWithReference,
                    "WithRefScan",
                    || {
                        format!(
                            "{} exposes {} column(s) where its entry's subquery exposes {}",
                            s.with_query_name,
                            s.column_list.len(),
                            columns.len(),
                        )
                    },
                );
                for (index, (reference, source)) in s.column_list.iter().zip(columns).enumerate() {
                    self.report_if(
                        !reference.ty.equals(&source.ty),
                        ViolationKind::InconsistentColumnType,
                        "WithRefScan",
                        || {
                            format!(
                                "{} column {index} has type {} but its entry produces {}",
                                s.with_query_name,
                                reference.ty.debug_string(),
                                source.ty.debug_string(),
                            )
                        },
                    );
                    self.report_if(
                        reference.collation != source.collation,
                        ViolationKind::InconsistentColumnCollation,
                        "WithRefScan",
                        || {
                            format!(
                                "{} column {index} has a different collation from its entry",
                                s.with_query_name,
                            )
                        },
                    );
                }
            }
        }
        None
    }

    fn visible_column_ref<'a>(
        &mut self,
        node: &'static str,
        entry: &str,
        role: &str,
        expr: &'a Expr,
        visible: &IdSet,
    ) -> Option<&'a crate::resolved::ResolvedColumn> {
        let Expr::ColumnRef { column, .. } = expr else {
            self.report(
                ViolationKind::TypeMismatch,
                node,
                format!("{entry} is not a ColumnRef"),
            );
            return None;
        };
        if !visible.contains(column.id) {
            self.report(
                ViolationKind::ColumnNotVisible,
                node,
                format!("{role} #{} is not produced by input_scan", column.id),
            );
            return None;
        }
        Some(column)
    }

    fn check_pivot_scan(&mut self, s: &PivotScan) -> Option<Rc<IdSet>> {
        let visible = Rc::new(IdSet::from_columns(s.input.column_list()));
        for group in &s.group_by_list {
            let Some(column) = self.visible_column_ref(
                "PivotScan",
                "group_by_list expression",
                "group-by input",
                &group.expr,
                &visible,
            ) else {
                continue;
            };
            if column.ty != group.column.ty {
                self.report(
                    ViolationKind::TypeMismatch,
                    "PivotScan",
                    format!(
                        "group-by output #{} has type {}, but input #{} has type {}",
                        group.column.id,
                        group.column.ty.debug_string(),
                        column.id,
                        column.ty.debug_string(),
                    ),
                );
            }
        }
        for expr in &s.pivot_expr_list {
            self.report_if(
                expr.expr.as_aggregate_call().is_none(),
                ViolationKind::MisplacedAggregate,
                "PivotScan",
                || "pivot_expr_list entry is not an AggregateFunctionCall",
            );
        }
        for value in &s.pivot_value_list {
            if value.expr.ty() != s.for_expr.expr.ty() {
                self.report(
                    ViolationKind::TypeMismatch,
                    "PivotScan",
                    format!(
                        "pivot value type {} differs from FOR expression type {}",
                        value.expr.ty().debug_string(),
                        s.for_expr.expr.ty().debug_string(),
                    ),
                );
            }
        }
        let mut pairs = Vec::new();
        for column in &s.pivot_column_list {
            if column.pivot_expr_index >= s.pivot_expr_list.len()
                || column.pivot_value_index >= s.pivot_value_list.len()
            {
                self.report(
                    ViolationKind::LengthMismatch,
                    "PivotColumn",
                    format!(
                        "indexes ({}, {}) exceed expression/value lengths ({}, {})",
                        column.pivot_expr_index,
                        column.pivot_value_index,
                        s.pivot_expr_list.len(),
                        s.pivot_value_list.len(),
                    ),
                );
                continue;
            }
            let pair = (column.pivot_expr_index, column.pivot_value_index);
            if pairs.contains(&pair) {
                self.report(
                    ViolationKind::LengthMismatch,
                    "PivotColumn",
                    format!(
                        "duplicate expression/value indexes ({}, {})",
                        pair.0, pair.1
                    ),
                );
            } else {
                pairs.push(pair);
            }
            let expected = s.pivot_expr_list[column.pivot_expr_index].expr.ty();
            if &column.column.ty != expected {
                self.report(
                    ViolationKind::TypeMismatch,
                    "PivotColumn",
                    format!(
                        "output #{} has type {}, but pivot expression {} has type {}",
                        column.column.id,
                        column.column.ty.debug_string(),
                        column.pivot_expr_index,
                        expected.debug_string(),
                    ),
                );
            }
        }
        let exposed = IdSet::of(
            s.group_by_list
                .iter()
                .map(|cc| cc.column.id)
                .chain(s.pivot_column_list.iter().map(|c| c.column.id)),
        );
        self.check_exposed("PivotScan", &s.column_list, &exposed);
        Some(visible)
    }

    fn check_unpivot_scan(&mut self, s: &UnpivotScan) -> Option<Rc<IdSet>> {
        let visible = Rc::new(IdSet::from_columns(s.input.column_list()));
        let mut projected_inputs = IdSet::default();
        for projected in &s.projected_input_column_list {
            let Some(column) = self.visible_column_ref(
                "UnpivotScan",
                "projected_input_column_list expression",
                "projected input",
                &projected.expr,
                &visible,
            ) else {
                continue;
            };
            let output = &projected.column;
            projected_inputs.insert(column.id);
            if column.ty != output.ty {
                self.report(
                    ViolationKind::TypeMismatch,
                    "UnpivotScan",
                    format!(
                        "projected output #{} has type {}, but input #{} has type {}",
                        output.id,
                        output.ty.debug_string(),
                        column.id,
                        column.ty.debug_string(),
                    ),
                );
            }
            if column.collation != output.collation {
                self.report(
                    ViolationKind::InconsistentColumnCollation,
                    "UnpivotScan",
                    format!(
                        "projected output #{} has collation {:?}, but input #{} has {:?}",
                        output.id, output.collation, column.id, column.collation,
                    ),
                );
            }
        }
        self.check_len(
            "UnpivotScan",
            "label_list",
            s.label_list.len(),
            "unpivot_arg_list",
            s.unpivot_arg_list.len(),
        );
        if !matches!(s.label_column.ty, Type::String | Type::Int64) {
            self.report(
                ViolationKind::TypeMismatch,
                "UnpivotScan",
                format!(
                    "label column has type {}, not STRING or INT64",
                    s.label_column.ty.debug_string()
                ),
            );
        }
        for label in &s.label_list {
            if label.ty() != &s.label_column.ty {
                self.report(
                    ViolationKind::TypeMismatch,
                    "UnpivotScan",
                    format!(
                        "label type {} differs from label column type {}",
                        label.ty().debug_string(),
                        s.label_column.ty.debug_string(),
                    ),
                );
            }
            if !matches!(
                label,
                Expr::Literal {
                    ty: Type::String | Type::Int64,
                    ..
                }
            ) {
                self.report(
                    ViolationKind::TypeMismatch,
                    "UnpivotScan",
                    "label_list entry is not a STRING or INT64 Literal",
                );
            }
        }
        let mut argument_inputs = IdSet::default();
        for arg in &s.unpivot_arg_list {
            self.check_len(
                "UnpivotArg",
                "column_list",
                arg.column_list.len(),
                "value_column_list",
                s.value_column_list.len(),
            );
            for (index, expr) in arg.column_list.iter().enumerate() {
                let Some(column) = self.visible_column_ref(
                    "UnpivotArg",
                    "column_list entry",
                    "input column",
                    expr,
                    &visible,
                ) else {
                    continue;
                };
                if argument_inputs.contains(column.id) {
                    self.report(
                        ViolationKind::LengthMismatch,
                        "UnpivotArg",
                        format!("input column #{} is repeated", column.id),
                    );
                } else {
                    argument_inputs.insert(column.id);
                }
                self.report_if(
                    projected_inputs.contains(column.id),
                    ViolationKind::ColumnNotVisible,
                    "UnpivotArg",
                    || format!("input column #{} is also projected through", column.id),
                );
                let Some(output) = s.value_column_list.get(index) else {
                    continue;
                };
                if column.ty != output.ty {
                    self.report(
                        ViolationKind::TypeMismatch,
                        "UnpivotArg",
                        format!(
                            "input #{} has type {}, but value column #{} has type {}",
                            column.id,
                            column.ty.debug_string(),
                            output.id,
                            output.ty.debug_string(),
                        ),
                    );
                }
                if column.collation != output.collation {
                    self.report(
                        ViolationKind::InconsistentColumnCollation,
                        "UnpivotArg",
                        format!(
                            "input #{} has collation {:?}, but value column #{} has {:?}",
                            column.id, column.collation, output.id, output.collation,
                        ),
                    );
                }
            }
        }
        let expected_order = s
            .projected_input_column_list
            .iter()
            .map(|cc| cc.column.id)
            .chain(s.value_column_list.iter().map(|column| column.id))
            .chain(std::iter::once(s.label_column.id))
            .collect::<Vec<_>>();
        let exposed = IdSet::of(expected_order.iter().copied());
        self.check_exposed("UnpivotScan", &s.column_list, &exposed);
        let mut previous = None;
        for column in &s.column_list {
            let Some(position) = expected_order.iter().position(|id| *id == column.id) else {
                continue;
            };
            if previous.is_some_and(|before| position <= before) {
                self.report(
                    ViolationKind::LengthMismatch,
                    "UnpivotScan",
                    "column_list does not retain projected/value/label order",
                );
                break;
            }
            previous = Some(position);
        }
        Some(visible)
    }
}

#[cfg(test)]
mod tests {
    use crate::resolved::validate::test_support::*;
    use crate::resolved::validate::{ViolationKind, validate};
    use crate::resolved::visit::NodeMut;
    use crate::resolved::{Expr, Scan};
    use crate::types::{Collation, Type};

    #[test]
    fn a_match_recognize_partitions_only_by_columns_its_input_produces() {
        let stmt = perturbed!("SELECT * FROM t MATCH_RECOGNIZE(PARTITION BY x ORDER BY label MEASURES COUNT(*) AS n PATTERN (a) DEFINE a AS TRUE)",
            NodeMut::Scan(Scan::MatchRecognize(scan)) => {
                let partition = scan.analytic_function_group_list[0]
                    .partition_by
                    .as_mut()
                    .expect("the fixture partitions");
                partition.partition_by_list[0].column = fabricated(NOWHERE, Type::Int64);
            }
        );
        assert!(validate(&stmt).iter().any(|violation| {
            violation.kind == ViolationKind::ColumnNotProduced
                && violation.node == "MatchRecognizeScan"
                && violation.detail
                    == format!(
                        "partitions by #{NOWHERE} ($fabricated.ghost), which its input does not produce"
                    )
        }));
    }

    #[test]
    fn a_match_recognize_orders_by_its_inputs_columns_or_by_correlated_ones() {
        analyzed(
            "SELECT (SELECT m FROM u MATCH_RECOGNIZE(ORDER BY o.x MEASURES MAX(k) AS m \
             PATTERN (a) DEFINE a AS TRUE)) FROM t o",
        );
        let stmt = perturbed!("SELECT * FROM t MATCH_RECOGNIZE(ORDER BY label MEASURES COUNT(*) AS n PATTERN (a) DEFINE a AS TRUE)",
            NodeMut::Scan(Scan::MatchRecognize(scan)) => {
                let ordering = scan.analytic_function_group_list[0]
                    .order_by
                    .as_mut()
                    .expect("the fixture orders");
                ordering.order_by_item_list[0].column_ref.column = fabricated(NOWHERE, Type::String);
            }
        );
        assert!(validate(&stmt).iter().any(|violation| {
            violation.kind == ViolationKind::ColumnNotProduced
                && violation.node == "MatchRecognizeScan"
                && violation.detail
                    == format!(
                        "orders by #{NOWHERE} ($fabricated.ghost), which its input does not produce"
                    )
        }));
    }

    #[test]
    fn an_order_by_scans_sort_key_is_never_correlated() {
        let stmt = perturbed!("SELECT x FROM t ORDER BY x",
            NodeMut::OrderByItem(item) => item.column_ref.is_correlated = true);
        let found = validate(&stmt);
        assert!(
            found.iter().any(
                |violation| violation.kind == ViolationKind::ColumnNotVisible
                    && violation.node == "OrderByItem"
                    && violation.detail.ends_with(
                        "is correlated, but ORDER BY computes an outer key into a local column"
                    )
            ),
            "{found:#?}"
        );
    }

    #[test]
    fn a_filter_predicate_requires_bool() {
        let stmt = perturbed!("SELECT x FROM t WHERE x > 0",
            NodeMut::Scan(Scan::Filter(scan)) => scan.predicate = int64(1)
        );
        assert_eq!(kinds(&stmt), [ViolationKind::TypeMismatch]);
    }

    #[test]
    fn a_join_condition_requires_bool() {
        let stmt = perturbed!("SELECT x FROM t JOIN u ON x = k",
            NodeMut::Scan(Scan::Join(scan)) => scan.join_expr = Some(int64(1))
        );
        assert_eq!(kinds(&stmt), [ViolationKind::TypeMismatch]);
    }

    #[test]
    fn a_limit_requires_int64() {
        let stmt = perturbed!("SELECT x FROM t LIMIT 1",
            NodeMut::Scan(Scan::LimitOffset(scan)) => {
                scan.limit = Expr::cast(int64(1), Type::String);
            }
        );
        assert_eq!(kinds(&stmt), [ViolationKind::TypeMismatch]);
    }

    #[test]
    fn an_offset_requires_int64() {
        let stmt = perturbed!("SELECT x FROM t LIMIT 1 OFFSET 1",
            NodeMut::Scan(Scan::LimitOffset(scan)) => {
                scan.offset = Some(Expr::cast(int64(1), Type::String));
            }
        );
        assert_eq!(kinds(&stmt), [ViolationKind::TypeMismatch]);
    }

    #[test]
    fn an_array_scan_requires_exactly_one_array_and_element_column() {
        for count in [0, 2] {
            let stmt = perturbed!("SELECT 1 FROM UNNEST([1])",
                NodeMut::Scan(Scan::Array(array)) => {
                    array.array_expr_list.resize(count, array.array_expr_list[0].clone());
                    array.element_column_list.resize(count, array.element_column_list[0].clone());
                }
            );
            assert!(validate(&stmt).iter().any(|violation| {
                violation.kind == ViolationKind::LengthMismatch
                    && violation.node == "ArrayScan"
                    && violation.detail
                        == format!(
                            "array_expr_list has {count} entries, but UNNEST requires exactly one"
                        )
            }));
        }
        let stmt = perturbed!("SELECT 1 FROM UNNEST([1])",
            NodeMut::Scan(Scan::Array(array)) => {
                array.element_column_list.clear();
            }
        );
        assert!(kinds(&stmt).contains(&ViolationKind::LengthMismatch));
    }

    #[test]
    fn a_snapshot_requires_timestamp_and_cannot_read_table_columns() {
        let stmt = perturbed!("SELECT x FROM t FOR SYSTEM_TIME AS OF CURRENT_TIMESTAMP()",
            NodeMut::Scan(Scan::Table(table)) => {
                table.for_system_time_expr = Some(Box::new(int64(1)));
            }
        );
        assert!(kinds(&stmt).contains(&ViolationKind::TypeMismatch));

        let stmt = perturbed!("SELECT x FROM t FOR SYSTEM_TIME AS OF CURRENT_TIMESTAMP()",
            NodeMut::Scan(Scan::Table(table)) => {
                table.for_system_time_expr = Some(Box::new(crate::resolved::Expr::ColumnRef {
                    column: table.column_list[0].clone(),
                    is_correlated: false,
                }));
            }
        );
        assert!(kinds(&stmt).contains(&ViolationKind::ColumnNotVisible));
    }

    #[test]
    fn a_table_snapshot_the_product_layer_never_builds_is_reported() {
        let mut fixture = analyzed("SELECT (SELECT CURRENT_TIMESTAMP()) AS ts");
        let subquery = perturb_take(&mut fixture, |node| match node {
            NodeMut::Expr(expr @ crate::resolved::Expr::SubqueryExpr(_)) => Some(expr.clone()),
            _ => None,
        });
        let stmt = perturbed!("CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF CURRENT_TIMESTAMP()",
            NodeMut::Scan(Scan::Table(table)) => {
                table.for_system_time_expr = Some(Box::new(subquery.clone()));
            }
        );
        assert_eq!(kinds(&stmt), vec![ViolationKind::NonConstantSnapshot]);

        let stmt = perturbed!("SELECT x FROM t FOR SYSTEM_TIME AS OF CURRENT_TIMESTAMP()",
            NodeMut::Scan(Scan::Table(table)) => {
                table.for_system_time_expr = Some(Box::new(subquery.clone()));
            }
        );
        assert!(
            kinds(&stmt).contains(&ViolationKind::NonConstantSnapshot),
            "the query snapshot reports the same violation, beside the column-id violations \
             planting one query's subquery into another's tree also raises",
        );
    }

    #[test]
    fn history_bounds_belong_to_a_history_call_over_a_table_scan() {
        let stmt = perturbed!("SELECT x FROM APPENDS(TABLE t)",
            NodeMut::Scan(Scan::Tvf(tvf)) => tvf.history_bounds = None);
        assert_eq!(kinds(&stmt), vec![ViolationKind::MisplacedHistoryBounds]);

        let stmt = perturbed!("SELECT x FROM APPENDS(TABLE t)",
            NodeMut::Scan(Scan::Tvf(tvf)) => {
                let Some(crate::resolved::TvfArgument::Relation(relation)) =
                    tvf.argument_list.first_mut()
                else {
                    unreachable!("a history call's first argument is its relation")
                };
                relation.scan = crate::resolved::ScanSpine::new(Scan::SingleRow);
            }
        );
        assert!(kinds(&stmt).contains(&ViolationKind::MisplacedHistoryBounds));
    }

    #[test]
    fn a_table_scans_two_lists_cut_out_of_step_are_reported() {
        let stmt = perturbed!("SELECT x, label FROM t",
            NodeMut::Scan(Scan::Table(t)) => t.column_index_list.reverse());
        assert!(kinds(&stmt).contains(&ViolationKind::TableIndexMismatch));

        let stmt = perturbed!("SELECT x, label FROM t",
            NodeMut::Scan(Scan::Table(t)) => t.column_index_list.pop());
        assert!(kinds(&stmt).contains(&ViolationKind::LengthMismatch));
    }

    #[test]
    fn a_set_operation_branch_that_stopped_matching_1_to_1_is_reported() {
        let stmt = perturbed!(
            "SELECT x FROM t UNION ALL SELECT k FROM u",
            NodeMut::SetOperationItem(item) => {
                item.output_column_list.push(fabricated(NOWHERE, Type::Int64));
            }
        );
        let found = kinds(&stmt);
        assert!(found.contains(&ViolationKind::LengthMismatch), "{found:?}");
        assert!(
            found.contains(&ViolationKind::ColumnNotVisible),
            "{found:?}"
        );
    }

    #[test]
    fn a_recursive_term_retains_its_distinct_length_and_mapping_context() {
        let stmt = perturbed!(
            "WITH RECURSIVE q AS (SELECT 1 AS n UNION ALL SELECT n + 1 FROM q WHERE n < 3) \
             SELECT * FROM q",
            NodeMut::Scan(Scan::Recursive(scan)) => {
                scan.recursive_term
                    .output_column_list
                    .push(fabricated(NOWHERE, Type::Int64));
            }
        );
        assert_eq!(
            validate(&stmt)
                .into_iter()
                .map(|violation| violation.to_string())
                .collect::<Vec<_>>(),
            [
                "[length mismatch] RecursiveScan: data column_list has 1 entries and \
                 recursive_term.output_column_list has 2",
                "[column not visible] SetOperationItem: recursive_term maps output column \
                 #9999 ($fabricated.ghost), which its scan does not produce",
            ],
        );
    }

    #[test]
    fn a_with_reference_that_stopped_matching_its_entry_is_reported() {
        const SQL: &str = "WITH q AS (SELECT x FROM t) SELECT x FROM q";
        let stmt = perturbed!(SQL,
            NodeMut::Scan(Scan::WithRef(r)) => r.with_query_name = "nonesuch".to_string());
        assert!(kinds(&stmt).contains(&ViolationKind::BadWithReference));

        let stmt = perturbed!(
            SQL,
            NodeMut::Scan(Scan::WithRef(r)) => r.column_list.push(fabricated(NOWHERE, Type::Int64))
        );
        assert!(kinds(&stmt).contains(&ViolationKind::BadWithReference));
    }

    #[test]
    fn with_references_preserve_the_entry_column_types_and_collations() {
        for (sql, kind) in [
            (
                "WITH q AS (SELECT 1 a), r AS (SELECT 'x' a) \
                 SELECT * FROM q UNION ALL SELECT LENGTH(a) FROM r",
                ViolationKind::InconsistentColumnType,
            ),
            (
                "WITH q AS (SELECT COLLATE('x', 'und:ci') a), r AS (SELECT 'x' a) \
                 SELECT q.a, r.a FROM q CROSS JOIN r",
                ViolationKind::InconsistentColumnCollation,
            ),
        ] {
            let stmt = perturbed!(sql,
                NodeMut::Scan(Scan::WithRef(reference)) if reference.with_query_name == "q" => {
                    reference.with_query_name = "r".to_owned();
                }
            );
            assert_eq!(kinds(&stmt), [kind], "{sql}");
        }
    }

    #[test]
    fn resolved_with_entry_names_are_unique_even_when_sql_names_shadow() {
        analyzed(
            "WITH q AS (SELECT 1 a) \
             SELECT (WITH q AS (SELECT 'inner' a) SELECT a FROM q), a FROM q",
        );
        let stmt = perturbed!(
            "WITH q AS (SELECT 1 a), r AS (SELECT 2 a) SELECT q.a, r.a FROM q CROSS JOIN r",
            NodeMut::WithEntry(entry) if entry.name == "r" => entry.name = "q".to_owned()
        );
        assert!(validate(&stmt).iter().any(|violation| {
            violation.kind == ViolationKind::BadWithReference && violation.node == "WithEntry"
        }));
    }

    #[test]
    fn a_pivot_column_index_outside_its_cross_product_is_reported() {
        let stmt = perturbed!(
            "SELECT * FROM t PIVOT(SUM(x) FOR label IN ('a'))",
            NodeMut::Scan(Scan::Pivot(pivot)) => {
                pivot.pivot_column_list[0].pivot_value_index = pivot.pivot_value_list.len();
            }
        );
        assert_eq!(kinds(&stmt), vec![ViolationKind::LengthMismatch]);
    }

    #[test]
    fn unpivot_parallel_lists_and_positional_groups_are_validated() {
        const SQL: &str = "SELECT * FROM t UNPIVOT(v FOR k IN (x))";

        for (kind, stmt) in [
            (
                ViolationKind::LengthMismatch,
                perturbed!(SQL, NodeMut::Scan(Scan::Unpivot(u)) => u.label_list.clear()),
            ),
            (
                ViolationKind::LengthMismatch,
                perturbed!(SQL, NodeMut::UnpivotArg(arg) => arg.column_list.clear()),
            ),
            (
                ViolationKind::TypeMismatch,
                perturbed!(SQL, NodeMut::UnpivotArg(arg) => arg.column_list[0] = int64(1)),
            ),
            (
                ViolationKind::LengthMismatch,
                perturbed!(SQL, NodeMut::Scan(Scan::Unpivot(u)) => u.column_list.reverse()),
            ),
            (
                ViolationKind::TypeMismatch,
                perturbed!(SQL, NodeMut::Scan(Scan::Unpivot(u)) => u.label_column.ty = Type::Float64),
            ),
            (
                ViolationKind::InconsistentColumnCollation,
                perturbed!(SQL, NodeMut::Scan(Scan::Unpivot(u)) => {
                    u.value_column_list[0].collation = Collation::UndCi;
                }),
            ),
        ] {
            let found = kinds(&stmt);
            assert!(found.contains(&kind), "{kind:?} not among {found:?}");
        }
    }
}

use super::{IdSet, Named, Scope, Validator, ViolationKind};
use crate::ascii::EqIgnoreCase as _;
use crate::bigquery::time_travel::unsupported_snapshot_expression;
use crate::resolved::*;
use crate::types::{GraphElementKind, Type};
use std::iter;

impl MatchRecognizeScan {
    /// The columns the scan defines for `MATCH_NUMBER()`, `MATCH_ROW_NUMBER()` and
    /// `CLASSIFIER()`.
    pub(super) fn function_columns(&self) -> [&ResolvedColumn; 3] {
        [
            &self.match_number_column,
            &self.match_row_number_column,
            &self.classifier_column,
        ]
    }
}

impl Validator<'_> {
    /// Checks the scan and returns the columns its expressions can refer to.
    pub(super) fn check_scan(&mut self, scan: &Scan, scope: &Scope) -> IdSet {
        let mut visible = IdSet::default();
        match scan {
            Scan::SingleRow => {}
            Scan::Table(s) => self.check_table_scan(s),
            Scan::RelationArgument(s) => self.check_relation_argument_scan(s),
            Scan::Tvf(s) => self.check_tvf_scan(s),
            Scan::Array(s) => self.check_array_scan(s),
            Scan::Sample(s) => {
                visible = IdSet::of(s.input_scan.column_list());
                self.check_sample_scan(s, &visible);
            }
            Scan::Filter(s) => {
                visible = IdSet::of(s.input.column_list());
                self.check_expr_type("FilterScan", "predicate", &s.predicate, &Type::Bool);
                self.check_exposed("FilterScan", &s.column_list, &visible);
            }
            Scan::Project(s) => {
                visible = IdSet::of(s.input.column_list());
                let exposed = visible.with(s.exprs.iter().map(|computed| &computed.column));
                self.check_exposed("ProjectScan", &s.column_list, &exposed);
            }
            Scan::Aggregate(s) => self.check_aggregate("AggregateScan", &s.base),
            Scan::DifferentialPrivacyAggregate(s) => {
                self.check_aggregate("DifferentialPrivacyAggregateScan", &s.base);
            }
            Scan::AggregationThresholdAggregate(s) => {
                self.check_aggregate("AggregationThresholdAggregateScan", &s.base);
                self.check_aggregation_threshold_options(&s.option_list);
            }
            Scan::Pivot(s) => {
                visible = IdSet::of(s.input.column_list());
                self.check_pivot_scan(s, &visible);
            }
            Scan::Unpivot(s) => {
                visible = IdSet::of(s.input.column_list());
                self.check_unpivot_scan(s, &visible);
            }
            Scan::Analytic(s) => {
                visible = IdSet::of(s.input.column_list());
                self.check_analytic_scan(s, &visible);
            }
            Scan::MatchRecognize(s) => {
                let input = IdSet::of(s.input.column_list());
                self.check_match_recognize_scan(s, &input);
                let groups = s.analytic_function_group_list.iter();
                let computed = groups.flat_map(|group| &group.analytic_function_list);
                let computed = computed.map(|computed| &computed.column);
                visible = input.with(s.function_columns().into_iter().chain(computed));
            }
            Scan::OrderBy(s) => {
                visible = IdSet::of(s.input.column_list());
                self.check_order_by_scan(s, &visible);
            }
            Scan::LimitOffset(s) => {
                self.check_expr_type("LimitOffsetScan", "limit", &s.limit, &Type::Int64);
                if let Some(offset) = &s.offset {
                    self.check_expr_type("LimitOffsetScan", "offset", offset, &Type::Int64);
                }
                let input = IdSet::of(s.input.column_list());
                self.check_exposed("LimitOffsetScan", &s.column_list, &input);
            }
            Scan::Join(s) => {
                visible = IdSet::of(s.left.column_list().iter().chain(s.right.column_list()));
                if let Some(condition) = &s.join_expr {
                    self.check_expr_type("JoinScan", "join_expr", condition, &Type::Bool);
                }
                self.check_exposed("JoinScan", &s.column_list, &visible);
            }
            Scan::SetOperation(s) => {
                for (at, item) in s.input_item_list.iter().enumerate() {
                    check_len! { self, "SetOperationItem", "column_list": s.column_list,
                    "input_item_list[{at}].output_column_list": item.output_column_list }
                    let branch = format!("branch {at}");
                    self.check_set_operation_item(
                        item,
                        &branch,
                        "which that branch's scan does not produce",
                    );
                }
            }
            Scan::Recursive(s) => self.check_recursive_scan(s),
            Scan::RecursiveRef(s) => {
                self.check_recursive_reference(s, scope.recursive_scan);
                self.check_types("RecursiveRefScan", &s.column_list);
            }
            Scan::With(s) => {
                let produced = IdSet::of(s.query.column_list());
                self.check_exposed("WithScan", &s.column_list, &produced);
            }
            Scan::WithRef(s) => self.check_with_ref_scan(s),
            Scan::GraphRef(s) => {
                self.check_graph_reference(s, scope.graph_input);
                self.check_types("GraphRefScan", &s.column_list);
            }
            Scan::GraphPattern(s) => visible = self.check_graph_pattern_scan(s),
            Scan::GraphNode(s) => {
                visible = IdSet::of(&s.column_list);
                let tables = s.target_element_table_list.iter();
                self.check_graph_element_scan(
                    "GraphNodeScan",
                    &s.column_list,
                    &s.label_expr,
                    tables.map(|table| table.element()),
                    GraphElementKind::Node,
                );
            }
            Scan::GraphEdge(s) => {
                visible = IdSet::of(&s.column_list);
                self.check_graph_edge_scan(s);
            }
            Scan::GraphPath(s) => visible = self.check_graph_path_scan(s),
            Scan::GraphLinear(s) => match s.scan_list.last() {
                Some(last) => {
                    let produced = IdSet::of(last.column_list());
                    self.check_exposed("GraphLinearScan", &s.column_list, &produced);
                }
                None => report! { self, "GraphLinearScan", LengthMismatch => "scan_list is empty" },
            },
            Scan::GraphTable(s) => {
                visible = IdSet::of(s.input_scan.column_list());
                self.check_graph_table_scan(s, &visible);
            }
            Scan::GraphCall(s) => self.check_graph_call_scan(s, scope),
        }
        visible
    }

    pub(super) fn check_snapshot(&mut self, node: &'static str, expr: &Expr) {
        self.check_expr_type(node, "for_system_time_expr", expr, &Type::Timestamp);
        report! { self, node,
            NonConstantSnapshot if unsupported_snapshot_expression(expr).is_some() =>
                "a FOR SYSTEM_TIME AS OF expression BigQuery cannot evaluate";
        }
    }

    pub(super) fn check_table_scan(&mut self, t: &TableScan) {
        if let Some(expr) = &t.for_system_time_expr {
            self.check_snapshot("TableScan", expr);
        }
        check_len! { self, "TableScan",
        "column_list": t.column_list, "column_index_list": t.column_index_list }
        let catalog = t.table.columns();
        for (c, &at) in t.column_list.iter().zip(&t.column_index_list) {
            let Some(declared) = catalog.get(at) else {
                report! { self, "TableScan",
                    TableIndexMismatch =>
                        "{} has catalog ordinal {at}, past the end of {}'s {} column(s)",
                        Named(c), t.table.name(), catalog.len();
                }
                continue;
            };
            report! { self, "TableScan",
                TableIndexMismatch if *declared.name != *c.name
                    || declared.ty != c.ty
                    || *declared.collation() != c.collation =>
                    "#{} is {}:{} {:?} but its catalog ordinal {at} is {}:{} {:?}",
                    c.id, c.name, c.ty, c.collation,
                    declared.name, declared.ty, declared.collation();
            }
        }
    }

    fn check_history_bounds(&mut self, tvf: &TvfScan) {
        use BuiltinTableValuedFunction::{Appends, Changes};
        let reads_history = matches!(
            tvf.tvf,
            TableValuedFunctionIdentity::Builtin(Appends | Changes)
        );
        let input = tvf.argument_list.first().and_then(TvfArgument::as_relation);
        let reads_a_table = input.is_some_and(|input| matches!(*input.scan, Scan::Table(_)));
        report! { self, "TvfScan",
            MisplacedHistoryBounds if reads_history && tvf.history_bounds.is_none() =>
                "history bounds are absent on a call that reads change history";
            MisplacedHistoryBounds if !reads_history && tvf.history_bounds.is_some() =>
                "history bounds are present on a call that does not read change history";
        }
        if let Some(bounds) = tvf.history_bounds {
            report! { self, "TvfScan",
                MisplacedHistoryBounds if bounds.input != HistoryInput::NotABaseTable
                    && !reads_a_table =>
                    "a history call whose input is a {} does not read a table scan",
                    bounds.input.label();
            }
        }
    }

    fn check_tvf_scan(&mut self, tvf: &TvfScan) {
        let arguments = &tvf.argument_list;
        let declared = &tvf.function_call_signature.arguments;
        check_len! { self, "TvfScan",
        "column_list": tvf.column_list, "column_index_list": tvf.column_index_list }
        check_len! { self, "TvfScan",
        "argument_list": arguments, "signature arguments": tvf.signature.arguments }
        self.check_history_bounds(tvf);
        if let TableValuedFunctionIdentity::GraphExpand(call) = &tvf.tvf {
            let (width, schema) = (call.result_width(), tvf.signature.result_schema.len());
            report! { self, "TvfScan",
                LengthMismatch if width != schema =>
                    "GRAPH_EXPAND input columns has {width} entries and result_schema has {schema}";
            }
        }
        let may_omit_the_rest = matches!(tvf.tvf, TableValuedFunctionIdentity::Catalog(_))
            && declared.get(arguments.len()..).is_some_and(|rest| {
                rest.iter()
                    .all(|argument| argument.optional && argument.default_value.is_none())
            });
        if !may_omit_the_rest {
            check_len! { self, "TvfScan",
            "argument_list": arguments, "function_call_signature arguments": declared }
        }
        for (index, (argument, expected)) in
            arguments.iter().zip(&tvf.signature.arguments).enumerate()
        {
            match (argument, expected) {
                (TvfArgument::Omitted, ConcreteTvfArgument::Omitted) => {
                    let optional = declared
                        .get(index)
                        .is_some_and(|argument| argument.optional);
                    report! { self, "TvfScan",
                        TypeMismatch if !optional => "required argument {} is omitted", index + 1;
                    }
                }
                (TvfArgument::Expr(expr), ConcreteTvfArgument::Scalar { ty, literal_value }) => {
                    let value = match expr {
                        Expr::Literal { value, .. } => Some(value),
                        _ => None,
                    };
                    let same_value = match (literal_value, value) {
                        (Some(declared), Some(value)) => declared.equals(value),
                        (declared, value) => declared.is_none() && value.is_none(),
                    };
                    report! { self, "TvfScan",
                        TypeMismatch if expr.ty() != ty =>
                            "argument has type {}, signature argument has type {ty}", expr.ty();
                        LiteralValueMismatch if !same_value =>
                            "the concrete signature carries {literal_value:?}, the argument \
                             expression carries {value:?}";
                    }
                }
                (TvfArgument::Relation(relation), ConcreteTvfArgument::Relation(schema)) => {
                    let columns = &relation.argument_column_list;
                    check_len! { self, "TvfScan",
                    "argument_column_list": columns, "concrete relation schema": schema }
                    for (column, expected) in columns.iter().zip(schema) {
                        report! { self, "TvfScan",
                            TypeMismatch if column.ty != *expected.ty() =>
                                "relation argument column {} has type {}, the concrete signature \
                                 says {}", column.name, column.ty, expected.ty();
                        }
                    }
                    let produced = IdSet::of(relation.scan.column_list());
                    for column in columns {
                        report! { self, "TvfScan",
                            ColumnNotVisible if !produced.contains(column.id) =>
                                "relation argument column #{} is not produced by the argument's \
                                 own scan", column.id;
                        }
                    }
                }
                (TvfArgument::Model(_), ConcreteTvfArgument::Model)
                | (TvfArgument::Connection(_), ConcreteTvfArgument::Connection)
                | (TvfArgument::Descriptor(_), ConcreteTvfArgument::Descriptor) => {}
                (argument, expected) => report! { self, "TvfScan",
                    TypeMismatch => "a {} argument is declared as a {} argument",
                        argument.kind_name(), expected.slot_name();
                },
            }
        }
        for descriptor in arguments.iter().filter_map(TvfArgument::as_descriptor) {
            let columns = &descriptor.descriptor_column_list;
            if columns.is_empty() {
                continue;
            }
            check_len! { self, "TvfScan", "descriptor_column_list": columns,
            "descriptor_column_name_list": descriptor.descriptor_column_name_list }
            let mut relations = arguments.iter().filter_map(TvfArgument::as_relation);
            let described = relations.any(|relation| {
                let passed = IdSet::of(&relation.argument_column_list);
                columns.iter().all(|column| passed.contains(column.id))
            });
            report! { self, "TvfScan",
                ColumnNotVisible if !described =>
                    "a descriptor argument names a resolved column that no relation argument of \
                     the same call projects";
            }
        }
        for (column, &index) in tvf.column_list.iter().zip(&tvf.column_index_list) {
            self.check_type("TvfScan", column);
            match tvf.signature.result_schema.get(index) {
                Some(expected) => report! { self, "TvfScan",
                    TypeMismatch if *expected.ty() != column.ty =>
                        "column #{} has type {}, signature column {index} has type {}",
                        column.id, column.ty, expected.ty();
                    TableIndexMismatch if *expected.name() != *column.name =>
                        "column #{} is named {}, signature column {index} is named {}",
                        column.id, column.name, expected.name();
                },
                None => report! { self, "TvfScan",
                    TableIndexMismatch => "column index {index} is outside the result schema";
                },
            }
        }
    }

    fn check_relation_argument_scan(&mut self, s: &RelationArgumentScan) {
        self.check_types("RelationArgumentScan", &s.column_list);
        report! { self, "RelationArgumentScan",
            LengthMismatch if s.name.is_empty() => "the relation argument has no name";
            ValueTableShape if s.is_value_table && s.column_list.len() != 1 =>
                "a value-table relation argument has exactly one column; this one has {}",
                s.column_list.len();
        }
    }

    fn check_array_scan(&mut self, s: &ArrayScan) {
        report! { self, "ArrayScan",
            LengthMismatch if s.array_expr_list.len() != 1 =>
                "array_expr_list has {} entries, but UNNEST requires exactly one",
                s.array_expr_list.len();
        }
        check_len! { self, "ArrayScan",
        "array_expr_list": s.array_expr_list, "element_column_list": s.element_column_list }
        for (expr, column) in s.array_expr_list.iter().zip(&s.element_column_list) {
            match expr.ty().array_element() {
                Some(element) => {
                    self.check_column_type("ArrayScan", "element column", column, element);
                }
                None => report! { self, "ArrayScan",
                    TypeMismatch => "array_expr_list entry has type {}, not an ARRAY", expr.ty();
                },
            }
        }
        if let Some(offset) = &s.array_offset_column {
            self.check_column_type("ArrayScan", "array_offset_column", offset, &Type::Int64);
        }
        if let Some(join_expr) = &s.join_expr {
            self.check_expr_type("ArrayScan", "join_expr", join_expr, &Type::Bool);
        }
        let input = s.input.as_deref().map_or_default(Scan::column_list);
        let unnested = s.element_column_list.iter().chain(&s.array_offset_column);
        let exposed = IdSet::of(input.iter().chain(unnested));
        self.check_exposed("ArrayScan", &s.column_list, &exposed);
    }

    fn check_sample_scan(&mut self, s: &SampleScan, input: &IdSet) {
        let partitionable = s.unit == SampleUnit::Rows && s.method.eq_ignore_case("reservoir");
        report! { self, "SampleScan",
            LengthMismatch if s.method.is_empty() => "method is empty";
            TypeMismatch if s.method.bytes().any(|byte| byte.is_ascii_uppercase()) =>
                "method is not lower-case";
            TypeMismatch if !s.partition_by_list.is_empty() && !partitionable =>
                "partition_by_list requires method RESERVOIR and unit ROWS";
        }
        match s.unit {
            SampleUnit::Rows => self.check_sample_int64("size", &s.size),
            SampleUnit::Percent => self.check_sample_percent(&s.size),
        }
        if let Some(repeatable) = &s.repeatable_argument {
            self.check_sample_int64("repeatable_argument", repeatable);
        }
        if let Some(weight) = &s.weight_column {
            self.check_column_type("SampleScan", "weight_column", weight, &Type::Float64);
        }
        self.check_exposed("SampleScan", &s.column_list, &input.with(&s.weight_column));
    }

    fn check_sample_int64(&mut self, field: &str, expr: &Expr) {
        self.check_expr_type("SampleScan", field, expr, &Type::Int64);
        let value = match expr {
            Expr::Cast { expr: input, .. } => input,
            _ => expr,
        };
        report! { self, "SampleScan",
            TypeMismatch if !matches!(value, Expr::Literal { .. } | Expr::Parameter { .. }) =>
                "{field} is not a literal, parameter, or permitted cast";
            TypeMismatch if matches!(expr, Expr::Literal { value: Value::Null, .. }) =>
                "{field} is NULL";
            TypeMismatch if matches!(expr, Expr::Literal { value: Value::Int64(..0), .. }) =>
                "{field} is negative";
        }
    }

    fn check_sample_percent(&mut self, size: &Expr) {
        let in_range = match size {
            Expr::Literal { value, .. } => match value {
                Value::Int64(value) => (0..=100).contains(value),
                Value::Float64(value) => (0.0..=100.0).contains(value),
                _ => false,
            },
            _ => true,
        };
        report! { self, "SampleScan",
            TypeMismatch if !matches!(size, Expr::Literal { .. } | Expr::Parameter { .. }) =>
                "PERCENT size is not a literal or parameter";
            TypeMismatch if !matches!(size.ty(), Type::Int64 | Type::Float64) =>
                "PERCENT size has type {}, not INT64 or FLOAT64", size.ty();
            TypeMismatch if !in_range => "PERCENT size is outside [0, 100]";
        }
    }

    fn check_analytic_scan(&mut self, s: &AnalyticScan, input: &IdSet) {
        let groups = &s.function_group_list;
        let computed = groups
            .iter()
            .flat_map(|group| &group.analytic_function_list);
        let exposed = input.with(computed.map(|computed| &computed.column));
        self.check_exposed("AnalyticScan", &s.column_list, &exposed);
        report! { self, "AnalyticScan",
            LengthMismatch if groups.is_empty() => "function_group_list is empty";
        }
        for group in groups {
            report! { self, "AnalyticFunctionGroup",
                LengthMismatch if group.analytic_function_list.is_empty() =>
                    "analytic_function_list is empty";
            }
        }
    }

    fn check_match_recognize_scan(&mut self, s: &MatchRecognizeScan, input: &IdSet) {
        const NODE: &str = "MatchRecognizeScan";
        let groups = &s.analytic_function_group_list;
        report! { self, NODE,
            LengthMismatch if groups.len() != 1 =>
                "analytic_function_group_list has {} entries, expected exactly one", groups.len();
        }
        let (number, row_number) = (&s.match_number_column, &s.match_row_number_column);
        self.check_column_type(NODE, "match_number_column", number, &Type::Int64);
        self.check_column_type(NODE, "match_row_number_column", row_number, &Type::Int64);
        self.check_column_type(
            NODE,
            "classifier_column",
            &s.classifier_column,
            &Type::String,
        );
        let partitions = groups
            .iter()
            .filter_map(|group| group.partition_by.as_ref());
        let partition_keys = partitions.flat_map(|partition| &partition.partition_by_list);
        for key in partition_keys.clone() {
            report! { self, NODE,
                ColumnNotProduced if !input.contains(key.column.id) =>
                    "partitions by {}, which its input does not produce", Named(&key.column);
            }
        }
        let orders = groups.iter().filter_map(|group| group.order_by.as_ref());
        for item in orders.flat_map(|order| &order.order_by_item_list) {
            let key = &item.column_ref;
            report! { self, NODE,
                ColumnNotProduced if !key.is_correlated && !input.contains(key.column.id) =>
                    "orders by {}, which its input does not produce", Named(&key.column);
            }
        }
        let measures = s
            .measure_group_list
            .iter()
            .flat_map(|group| &group.aggregate_list);
        let exposed = IdSet::of(s.function_columns())
            .with(partition_keys.map(|key| &key.column))
            .with(measures.map(|measure| &measure.column));
        self.check_exposed(NODE, &s.column_list, &exposed);
    }

    fn check_order_by_scan(&mut self, s: &OrderByScan, input: &IdSet) {
        self.check_exposed("OrderByScan", &s.column_list, input);
        for item in &s.items {
            self.check_order_by_item(item);
            let KeyColumnRef {
                column,
                is_correlated,
            } = &item.column_ref;
            report! { self, "OrderByItem",
                ColumnNotVisible if *is_correlated =>
                    "sort key {} is correlated, but ORDER BY computes an outer key into a local \
                     column", Named(column);
                ColumnNotVisible if !is_correlated && !input.contains(column.id) =>
                    "sort key {} is not produced by the scan being ordered", Named(column);
            }
        }
    }

    pub(super) fn check_order_by_item(&mut self, item: &OrderByItem) {
        let column = &item.column_ref.column;
        self.check_type("OrderByItem", column);
        self.check_collation("OrderByItem", &column.ty, &item.collation);
    }

    fn check_set_operation_item(
        &mut self,
        item: &SetOperationItem,
        mapping: &str,
        not_produced: &str,
    ) {
        let produced = IdSet::of(item.scan.column_list());
        for column in &item.output_column_list {
            self.check_type("SetOperationItem", column);
            report! { self, "SetOperationItem",
                ColumnNotVisible if !produced.contains(column.id) =>
                    "{mapping} maps output column {}, {not_produced}", Named(column);
            }
        }
    }

    fn check_recursive_scan(&mut self, s: &RecursiveScan) {
        for (name, item) in [
            ("non_recursive_term", &s.non_recursive_term),
            ("recursive_term", &s.recursive_term),
        ] {
            check_len! { self, "RecursiveScan", "data column_list": s.column_list,
            "{name}.output_column_list": item.output_column_list }
            self.check_set_operation_item(item, name, "which its scan does not produce");
            let columns = s.column_list.iter().zip(&item.output_column_list);
            for (index, (output, input)) in columns.enumerate() {
                report! { self, "RecursiveScan",
                    TypeMismatch if output.ty != input.ty || output.collation != input.collation =>
                        "{name}.output_column_list[{index}] does not match the type and collation \
                         of data column_list[{index}]";
                }
            }
        }
    }

    fn check_recursive_reference(&mut self, s: &RecursiveRefScan, scan: Option<&RecursiveScan>) {
        let Some(scan) = scan else {
            report! { self, "RecursiveRefScan",
                BadRecursiveReference => "appears outside a recursive term";
            }
            return;
        };
        report! { self, "RecursiveRefScan",
            BadRecursiveReference if s.column_list.len() != scan.column_list.len() =>
                "exposes {} column(s) where the recursive scan has {} data column(s)",
                s.column_list.len(), scan.column_list.len();
        }
        for (actual, expected) in s.column_list.iter().zip(&scan.column_list) {
            report! { self, "RecursiveRefScan",
                InconsistentColumnType if actual.ty != expected.ty =>
                    "column {} has type {} where recursive column #{} has type {}",
                    Named(actual), actual.ty, expected.id, expected.ty;
            }
        }
    }

    fn check_with_ref_scan(&mut self, s: &WithRefScan) {
        let name = &s.with_query_name;
        let Some(&columns) = self.with_entries.get(name.as_str()) else {
            report! { self, "WithRefScan", BadWithReference => "names no WITH entry: {name}" }
            return;
        };
        report! { self, "WithRefScan",
            BadWithReference if columns.len() != s.column_list.len() =>
                "{name} exposes {} column(s) where its entry's subquery exposes {}",
                s.column_list.len(), columns.len();
        }
        for (index, (reference, source)) in s.column_list.iter().zip(columns).enumerate() {
            report! { self, "WithRefScan",
                InconsistentColumnType if !reference.ty.equals(&source.ty) =>
                    "{name} column {index} has type {} but its entry produces {}",
                    reference.ty, source.ty;
                InconsistentColumnCollation if reference.collation != source.collation =>
                    "{name} column {index} has a different collation from its entry";
            }
        }
    }

    /// The input column an expression of a `PIVOT` or `UNPIVOT` refers to.
    fn input_column<'a>(
        &mut self,
        node: &'static str,
        field: &str,
        expr: &'a Expr,
        input: &IdSet,
    ) -> Option<&'a ResolvedColumn> {
        let Expr::ColumnRef { column, .. } = expr else {
            report! { self, node, TypeMismatch => "{field} is not a ColumnRef" }
            return None;
        };
        let produced = input.contains(column.id);
        report! { self, node,
            ColumnNotVisible if !produced =>
                "{field} #{} is not produced by the input scan", column.id;
        }
        produced.then_some(column)
    }

    /// Checks that `output` is `input` passed through under a new id.
    fn check_renamed(
        &mut self,
        node: &'static str,
        output: &ResolvedColumn,
        input: &ResolvedColumn,
    ) {
        report! { self, node,
            TypeMismatch if output.ty != input.ty =>
                "output #{} has type {}, but input #{} has type {}",
                output.id, output.ty, input.id, input.ty;
            InconsistentColumnCollation if output.collation != input.collation =>
                "output #{} has collation {:?}, but input #{} has {:?}",
                output.id, output.collation, input.id, input.collation;
        }
    }

    fn check_pivot_scan(&mut self, s: &PivotScan, input: &IdSet) {
        for key in &s.group_by_list {
            let column = self.input_column("PivotScan", "group_by_list", &key.expr, input);
            if let Some(column) = column {
                self.check_renamed("PivotScan", &key.column, column);
            }
        }
        for pivot in &s.pivot_expr_list {
            report! { self, "PivotScan",
                MisplacedAggregate if pivot.expr.as_aggregate_call().is_none() =>
                    "pivot_expr_list entry is not an AggregateFunctionCall";
            }
        }
        let for_type = s.for_expr.expr.ty();
        for value in &s.pivot_value_list {
            self.check_expr_type("PivotScan", "pivot value", &value.expr, for_type);
        }
        let mut pairs = Vec::new();
        for pivoted in &s.pivot_column_list {
            let (expr, value) = (pivoted.pivot_expr_index, pivoted.pivot_value_index);
            report! { self, "PivotColumn",
                LengthMismatch if value >= s.pivot_value_list.len() =>
                    "pivot value index {value} is out of range";
                LengthMismatch if pairs.contains(&(expr, value)) =>
                    "duplicate expression/value indexes ({expr}, {value})";
            }
            pairs.push((expr, value));
            let column = &pivoted.column;
            match s.pivot_expr_list.get(expr) {
                Some(pivot) => report! { self, "PivotColumn",
                    TypeMismatch if column.ty != *pivot.expr.ty() =>
                        "output #{} has type {}, but pivot expression {expr} has type {}",
                        column.id, column.ty, pivot.expr.ty();
                },
                None => report! { self, "PivotColumn",
                    LengthMismatch => "pivot expression index {expr} is out of range";
                },
            }
        }
        let keys = s.group_by_list.iter().map(|key| &key.column);
        let pivoted = s.pivot_column_list.iter().map(|pivoted| &pivoted.column);
        self.check_exposed("PivotScan", &s.column_list, &IdSet::of(keys.chain(pivoted)));
    }

    fn check_unpivot_scan(&mut self, s: &UnpivotScan, input: &IdSet) {
        const NODE: &str = "UnpivotScan";
        let mut projected = IdSet::default();
        for computed in &s.projected_input_column_list {
            let field = "projected_input_column_list";
            if let Some(column) = self.input_column(NODE, field, &computed.expr, input) {
                self.check_renamed(NODE, &computed.column, column);
                projected.insert(column.id);
            }
        }
        check_len! { self, NODE,
        "label_list": s.label_list, "unpivot_arg_list": s.unpivot_arg_list }
        report! { self, NODE,
            TypeMismatch if !matches!(s.label_column.ty, Type::String | Type::Int64) =>
                "label column has type {}, not STRING or INT64", s.label_column.ty;
        }
        for label in &s.label_list {
            self.check_expr_type(NODE, "label", label, &s.label_column.ty);
            report! { self, NODE,
                TypeMismatch if !matches!(label, Expr::Literal { .. }) =>
                    "label_list entry is not a Literal";
            }
        }
        let mut unpivoted = IdSet::default();
        for arg in &s.unpivot_arg_list {
            check_len! { self, "UnpivotArg",
            "column_list": arg.column_list, "value_column_list": s.value_column_list }
            for (index, expr) in arg.column_list.iter().enumerate() {
                let Some(column) = self.input_column("UnpivotArg", "column_list", expr, input)
                else {
                    continue;
                };
                report! { self, "UnpivotArg",
                    LengthMismatch if !unpivoted.insert(column.id) =>
                        "input column #{} is repeated", column.id;
                    ColumnNotVisible if projected.contains(column.id) =>
                        "input column #{} is also projected through", column.id;
                }
                if let Some(value) = s.value_column_list.get(index) {
                    self.check_renamed("UnpivotArg", value, column);
                }
            }
        }
        let projected = s.projected_input_column_list.iter().map(|cc| &cc.column);
        let columns = projected
            .chain(&s.value_column_list)
            .chain(iter::once(&s.label_column));
        self.check_exposed(NODE, &s.column_list, &IdSet::of(columns.clone()));
        let ids: Vec<usize> = columns.map(|column| column.id).collect();
        let positions = s.column_list.iter();
        let positions = positions.filter_map(|column| ids.iter().position(|id| *id == column.id));
        report! { self, NODE,
            LengthMismatch if !positions.is_sorted_by(|before, after| before < after) =>
                "column_list does not retain projected/value/label order";
        }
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
    fn a_table_snapshot_the_bigquery_layer_never_builds_is_reported() {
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

use super::{ColumnName, IdSet, Scope, Validator};
use crate::bigquery::time_travel::unsupported_snapshot_expression;
use crate::catalog::{GraphNodeTableReference, GraphPropertyValue};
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
                self.check_expr_type("predicate", &s.predicate, &Type::Bool);
                self.check_exposed(&s.column_list, &visible);
            }
            Scan::Project(s) => {
                visible = IdSet::of(s.input.column_list());
                let exposed = visible.with(s.exprs.iter().map(|computed| &computed.column));
                self.check_exposed(&s.column_list, &exposed);
            }
            Scan::Aggregate(s) => self.check_aggregate(&s.base),
            Scan::DifferentialPrivacyAggregate(s) => {
                self.check_aggregate(&s.base);
            }
            Scan::AggregationThresholdAggregate(s) => {
                self.check_aggregate(&s.base);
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
                self.check_expr_type("limit", &s.limit, &Type::Int64);
                if let Some(offset) = &s.offset {
                    self.check_expr_type("offset", offset, &Type::Int64);
                }
                let input = IdSet::of(s.input.column_list());
                self.check_exposed(&s.column_list, &input);
            }
            Scan::Join(s) => {
                visible = IdSet::of(s.left.column_list().iter().chain(s.right.column_list()));
                if let Some(condition) = &s.join_expr {
                    self.check_expr_type("join_expr", condition, &Type::Bool);
                }
                self.check_exposed(&s.column_list, &visible);
            }
            Scan::SetOperation(s) => {
                for (at, item) in s.input_item_list.iter().enumerate() {
                    check_len! { self,
                        "column_list": s.column_list,
                        "input_item_list[{at}].output_column_list": item.output_column_list
                    }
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
                self.check_types(&s.column_list);
            }
            Scan::With(s) => {
                let produced = IdSet::of(s.query.column_list());
                self.check_exposed(&s.column_list, &produced);
            }
            Scan::WithRef(s) => self.check_with_ref_scan(s),
            Scan::GraphRef(s) => {
                self.check_graph_reference(s, scope.graph_input);
                self.check_types(&s.column_list);
            }
            Scan::GraphPattern(s) => visible = self.check_graph_pattern_scan(s),
            Scan::GraphNode(s) => {
                visible = IdSet::of(&s.column_list);
                let tables = s.target_element_table_list.iter();
                self.check_graph_element_scan(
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
                    self.check_exposed(&s.column_list, &produced);
                }
                None => report! { self, "scan_list is empty" },
            },
            Scan::GraphTable(s) => {
                visible = IdSet::of(s.input_scan.column_list());
                self.check_graph_table_scan(s, &visible);
            }
            Scan::GraphCall(s) => self.check_graph_call_scan(s, scope),
        }
        visible
    }

    pub(super) fn check_snapshot(&mut self, expr: &Expr) {
        self.check_expr_type("for_system_time_expr", expr, &Type::Timestamp);
        report! { self,
            if unsupported_snapshot_expression(expr).is_some() =>
                "a FOR SYSTEM_TIME AS OF expression BigQuery cannot evaluate";
        }
    }

    pub(super) fn check_table_scan(&mut self, t: &TableScan) {
        if let Some(expr) = &t.for_system_time_expr {
            self.check_snapshot(expr);
        }
        check_len! { self, "column_list": t.column_list, "column_index_list": t.column_index_list }
        let catalog = t.table.columns();
        for (c, &at) in t.column_list.iter().zip(&t.column_index_list) {
            let Some(declared) = catalog.get(at) else {
                report! { self,
                    "{} has catalog ordinal {at}, past the end of {}'s {} column(s)",
                        ColumnName(c), t.table.name(), catalog.len();
                }
                continue;
            };
            report! { self,
                if *declared.name != *c.name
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
        report! { self,
            if reads_history && tvf.history_bounds.is_none() =>
                "history bounds are absent on a call that reads change history";
            if !reads_history && tvf.history_bounds.is_some() =>
                "history bounds are present on a call that does not read change history";
        }
        if let Some(bounds) = tvf.history_bounds {
            report! { self,
                if bounds.input != HistoryInput::NotABaseTable && !reads_a_table =>
                    "a history call whose input is a {:?} does not read a table scan", bounds.input;
            }
        }
    }

    fn check_graph_expansion(&mut self, call: &GraphExpandCall, result_width: usize) {
        let mut parts = vec![(call.node_table.element(), &call.values)];
        if let Some(joined) = &call.joined {
            parts.push((joined.edge_table.element(), &joined.edge_values));
            parts.push((joined.node_table.element(), &joined.values));
            let edge = &joined.edge_table;
            let ends = [edge.source(), edge.destination()].map(GraphNodeTableReference::node_table);
            let is_between = |from, to| Arc::ptr_eq(ends[0], from) && Arc::ptr_eq(ends[1], to);
            let (from, to) = (&call.node_table, &joined.node_table);
            report! { self,
                if !is_between(from, to) && !is_between(to, from) =>
                    "GRAPH_EXPAND joins {} to {} over the edge table {}, which joins other tables",
                    from.name(), to.name(), edge.name();
            }
        }
        let mut width = 0;
        for (element, values) in parts {
            width += values.len();
            let columns = element.input_table().columns().len();
            for value in values {
                report! { self,
                    if matches!(value, GraphPropertyValue::InputColumn(index) if *index >= columns) =>
                        "GRAPH_EXPAND reads {value:?} of {}, which has {columns}", element.name();
                }
            }
        }
        report! { self,
            if width != result_width =>
                "GRAPH_EXPAND input columns has {width} entries and result_schema has {result_width}";
        }
    }

    fn check_tvf_scan(&mut self, tvf: &TvfScan) {
        let arguments = &tvf.argument_list;
        let declared = &tvf.function_call_signature.arguments;
        check_len! { self,
            "column_list": tvf.column_list,
            "column_index_list": tvf.column_index_list
        }
        check_len! { self,
            "argument_list": arguments,
            "signature arguments": tvf.signature.arguments
        }
        self.check_history_bounds(tvf);
        if let TableValuedFunctionIdentity::GraphExpand(call) = &tvf.tvf {
            self.check_graph_expansion(call, tvf.signature.result_schema.len());
        }
        let may_omit_the_rest = matches!(tvf.tvf, TableValuedFunctionIdentity::Catalog(_))
            && declared.get(arguments.len()..).is_some_and(|rest| {
                rest.iter()
                    .all(|argument| argument.optional && argument.default_value.is_none())
            });
        if !may_omit_the_rest {
            check_len! { self,
                "argument_list": arguments,
                "function_call_signature arguments": declared
            }
        }
        for (index, (argument, expected)) in
            arguments.iter().zip(&tvf.signature.arguments).enumerate()
        {
            match (argument, expected) {
                (TvfArgument::Omitted, ConcreteTvfArgument::Omitted) => {
                    let optional = declared
                        .get(index)
                        .is_some_and(|argument| argument.optional);
                    report! { self, if !optional => "required argument {} is omitted", index + 1 }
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
                    report! { self,
                        if expr.ty() != ty =>
                            "argument has type {}, signature argument has type {ty}", expr.ty();
                        if !same_value =>
                            "the concrete signature carries {literal_value:?}, the argument \
                             expression carries {value:?}";
                    }
                }
                (TvfArgument::Relation(relation), ConcreteTvfArgument::Relation(schema)) => {
                    let columns = &relation.argument_column_list;
                    check_len! { self,
                        "argument_column_list": columns,
                        "concrete relation schema": schema
                    }
                    for (column, expected) in columns.iter().zip(schema) {
                        report! { self,
                            if column.ty != *expected.ty() =>
                                "relation argument column {} has type {}, the concrete signature \
                                 says {}", column.name, column.ty, expected.ty();
                        }
                    }
                    let produced = IdSet::of(relation.scan.column_list());
                    for column in columns {
                        report! { self,
                            if !produced.contains(column.id) =>
                                "relation argument column #{} is not produced by the argument's \
                                 own scan", column.id;
                        }
                    }
                }
                (TvfArgument::Model(_), ConcreteTvfArgument::Model)
                | (TvfArgument::Connection(_), ConcreteTvfArgument::Connection)
                | (TvfArgument::Descriptor(_), ConcreteTvfArgument::Descriptor) => {}
                (argument, expected) => report! { self,
                    "a {} argument is declared as a {} argument",
                        argument.kind_name(), expected.slot_name();
                },
            }
        }
        for argument in arguments {
            let TvfArgument::Descriptor(descriptor) = argument else {
                continue;
            };
            let columns = &descriptor.descriptor_column_list;
            if columns.is_empty() {
                continue;
            }
            check_len! { self,
                "descriptor_column_list": columns,
                "descriptor_column_name_list": descriptor.descriptor_column_name_list
            }
            let mut relations = arguments.iter().filter_map(TvfArgument::as_relation);
            let described = relations.any(|relation| {
                let passed = IdSet::of(&relation.argument_column_list);
                columns.iter().all(|column| passed.contains(column.id))
            });
            report! { self,
                if !described =>
                    "a descriptor argument names a resolved column that no relation argument of \
                     the same call projects";
            }
        }
        for (column, &index) in tvf.column_list.iter().zip(&tvf.column_index_list) {
            self.check_type(column);
            match tvf.signature.result_schema.get(index) {
                Some(expected) => report! { self,
                    if *expected.ty() != column.ty =>
                        "column #{} has type {}, signature column {index} has type {}",
                        column.id, column.ty, expected.ty();
                    if *expected.name() != *column.name =>
                        "column #{} is named {}, signature column {index} is named {}",
                        column.id, column.name, expected.name();
                },
                None => report! { self, "column index {index} is outside the result schema" },
            }
        }
    }

    fn check_relation_argument_scan(&mut self, s: &RelationArgumentScan) {
        self.check_types(&s.column_list);
        report! { self,
            if s.name.is_empty() => "the relation argument has no name";
            if s.is_value_table && s.column_list.len() != 1 =>
                "a value-table relation argument has exactly one column; this one has {}",
                s.column_list.len();
        }
    }

    fn check_array_scan(&mut self, s: &ArrayScan) {
        report! { self,
            if s.array_expr_list.len() != 1 =>
                "array_expr_list has {} entries, but UNNEST requires exactly one",
                s.array_expr_list.len();
        }
        check_len! { self,
            "array_expr_list": s.array_expr_list,
            "element_column_list": s.element_column_list
        }
        for (expr, column) in s.array_expr_list.iter().zip(&s.element_column_list) {
            match expr.ty().array_element() {
                Some(element) => {
                    self.check_column_type("element column", column, element);
                }
                None => report! { self,
                    "array_expr_list entry has type {}, not an ARRAY", expr.ty();
                },
            }
        }
        if let Some(offset) = &s.array_offset_column {
            self.check_column_type("array_offset_column", offset, &Type::Int64);
        }
        if let Some(join_expr) = &s.join_expr {
            self.check_expr_type("join_expr", join_expr, &Type::Bool);
        }
        let input = s.input.as_deref().map_or_default(Scan::column_list);
        let unnested = s.element_column_list.iter().chain(&s.array_offset_column);
        let exposed = IdSet::of(input.iter().chain(unnested));
        self.check_exposed(&s.column_list, &exposed);
    }

    fn check_sample_scan(&mut self, s: &SampleScan, input: &IdSet) {
        report! { self,
            if s.method.is_empty() => "method is empty";
            if s.method.bytes().any(|byte| byte.is_ascii_uppercase()) => "method is not lower-case";
        }
        match s.unit {
            SampleUnit::Rows => self.check_sample_int64("size", &s.size),
            SampleUnit::Percent => self.check_sample_percent(&s.size),
        }
        if let Some(repeatable) = &s.repeatable_argument {
            self.check_sample_int64("repeatable_argument", repeatable);
        }
        if let Some(weight) = &s.weight_column {
            self.check_column_type("weight_column", weight, &Type::Float64);
        }
        self.check_exposed(&s.column_list, &input.with(&s.weight_column));
    }

    fn check_sample_int64(&mut self, field: &str, expr: &Expr) {
        self.check_expr_type(field, expr, &Type::Int64);
        let value = match expr {
            Expr::Cast { expr: input, .. } => input,
            _ => expr,
        };
        report! { self,
            if !matches!(value, Expr::Literal { .. } | Expr::Parameter { .. }) =>
                "{field} is not a literal, parameter, or permitted cast";
            if matches!(expr, Expr::Literal { value: Value::Null, .. }) => "{field} is NULL";
            if matches!(expr, Expr::Literal { value: Value::Int64(..0), .. }) =>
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
        report! { self,
            if !matches!(size, Expr::Literal { .. } | Expr::Parameter { .. }) =>
                "PERCENT size is not a literal or parameter";
            if !matches!(size.ty(), Type::Int64 | Type::Float64) =>
                "PERCENT size has type {}, not INT64 or FLOAT64", size.ty();
            if !in_range => "PERCENT size is outside [0, 100]";
        }
    }

    fn check_analytic_scan(&mut self, s: &AnalyticScan, input: &IdSet) {
        let groups = &s.function_group_list;
        let computed = groups
            .iter()
            .flat_map(|group| &group.analytic_function_list);
        let exposed = input.with(computed.map(|computed| &computed.column));
        self.check_exposed(&s.column_list, &exposed);
        report! { self, if groups.is_empty() => "function_group_list is empty" }
        for group in groups {
            report! { self,
                if group.analytic_function_list.is_empty() => "analytic_function_list is empty";
            }
        }
    }

    fn check_match_recognize_scan(&mut self, s: &MatchRecognizeScan, input: &IdSet) {
        let groups = &s.analytic_function_group_list;
        report! { self,
            if groups.len() != 1 =>
                "analytic_function_group_list has {} entries, expected exactly one", groups.len();
        }
        let (number, row_number) = (&s.match_number_column, &s.match_row_number_column);
        self.check_column_type("match_number_column", number, &Type::Int64);
        self.check_column_type("match_row_number_column", row_number, &Type::Int64);
        self.check_column_type("classifier_column", &s.classifier_column, &Type::String);
        let partitions = groups
            .iter()
            .filter_map(|group| group.partition_by.as_ref());
        let partition_keys = partitions.flat_map(|partition| &partition.partition_by_list);
        for key in partition_keys.clone() {
            report! { self,
                if !input.contains(key.column.id) =>
                    "partitions by {}, which its input does not produce", ColumnName(&key.column);
            }
        }
        let orders = groups.iter().filter_map(|group| group.order_by.as_ref());
        for item in orders.flat_map(|order| &order.order_by_item_list) {
            let key = &item.column_ref;
            report! { self,
                if !key.is_correlated && !input.contains(key.column.id) =>
                    "orders by {}, which its input does not produce", ColumnName(&key.column);
            }
        }
        let measures = s
            .measure_group_list
            .iter()
            .flat_map(|group| &group.aggregate_list);
        let exposed = IdSet::of(s.function_columns())
            .with(partition_keys.map(|key| &key.column))
            .with(measures.map(|measure| &measure.column));
        self.check_exposed(&s.column_list, &exposed);
    }

    fn check_order_by_scan(&mut self, s: &OrderByScan, input: &IdSet) {
        self.check_exposed(&s.column_list, input);
        for item in &s.items {
            self.check_order_by_item(item);
            let KeyColumnRef {
                column,
                is_correlated,
            } = &item.column_ref;
            report! { self,
                if *is_correlated =>
                    "sort key {} is correlated, but ORDER BY computes an outer key into a local \
                     column", ColumnName(column);
                if !is_correlated && !input.contains(column.id) =>
                    "sort key {} is not produced by the scan being ordered", ColumnName(column);
            }
        }
    }

    pub(super) fn check_order_by_item(&mut self, item: &OrderByItem) {
        let column = &item.column_ref.column;
        self.check_type(column);
        self.check_collation(&column.ty, &item.collation);
    }

    fn check_set_operation_item(
        &mut self,
        item: &SetOperationItem,
        mapping: &str,
        not_produced: &str,
    ) {
        let produced = IdSet::of(item.scan.column_list());
        for column in &item.output_column_list {
            self.check_type(column);
            report! { self,
                if !produced.contains(column.id) =>
                    "{mapping} maps output column {}, {not_produced}", ColumnName(column);
            }
        }
    }

    fn check_recursive_scan(&mut self, s: &RecursiveScan) {
        for (name, item) in [
            ("non_recursive_term", &s.non_recursive_term),
            ("recursive_term", &s.recursive_term),
        ] {
            check_len! { self,
                "data column_list": s.column_list,
                "{name}.output_column_list": item.output_column_list
            }
            self.check_set_operation_item(item, name, "which its scan does not produce");
            let columns = s.column_list.iter().zip(&item.output_column_list);
            for (index, (output, input)) in columns.enumerate() {
                report! { self,
                    if output.ty != input.ty || output.collation != input.collation =>
                        "{name}.output_column_list[{index}] does not match the type and collation \
                         of data column_list[{index}]";
                }
            }
        }
    }

    fn check_recursive_reference(&mut self, s: &RecursiveRefScan, scan: Option<&RecursiveScan>) {
        let Some(scan) = scan else {
            report! { self, "appears outside a recursive term" }
            return;
        };
        report! { self,
            if s.column_list.len() != scan.column_list.len() =>
                "exposes {} column(s) where the recursive scan has {} data column(s)",
                s.column_list.len(), scan.column_list.len();
        }
        for (actual, expected) in s.column_list.iter().zip(&scan.column_list) {
            report! { self,
                if actual.ty != expected.ty =>
                    "column {} has type {} where recursive column #{} has type {}",
                    ColumnName(actual), actual.ty, expected.id, expected.ty;
            }
        }
    }

    fn check_with_ref_scan(&mut self, s: &WithRefScan) {
        let name = &s.with_query_name;
        let Some(&columns) = self.with_entries.get(name.as_str()) else {
            report! { self, "names no WITH entry: {name}" }
            return;
        };
        report! { self,
            if columns.len() != s.column_list.len() =>
                "{name} exposes {} column(s) where its entry's subquery exposes {}",
                s.column_list.len(), columns.len();
        }
        for (index, (reference, source)) in s.column_list.iter().zip(columns).enumerate() {
            report! { self,
                if !reference.ty.equals(&source.ty) =>
                    "{name} column {index} has type {} but its entry produces {}",
                    reference.ty, source.ty;
                if reference.collation != source.collation =>
                    "{name} column {index} has a different collation from its entry";
            }
        }
    }

    /// The input column an expression of a `PIVOT` or `UNPIVOT` refers to.
    fn input_column<'a>(
        &mut self,
        field: &str,
        expr: &'a Expr,
        input: &IdSet,
    ) -> Option<&'a ResolvedColumn> {
        let Expr::ColumnRef { column, .. } = expr else {
            report! { self, "{field} is not a ColumnRef" }
            return None;
        };
        let produced = input.contains(column.id);
        report! { self, if !produced => "{field} #{} is not produced by the input scan", column.id }
        produced.then_some(column)
    }

    /// Checks that `output` is `input` passed through under a new id.
    fn check_renamed(&mut self, output: &ResolvedColumn, input: &ResolvedColumn) {
        report! { self,
            if output.ty != input.ty =>
                "output #{} has type {}, but input #{} has type {}",
                output.id, output.ty, input.id, input.ty;
            if output.collation != input.collation =>
                "output #{} has collation {:?}, but input #{} has {:?}",
                output.id, output.collation, input.id, input.collation;
        }
    }

    fn check_pivot_scan(&mut self, s: &PivotScan, input: &IdSet) {
        for key in &s.group_by_list {
            let column = self.input_column("group_by_list", &key.expr, input);
            if let Some(column) = column {
                self.check_renamed(&key.column, column);
            }
        }
        for pivot in &s.pivot_expr_list {
            report! { self,
                if pivot.expr.as_aggregate_call().is_none() =>
                    "pivot_expr_list entry is not an AggregateFunctionCall";
            }
        }
        let for_type = s.for_expr.expr.ty();
        for value in &s.pivot_value_list {
            self.check_expr_type("pivot value", &value.expr, for_type);
        }
        let mut pairs = Vec::new();
        for pivoted in &s.pivot_column_list {
            let (expr, value) = (pivoted.pivot_expr_index, pivoted.pivot_value_index);
            report! { self,
                if value >= s.pivot_value_list.len() => "pivot value index {value} is out of range";
                if pairs.contains(&(expr, value)) =>
                    "duplicate expression/value indexes ({expr}, {value})";
            }
            pairs.push((expr, value));
            let column = &pivoted.column;
            match s.pivot_expr_list.get(expr) {
                Some(pivot) => report! { self,
                    if column.ty != *pivot.expr.ty() =>
                        "output #{} has type {}, but pivot expression {expr} has type {}",
                        column.id, column.ty, pivot.expr.ty();
                },
                None => report! { self, "pivot expression index {expr} is out of range" },
            }
        }
        let keys = s.group_by_list.iter().map(|key| &key.column);
        let pivoted = s.pivot_column_list.iter().map(|pivoted| &pivoted.column);
        self.check_exposed(&s.column_list, &IdSet::of(keys.chain(pivoted)));
    }

    fn check_unpivot_scan(&mut self, s: &UnpivotScan, input: &IdSet) {
        let mut projected = IdSet::default();
        for computed in &s.projected_input_column_list {
            let field = "projected_input_column_list";
            if let Some(column) = self.input_column(field, &computed.expr, input) {
                self.check_renamed(&computed.column, column);
                projected.insert(column.id);
            }
        }
        check_len! { self, "label_list": s.label_list, "unpivot_arg_list": s.unpivot_arg_list }
        report! { self,
            if !matches!(s.label_column.ty, Type::String | Type::Int64) =>
                "label column has type {}, not STRING or INT64", s.label_column.ty;
        }
        for label in &s.label_list {
            self.check_expr_type("label", label, &s.label_column.ty);
            report! { self,
                if !matches!(label, Expr::Literal { .. }) => "label_list entry is not a Literal";
            }
        }
        let mut unpivoted = IdSet::default();
        for arg in &s.unpivot_arg_list {
            check_len! { self,
                "column_list": arg.column_list,
                "value_column_list": s.value_column_list
            }
            for (index, expr) in arg.column_list.iter().enumerate() {
                let Some(column) = self.input_column("column_list", expr, input) else {
                    continue;
                };
                report! { self,
                    if !unpivoted.insert(column.id) => "input column #{} is repeated", column.id;
                    if projected.contains(column.id) =>
                        "input column #{} is also projected through", column.id;
                }
                if let Some(value) = s.value_column_list.get(index) {
                    self.check_renamed(value, column);
                }
            }
        }
        let projected = s.projected_input_column_list.iter().map(|cc| &cc.column);
        let columns = projected
            .chain(&s.value_column_list)
            .chain(iter::once(&s.label_column));
        self.check_exposed(&s.column_list, &IdSet::of(columns.clone()));
        let ids: Vec<usize> = columns.map(|column| column.id).collect();
        let positions = s.column_list.iter();
        let positions = positions.filter_map(|column| ids.iter().position(|id| *id == column.id));
        report! { self,
            if !positions.is_sorted_by(|before, after| before < after) =>
                "column_list does not retain projected/value/label order";
        }
    }
}

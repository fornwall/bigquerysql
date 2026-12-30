use super::{ColumnName, IdSet, Scope, Validator};
use crate::analyzer::tvf::declared_arguments;
use crate::ascii::{CaseInsensitiveName, same_names};
use crate::catalog::{Column, GraphElementTable, GraphPropertyValue};
use crate::resolved::GraphExpandValue;
use crate::resolved::*;
use crate::stable_sort;
use crate::types::{GraphElementKind, Type};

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

impl ArrayScan {
    /// The columns the scan defines for an element and its offset.
    pub(super) fn unnested_columns(&self) -> impl Iterator<Item = &ResolvedColumn> {
        [&self.element_column]
            .into_iter()
            .chain(&self.array_offset_column)
    }
}

fn computed_columns(computed: &[ComputedColumn]) -> impl Iterator<Item = &ResolvedColumn> {
    computed.iter().map(|computed| &computed.column)
}

impl Validator<'_> {
    /// Checks the scan and returns the columns its expressions can refer to.
    pub(super) fn check_scan(&mut self, scan: &Scan, scope: &Scope) -> IdSet {
        let input = |input: &Scan| IdSet::of(input.column_list());
        let (visible, exposed) = match scan {
            Scan::SingleRow | Scan::RelationArgument(_) => return IdSet::default(),
            Scan::Table(s) => {
                self.check_table_scan(s);
                return IdSet::default();
            }
            Scan::Tvf(s) => {
                self.check_tvf_scan(s);
                return IdSet::default();
            }
            Scan::SetOperation(s) => {
                for item in &s.input_item_list {
                    self.check_set_operation_item(item, &s.column_list);
                }
                return IdSet::default();
            }
            Scan::Recursive(s) => {
                self.check_set_operation_item(&s.non_recursive_term, &s.column_list);
                self.check_set_operation_item(&s.recursive_term, &s.column_list);
                return IdSet::default();
            }
            Scan::RecursiveRef(s) => {
                match scope.recursive_scan {
                    Some(scan) => self.check_same_columns(&s.column_list, &scan.column_list),
                    None => report! { self, "appears outside a recursive term" },
                }
                return IdSet::default();
            }
            Scan::WithRef(s) => {
                let name = &s.with_query_name;
                match self.with_entries.get(name.as_str()) {
                    Some(columns) => self.check_same_columns(&s.column_list, columns),
                    None => report! { self, "names no WITH entry: {name}" },
                }
                return IdSet::default();
            }
            Scan::GraphRef(_) => (IdSet::default(), IdSet::of(scope.graph_input)),
            Scan::GraphNode(s) => {
                let tables = s.target_element_table_list.iter().map(|table| &**table);
                self.check_graph_element(&s.column_list, tables, GraphElementKind::Node);
                return IdSet::of(&s.column_list);
            }
            Scan::GraphEdge(s) => {
                let tables = s.target_element_table_list.iter();
                let tables = tables.map(|table| &table.element);
                self.check_graph_element(&s.column_list, tables, GraphElementKind::Edge);
                return IdSet::of(&s.column_list);
            }
            Scan::Array(s) => {
                self.check_element(&s.array_expr, &s.element_column);
                if let Some(offset) = &s.array_offset_column {
                    self.check_column_type("array_offset_column", offset, &Type::Int64);
                }
                if let Some(condition) = &s.join_expr {
                    self.check_expr_type("join_expr", condition, &Type::Bool);
                }
                let columns = s.input.as_deref().map_or_default(Scan::column_list);
                let columns = columns.iter().chain(s.unnested_columns());
                (IdSet::default(), IdSet::of(columns))
            }
            Scan::Sample(s) => {
                let input = input(&s.input_scan);
                if let Some(weight) = &s.weight_column {
                    self.check_column_type("weight_column", weight, &Type::Float64);
                }
                (input.clone(), input.with(&s.weight_column))
            }
            Scan::Filter(s) => {
                self.check_expr_type("predicate", &s.predicate, &Type::Bool);
                (input(&s.input), input(&s.input))
            }
            Scan::Project(s) => {
                let input = input(&s.input);
                (input.clone(), input.with(computed_columns(&s.exprs)))
            }
            Scan::Aggregate(s) => (IdSet::default(), self.check_aggregate(&s.base)),
            Scan::PrivacyAggregate(s) => (IdSet::default(), self.check_aggregate(&s.base)),
            Scan::Pivot(s) => {
                self.check_pivot_scan(s);
                let pivoted = s.pivot_column_list.iter().map(|pivoted| &pivoted.column);
                let keys = computed_columns(&s.group_by_list);
                (input(&s.input), IdSet::of(keys.chain(pivoted)))
            }
            Scan::Unpivot(s) => {
                self.check_unpivot_scan(s);
                let columns = computed_columns(&s.projected_input_column_list);
                let columns = columns.chain(&s.value_column_list);
                (input(&s.input), IdSet::of(columns.chain([&s.label_column])))
            }
            Scan::Analytic(s) => {
                let input = input(&s.input);
                let groups = s.function_group_list.iter();
                let computed =
                    groups.flat_map(|group| computed_columns(&group.analytic_function_list));
                (input.clone(), input.with(computed))
            }
            Scan::MatchRecognize(s) => {
                let [number, row_number, classifier] = s.function_columns();
                self.check_column_type("match_number_column", number, &Type::Int64);
                self.check_column_type("match_row_number_column", row_number, &Type::Int64);
                self.check_column_type("classifier_column", classifier, &Type::String);
                let group = &s.analytic_function_group;
                let computed = computed_columns(&group.analytic_function_list);
                let functions = s.function_columns().into_iter();
                let partition = group.partition_by.iter();
                let keys = partition.flat_map(|partition| &partition.partition_by_list);
                let measures = s.measure_group_list.iter();
                let measures = measures.flat_map(|group| computed_columns(&group.aggregate_list));
                (
                    input(&s.input).with(functions.chain(computed)),
                    IdSet::of(s.function_columns())
                        .with(keys.map(|key| &key.column))
                        .with(measures),
                )
            }
            Scan::OrderBy(s) => {
                let input = input(&s.input);
                self.check_sort_keys(&s.items, &input);
                (input.clone(), input)
            }
            Scan::LimitOffset(s) => {
                self.check_expr_type("limit", &s.limit, &Type::Int64);
                if let Some(offset) = &s.offset {
                    self.check_expr_type("offset", offset, &Type::Int64);
                }
                (IdSet::default(), input(&s.input))
            }
            Scan::Join(s) => {
                if let Some(condition) = &s.join_expr {
                    self.check_expr_type("join_expr", condition, &Type::Bool);
                }
                let joined = input(&s.left).with(s.right.column_list());
                (joined.clone(), joined)
            }
            Scan::With(s) => (IdSet::default(), input(&s.query)),
            Scan::GraphPattern(s) => {
                let inputs = s.input_scan_list.iter().chain(s.input_scan.as_deref());
                let matched = IdSet::of(inputs.flat_map(Scan::column_list));
                (matched.clone(), matched)
            }
            Scan::GraphPath(s) => {
                let matched = IdSet::of(s.input_scan_list.iter().flat_map(Scan::column_list));
                let variables = &s.group_variable_list;
                for GraphMakeArrayVariable { element, array } in variables {
                    self.check_produced("groups", [element], &matched);
                    report! { self,
                        if array.ty.array_element() != Some(&element.ty) =>
                            "{} is not an array of {}", ColumnName(array), ColumnName(element);
                    }
                }
                if s.quantifier.is_none() {
                    self.check_produced("ends at", [&s.head, &s.tail], &matched);
                }
                let arrays = variables.iter().map(|variable| &variable.array);
                let defined = s.path.iter().chain(arrays).chain([&s.head, &s.tail]);
                (matched.clone(), matched.with(defined))
            }
            Scan::GraphLinear(s) => {
                let last = s.scan_list.last().map_or_default(Scan::column_list);
                (IdSet::default(), IdSet::of(last))
            }
            Scan::GraphTable(s) => {
                let input = input(&s.input_scan);
                (
                    input.clone(),
                    input.with(computed_columns(&s.shape_expr_list)),
                )
            }
            Scan::GraphCall(s) => {
                let input = input(&s.input_scan);
                for key in &s.parameter_list {
                    let enclosing = [&scope.visible, &scope.params];
                    let passed = if key.is_correlated {
                        enclosing.iter().any(|ids| ids.contains(key.column.id))
                    } else {
                        input.contains(key.column.id)
                    };
                    report! { self,
                        if !passed => "passes {}, which is not in scope", ColumnName(&key.column);
                    }
                }
                (IdSet::default(), input.with(s.subquery.column_list()))
            }
        };
        self.check_produced("exposes", scan.column_list(), &exposed);
        visible
    }

    /// Checks the grouping and returns the columns it computes.
    fn check_aggregate(&mut self, base: &AggregateBase) -> IdSet {
        let grouped = IdSet::of(computed_columns(&base.group_by_list));
        for call in &base.grouping_call_list {
            self.check_produced("groups by", [&call.group_by_column], &grouped);
            self.check_column_type("output", &call.output_column, &Type::Int64);
        }
        let calls = base.grouping_call_list.iter();
        let aggregates = computed_columns(&base.aggregate_list);
        grouped.with(aggregates.chain(calls.map(|call| &call.output_column)))
    }

    /// Checks columns against the catalog columns the indexes name.
    fn check_catalog_columns(
        &mut self,
        columns: &[ResolvedColumn],
        indexes: &[usize],
        declared: &[Column],
    ) {
        check_len! { self, "column_list": columns, "column_index_list": indexes }
        for (column, &index) in columns.iter().zip(indexes) {
            // the column of a value table is declared without a name
            let is_declared = declared.get(index).is_some_and(|declared| {
                (declared.name.is_empty() || declared.name == column.name)
                    && declared.ty == column.ty
            });
            report! { self,
                if !is_declared =>
                    "{} of type {} is not declared column {index}", ColumnName(column), column.ty;
            }
        }
    }

    pub(super) fn check_table_scan(&mut self, t: &TableScan) {
        if let Some(expr) = &t.for_system_time_expr {
            self.check_expr_type("for_system_time_expr", expr, &Type::Timestamp);
        }
        self.check_catalog_columns(&t.column_list, &t.column_index_list, &t.table.columns);
    }

    fn check_graph_expansion(&mut self, call: &GraphExpandCall, result_width: usize) {
        let mut parts = vec![(&*call.node_table, &call.values)];
        for (position, join) in call.joins.iter().enumerate() {
            report! { self,
                if join.from.is_some_and(|earlier| earlier >= position) =>
                    "GRAPH_EXPAND: join {position} starts from {:?}", join.from;
            }
            if let Some(edge) = &join.edge {
                parts.push((&edge.table.element, &edge.values));
            }
            parts.push((&*join.node_table, &join.values));
        }
        let width: usize = parts.iter().map(|(_, values)| values.len()).sum();
        report! { self,
            if width != result_width =>
                "GRAPH_EXPAND has {width} values for {result_width} result columns";
        }
        for (element, values) in parts {
            let columns = element.input_table.columns.len();
            let read = values.iter().flat_map(|value| match value {
                GraphExpandValue::Property(value) => std::slice::from_ref(value),
                GraphExpandValue::Measure(fields) => fields,
            });
            for value in read {
                report! { self,
                    if matches!(value, GraphPropertyValue::InputColumn(index) if *index >= columns) =>
                        "GRAPH_EXPAND reads {value:?} of {}, which has {columns}", element.name;
                }
            }
        }
    }

    /// Checks the columns that a call names of its table, and the width of its result.
    fn check_named_columns(
        &mut self,
        tvf: &TvfScan,
        mut positions: impl Iterator<Item = usize>,
        result_width: usize,
    ) {
        let table = tvf.argument_list.first().and_then(TvfArgument::as_relation);
        let width = table.map_or(0, |table| table.schema.len());
        report! { self,
            if positions.any(|position| position >= width) || tvf.result_schema.len() != result_width =>
                "a table function names columns that its argument or its result does not have";
        }
    }

    fn check_tvf_scan(&mut self, tvf: &TvfScan) {
        match &tvf.tvf {
            TableValuedFunctionIdentity::GraphExpand(call) => {
                self.check_graph_expansion(call, tvf.result_schema.len());
            }
            TableValuedFunctionIdentity::Builtin(BuiltinTableValuedFunctionCall::GapFill(call)) => {
                self.check_named_columns(tvf, call.positions(), call.positions().count());
            }
            TableValuedFunctionIdentity::Builtin(
                BuiltinTableValuedFunctionCall::RangeSessionize(call),
            ) => self.check_named_columns(tvf, call.positions(), call.kept.len() + 1),
            TableValuedFunctionIdentity::Builtin(_) | TableValuedFunctionIdentity::Catalog(_) => {}
        }
        let declared = declared_arguments(&tvf.tvf);
        check_len! { self, "argument_list": tvf.argument_list, "declared arguments": declared }
        for (argument, declared) in tvf.argument_list.iter().zip(&*declared) {
            let is_declared = match argument {
                TvfArgument::Omitted => declared.optional,
                TvfArgument::Expr(expr) => {
                    !declared.kind.is_relation()
                        && declared.kind.scalar_type().is_none_or(|ty| ty == expr.ty())
                }
                TvfArgument::Relation(relation) => {
                    let columns = &relation.argument_column_list;
                    let produced = IdSet::of(relation.scan.column_list());
                    self.check_produced("passes", columns, &produced);
                    check_len! { self, "argument_column_list": columns, "schema": relation.schema }
                    for (column, seen) in columns.iter().zip(&relation.schema) {
                        self.check_column_type("argument", column, &seen.ty);
                    }
                    declared.kind.is_relation()
                }
            };
            report! { self, if !is_declared => "an argument is not what the function declares" }
        }
        self.check_catalog_columns(&tvf.column_list, &tvf.column_index_list, &tvf.result_schema);
    }

    /// Checks that `element` holds the elements of `array`.
    pub(super) fn check_element(&mut self, array: &Expr, element: &ResolvedColumn) {
        let collation = array.value_collation();
        report! { self,
            if array.ty().array_element() != Some(&element.ty)
                || *collation.child(0) != element.collation =>
                "{} of type {} is not an element of {}", ColumnName(element), element.ty, array.ty();
        }
    }

    pub(super) fn check_sort_keys(&mut self, items: &[OrderByItem], visible: &IdSet) {
        for OrderByItem {
            column_ref,
            collation,
            ..
        } in items
        {
            self.check_collation(&column_ref.column.ty, collation);
            self.check_produced("sorts by", [&column_ref.column], visible);
            report! { self,
                if column_ref.is_correlated =>
                    "sort key {} is correlated, but ORDER BY computes an outer key into a local \
                     column", ColumnName(&column_ref.column);
            }
        }
    }

    fn check_set_operation_item(&mut self, item: &SetOperationItem, outputs: &[ResolvedColumn]) {
        let produced = IdSet::of(item.scan.column_list());
        self.check_produced("combines", &item.output_column_list, &produced);
        check_len! { self, "column_list": outputs, "output_column_list": item.output_column_list }
        for (output, input) in outputs.iter().zip(&item.output_column_list) {
            report! { self,
                if !input.ty.equals(&output.ty) =>
                    "combines {} of type {} into one of {}", ColumnName(input), input.ty, output.ty;
            }
        }
    }

    /// Checks that `columns` pass on those of `from`, each under an id of its own.
    fn check_same_columns(&mut self, columns: &[ResolvedColumn], from: &[ResolvedColumn]) {
        check_len! { self, "column_list": columns, "its source": from }
        for (column, from) in columns.iter().zip(from) {
            report! { self,
                if !column.ty.equals(&from.ty) || column.collation != from.collation =>
                    "{} of type {} stands for {} of type {}",
                    ColumnName(column), column.ty, ColumnName(from), from.ty;
            }
        }
    }

    fn check_pivot_scan(&mut self, s: &PivotScan) {
        for value in &s.pivot_value_list {
            self.check_expr_type("pivot value", value, s.for_expr.expr.ty());
        }
        for pivoted in &s.pivot_column_list {
            let (expr, value) = (pivoted.pivot_expr_index, pivoted.pivot_value_index);
            report! { self,
                if value >= s.pivot_value_list.len() => "pivot value index {value} is out of range";
            }
            match s.pivot_expr_list.get(expr) {
                Some(pivot) => {
                    self.check_expr_type("pivot expression", &pivot.expr, &pivoted.column.ty);
                }
                None => report! { self, "pivot expression index {expr} is out of range" },
            }
        }
    }

    fn check_unpivot_scan(&mut self, s: &UnpivotScan) {
        for arg in &s.unpivot_arg_list {
            self.check_expr_type("label", &arg.label, &s.label_column.ty);
            check_len! { self,
                "column_list": arg.column_list,
                "value_column_list": s.value_column_list
            }
            for (column, value) in arg.column_list.iter().zip(&s.value_column_list) {
                self.check_expr_type("unpivoted column", column, &value.ty);
            }
        }
    }

    fn check_graph_element<'a>(
        &mut self,
        columns: &[ResolvedColumn],
        tables: impl Iterator<Item = &'a GraphElementTable>,
        kind: GraphElementKind,
    ) {
        let [column] = columns else {
            report! { self, "exposes {} columns, not one", columns.len() }
            return;
        };
        let mut names: Vec<_> = tables.map(|table| table.name.as_str()).collect();
        stable_sort::sort_by_key(&mut names, |name| CaseInsensitiveName(name));
        let fits = matches!(&column.ty, Type::GraphElement(element)
            if element.kind == kind && same_names(&element.element_table_names, names));
        report! { self,
            if !fits => "{} is not an element of the tables scanned", ColumnName(column);
        }
    }
}

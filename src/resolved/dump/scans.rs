use super::*;
use std::borrow::Cow;

/// The lines and scans still to be written, last first.
struct Pending<'a>(Vec<(usize, PendingItem<'a>)>);

enum PendingItem<'a> {
    Line(Cow<'static, str>),
    Scan(&'a Scan),
}

impl<'a> Pending<'a> {
    fn scan(&mut self, depth: usize, scan: &'a Scan) {
        self.0.push((depth, PendingItem::Scan(scan)));
    }

    fn labelled(&mut self, depth: usize, label: impl Into<Cow<'static, str>>, scan: &'a Scan) {
        self.0.push((depth, PendingItem::Line(label.into())));
        self.scan(depth + 1, scan);
    }
}

impl Scan {
    /// Writes the scan tree without recursion: scans nest as deep as a pipeline is long.
    pub(super) fn dump(&self, d: &mut Dumper) {
        let depth = d.depth;
        let mut pending = Pending(vec![(depth, PendingItem::Scan(self))]);
        while let Some((depth, item)) = pending.0.pop() {
            d.depth = depth;
            d.start_line();
            match item {
                PendingItem::Line(text) => write!(d, "{text}"),
                PendingItem::Scan(scan) => {
                    d.depth += 1;
                    let first_child = pending.0.len();
                    scan.dump_fields(d, &mut pending);
                    pending.0[first_child..].reverse();
                    d.hints("hints", scan.hint_list());
                }
            }
        }
        d.depth = depth;
    }

    /// Writes the scan's own line and fields, and queues its inputs.
    fn dump_fields<'a>(&'a self, d: &mut Dumper, inputs: &mut Pending<'a>) {
        let depth = d.depth;
        match self {
            Scan::SingleRow => write!(d, "SingleRowScan"),
            Scan::Table(scan) => scan.dump(d),
            Scan::RelationArgument(scan) => {
                let value_table = text_if(scan.is_value_table, " VALUE TABLE");
                write!(
                    d,
                    "RelationArgumentScan({}{value_table}) [{}]",
                    scan.name,
                    columns(&scan.column_list)
                );
            }
            Scan::Tvf(scan) => scan.dump_fields(d, inputs),
            Scan::Array(scan) => {
                write!(d, "ArrayScan [{}]", columns(&scan.column_list));
                for (column, expr) in scan.element_column_list.iter().zip(&scan.array_expr_list) {
                    line!(d, "element: {} := ", definition(column));
                    expr.dump(d);
                }
                d.optional("offset", scan.array_offset_column.as_ref().map(definition));
                d.exprs("join_expr", &scan.join_expr);
                d.flag("is_outer", scan.is_outer);
                if let Some(input) = &scan.input {
                    inputs.scan(depth, input);
                }
            }
            Scan::Sample(scan) => {
                write!(
                    d,
                    "SampleScan({}, {:?}) [{}]",
                    scan.method,
                    scan.unit,
                    columns(&scan.column_list)
                );
                d.expr("size", &scan.size);
                d.exprs("repeatable", &scan.repeatable_argument);
                d.optional("weight", scan.weight_column.as_ref().map(column));
                d.exprs("partition_by", &scan.partition_by_list);
                inputs.scan(depth, &scan.input_scan);
            }
            Scan::Filter(scan) => {
                write!(d, "FilterScan");
                d.expr("predicate", &scan.predicate);
                inputs.scan(depth, &scan.input);
            }
            Scan::Project(scan) => {
                write!(
                    d,
                    "ProjectScan [{}]{}",
                    columns(&scan.column_list),
                    node_source(scan.node_source)
                );
                d.computed_columns("", &scan.exprs);
                inputs.scan(depth, &scan.input);
            }
            Scan::Aggregate(scan) => {
                write!(d, "AggregateScan");
                scan.base.dump(d);
                inputs.scan(depth, &scan.input);
            }
            Scan::DifferentialPrivacyAggregate(scan) => {
                write!(d, "DifferentialPrivacyAggregateScan");
                scan.base.dump(d);
                d.options("option_list", &scan.option_list);
                inputs.scan(depth, &scan.input);
            }
            Scan::AggregationThresholdAggregate(scan) => {
                write!(d, "AggregationThresholdAggregateScan");
                scan.base.dump(d);
                d.options("option_list", &scan.option_list);
                inputs.scan(depth, &scan.input);
            }
            Scan::Pivot(scan) => {
                write!(d, "PivotScan [{}]", columns(&scan.column_list));
                d.computed_columns("group_by: ", &scan.group_by_list);
                for pivot in &scan.pivot_expr_list {
                    d.expr("pivot_expr", &pivot.expr);
                    let location = pivot.parse_location;
                    write!(d, " @{}-{}", location.start, location.end);
                }
                d.expr("for_expr", &scan.for_expr.expr);
                for value in &scan.pivot_value_list {
                    d.expr("pivot_value", &value.expr);
                    let preserve = value.preserve_in_literal_remover;
                    write!(d, "{}", text_if(preserve, " preserve_in_literal_remover"));
                }
                for pivoted in &scan.pivot_column_list {
                    line!(
                        d,
                        "pivot_column: {} expr={} value={}",
                        column(&pivoted.column),
                        pivoted.pivot_expr_index,
                        pivoted.pivot_value_index
                    );
                }
                inputs.scan(depth, &scan.input);
            }
            Scan::Unpivot(scan) => {
                write!(d, "UnpivotScan [{}]", columns(&scan.column_list));
                for value_column in &scan.value_column_list {
                    line!(d, "value_column: {}", column(value_column));
                }
                line!(d, "label_column: {}", column(&scan.label_column));
                d.exprs("label", &scan.label_list);
                for arg in &scan.unpivot_arg_list {
                    line!(d, "arg: ");
                    d.comma_separated(&arg.column_list);
                }
                d.computed_columns("projected_input: ", &scan.projected_input_column_list);
                line!(d, "include_nulls: {}", scan.include_nulls);
                inputs.scan(depth, &scan.input);
            }
            Scan::Analytic(scan) => {
                write!(d, "AnalyticScan [{}]", columns(&scan.column_list));
                for group in &scan.function_group_list {
                    line!(d, "group");
                    // A subquery in a window hint is indented from the scan, not the group.
                    d.depth = depth - 1;
                    if let Some(partitioning) = &group.partition_by {
                        write!(d, " PARTITION BY ");
                        partitioning.dump(d);
                    }
                    if let Some(ordering) = &group.order_by {
                        write!(d, " ORDER BY ");
                        ordering.dump(d, false);
                    }
                    d.depth = depth;
                    d.nest(|d| d.computed_columns("", &group.analytic_function_list));
                }
                inputs.scan(depth, &scan.input);
            }
            Scan::MatchRecognize(scan) => {
                write!(d, "MatchRecognizeScan [{}]", columns(&scan.column_list));
                d.options("option_list", &scan.option_list);
                for group in &scan.analytic_function_group_list {
                    if let Some(partitioning) = &group.partition_by {
                        line!(d, "partition_by: ");
                        partitioning.dump(d);
                    }
                    if let Some(ordering) = &group.order_by {
                        line!(d, "order_by: ");
                        ordering.dump(d, true);
                    }
                }
                line!(d, "pattern: ");
                scan.pattern.dump(d);
                for definition in &scan.pattern_variable_definition_list {
                    line!(d, "define {}: ", definition.name);
                    definition.predicate.dump(d);
                }
                let skip_to = match scan.after_match_skip_mode {
                    AfterMatchSkipMode::EndOfMatch => "END OF MATCH",
                    AfterMatchSkipMode::NextRow => "NEXT ROW",
                };
                line!(d, "after_match_skip: {skip_to}");
                for group in &scan.measure_group_list {
                    d.computed_columns("measure: ", &group.aggregate_list);
                }
                inputs.scan(depth, &scan.input);
            }
            Scan::OrderBy(scan) => {
                write!(d, "OrderByScan [{}]", columns(&scan.column_list));
                for item in &scan.items {
                    let key = &item.column_ref;
                    line!(
                        d,
                        "order_by: ColumnRef({}{}) [{}]{}{}",
                        column(&key.column),
                        text_if(key.is_correlated, ", correlated"),
                        key.column.ty,
                        direction(item),
                        null_order(item.null_order)
                    );
                }
                inputs.scan(depth, &scan.input);
            }
            Scan::LimitOffset(scan) => {
                write!(d, "LimitOffsetScan [{}]", columns(&scan.column_list));
                d.expr("limit", &scan.limit);
                d.exprs("offset", &scan.offset);
                inputs.scan(depth, &scan.input);
            }
            Scan::Join(scan) => {
                write!(
                    d,
                    "JoinScan({}) [{}]",
                    scan.join_type.label(),
                    columns(&scan.column_list)
                );
                d.exprs("join_expr", &scan.join_expr);
                d.flag("has_using", scan.has_using);
                inputs.labelled(depth, "left:", &scan.left);
                inputs.labelled(depth, "right:", &scan.right);
            }
            Scan::SetOperation(scan) => {
                write!(
                    d,
                    "SetOperationScan({}) [{}]",
                    scan.op_type.label(),
                    columns(&scan.column_list)
                );
                let match_mode = match scan.column_match_mode {
                    SetOperationColumnMatchMode::ByPosition => None,
                    SetOperationColumnMatchMode::Corresponding => Some("CORRESPONDING"),
                    SetOperationColumnMatchMode::CorrespondingBy => Some("CORRESPONDING_BY"),
                };
                let propagation_mode = match scan.column_propagation_mode {
                    SetOperationColumnPropagationMode::Strict => None,
                    SetOperationColumnPropagationMode::Inner => Some("INNER"),
                    SetOperationColumnPropagationMode::Left => Some("LEFT"),
                    SetOperationColumnPropagationMode::Full => Some("FULL"),
                };
                d.optional("column_match_mode", match_mode);
                d.optional("column_propagation_mode", propagation_mode);
                for item in &scan.input_item_list {
                    item.dump_later("input", depth, inputs);
                }
            }
            Scan::Recursive(scan) => {
                write!(
                    d,
                    "RecursiveScan({}) [{}]",
                    scan.op_type.label(),
                    columns(&scan.column_list)
                );
                let recursive_term = &scan.recursive_term;
                scan.non_recursive_term
                    .dump_later("non_recursive_term", depth, inputs);
                recursive_term.dump_later("recursive_term", depth, inputs);
            }
            Scan::RecursiveRef(scan) => write!(
                d,
                "RecursiveRefScan [{}]{}",
                columns(&scan.column_list),
                node_source(scan.node_source)
            ),
            Scan::With(scan) => {
                let recursive = text_if(scan.recursive, "(recursive)");
                write!(d, "WithScan{recursive} [{}]", columns(&scan.column_list));
                for entry in &scan.entries {
                    let label = format!("with_entry: {}", entry.name);
                    inputs.labelled(depth, label, &entry.subquery);
                }
                inputs.labelled(depth, "query:", &scan.query);
            }
            Scan::WithRef(scan) => write!(
                d,
                "WithRefScan({}) [{}]{}",
                scan.with_query_name,
                columns(&scan.column_list),
                node_source(scan.node_source)
            ),
            Scan::GraphRef(scan) => write!(d, "GraphRefScan [{}]", columns(&scan.column_list)),
            Scan::GraphPattern(scan) => {
                let optional = text_if(scan.optional, "(optional)");
                write!(
                    d,
                    "GraphPatternScan{optional} [{}]",
                    columns(&scan.column_list)
                );
                d.exprs("filter", &scan.filter_expr);
                for path in &scan.input_scan_list {
                    inputs.scan(depth, path);
                }
                if let Some(input) = &scan.input_scan {
                    inputs.labelled(depth, "input:", input);
                }
            }
            Scan::GraphNode(scan) => {
                write!(d, "GraphNodeScan [{}]", columns(&scan.column_list));
                let tables = &scan.target_element_table_list;
                let table_names = tables.iter().map(|table| table.element().full_name());
                d.graph_element(&scan.label_expr, table_names.collect(), &scan.filter_expr);
            }
            Scan::GraphEdge(scan) => {
                write!(
                    d,
                    "GraphEdgeScan({:?}) [{}]",
                    scan.orientation,
                    columns(&scan.column_list)
                );
                let tables = &scan.target_element_table_list;
                let table_names = tables.iter().map(|table| table.element().full_name());
                d.graph_element(&scan.label_expr, table_names.collect(), &scan.filter_expr);
                d.exprs("cost", &scan.cost_expr);
                d.hints("lhs_hints", &scan.lhs_hint_list);
                d.hints("rhs_hints", &scan.rhs_hint_list);
            }
            Scan::GraphPath(scan) => {
                write!(d, "GraphPathScan [{}]", columns(&scan.column_list));
                line!(
                    d,
                    "head: {}, tail: {}",
                    column(&scan.head),
                    column(&scan.tail)
                );
                d.optional("path", scan.path.as_ref().map(column));
                d.exprs("filter", &scan.filter_expr);
                let path_mode = scan.path_mode.map(|mode| match mode {
                    GraphPathMode::Walk => "WALK",
                    GraphPathMode::Trail => "TRAIL",
                    GraphPathMode::Simple => "SIMPLE",
                    GraphPathMode::Acyclic => "ACYCLIC",
                });
                d.optional("path_mode", path_mode);
                if let Some(search) = &scan.search_prefix {
                    line!(d, "search: {:?}", search.prefix_type);
                    if let Some(count) = &search.path_count {
                        write!(d, " ");
                        count.dump(d);
                    }
                }
                d.hints("path_hints", &scan.path_hint_list);
                for input in &scan.input_scan_list {
                    inputs.scan(depth, input);
                }
            }
            Scan::GraphLinear(scan) => {
                write!(d, "GraphLinearScan [{}]", columns(&scan.column_list));
                for input in &scan.scan_list {
                    inputs.scan(depth, input);
                }
            }
            Scan::GraphTable(scan) => {
                write!(
                    d,
                    "GraphTableScan({}) [{}]",
                    scan.property_graph.full_name(),
                    columns(&scan.column_list)
                );
                d.computed_columns("shape: ", &scan.shape_expr_list);
                inputs.scan(depth, &scan.input_scan);
            }
            Scan::GraphCall(scan) => {
                let optional = text_if(scan.optional, "(optional)");
                write!(
                    d,
                    "GraphCallScan{optional} [{}]",
                    columns(&scan.column_list)
                );
                if !scan.parameter_list.is_empty() {
                    line!(d, "parameters: [{}]", keys(&scan.parameter_list));
                }
                inputs.labelled(depth, "subquery:", &scan.subquery);
                inputs.labelled(depth, "input:", &scan.input_scan);
            }
        }
    }
}

impl TvfScan {
    fn dump_fields<'a>(&'a self, d: &mut Dumper, inputs: &mut Pending<'a>) {
        match &self.tvf {
            TableValuedFunctionIdentity::Builtin(tvf) => write!(d, "TvfScan({}", tvf.name()),
            TableValuedFunctionIdentity::GraphExpand(_) => write!(d, "TvfScan(GRAPH_EXPAND"),
            TableValuedFunctionIdentity::Catalog(tvf) => {
                write!(d, "TvfScan({}", tvf.name_path().join("."));
            }
        }
        if let Some(alias) = &self.alias {
            write!(d, " AS {alias}");
        }
        write!(
            d,
            ") [{}] column_index_list={:?}{}",
            columns(&self.column_list),
            self.column_index_list,
            node_source(self.node_source),
        );
        if let Some(bounds) = self.history_bounds {
            write!(
                d,
                " history_input={} history_bounds={}",
                bounds.input.label(),
                bounds.evaluation.label()
            );
        }
        for argument in &self.argument_list {
            match argument {
                TvfArgument::Omitted => line!(d, "argument: omitted"),
                TvfArgument::Expr(expr) => d.expr("argument", expr),
                TvfArgument::Relation(relation) => {
                    let passed = columns(&relation.argument_column_list);
                    line!(d, "argument: relation [{passed}]");
                }
                TvfArgument::Model(model) => line!(d, "argument: model {}", model.full_name()),
                TvfArgument::Connection(connection) => {
                    line!(d, "argument: connection {}", connection.full_name());
                }
                TvfArgument::Descriptor(descriptor) => line!(
                    d,
                    "argument: descriptor({}) [{}]",
                    descriptor.descriptor_column_name_list.join(", "),
                    columns(&descriptor.descriptor_column_list)
                ),
            }
        }
        // The scans of the relation arguments follow all arguments, last first.
        for relation in (self.argument_list.iter().rev()).filter_map(TvfArgument::as_relation) {
            inputs.scan(d.depth + 1, &relation.scan);
        }
    }
}

impl SetOperationItem {
    fn dump_later<'a>(&'a self, label: &str, depth: usize, inputs: &mut Pending<'a>) {
        let label = format!("{label}: [{}]", columns(&self.output_column_list));
        inputs.labelled(depth, label, &self.scan);
    }
}

impl AggregateBase {
    fn dump(&self, d: &mut Dumper) {
        write!(d, " [{}]", columns(&self.column_list));
        d.computed_columns("group_by: ", &self.group_by_list);
        d.computed_columns("aggregate: ", &self.aggregate_list);
        for set in &self.grouping_set_list {
            let (keyword, items) = match set {
                GroupingSet::Set(columns) => {
                    line!(d, "grouping sets: SET (");
                    d.grouping_columns(columns);
                    write!(d, ")");
                    continue;
                }
                GroupingSet::Rollup(items) => ("ROLLUP", items),
                GroupingSet::Cube(items) => ("CUBE", items),
            };
            line!(d, "grouping sets: {keyword} (");
            d.separated(items, ", ", |d, item| {
                write!(d, "(");
                d.grouping_columns(&item.column_list);
                write!(d, ")");
            });
            write!(d, ")");
        }
        for call in &self.grouping_call_list {
            line!(
                d,
                "grouping_call: {} := GROUPING({})",
                definition(&call.output_column),
                column(&call.group_by_column),
            );
        }
    }
}

impl WindowPartitioning {
    fn dump(&self, d: &mut Dumper) {
        write!(d, "{}", keys(&self.partition_by_list));
        d.inline_hints(&self.hint_list);
    }
}

impl WindowOrdering {
    fn dump(&self, d: &mut Dumper, with_collation: bool) {
        d.separated(&self.order_by_item_list, ", ", |d, item| {
            let null_order = null_order(item.null_order);
            write!(
                d,
                "{}{}{null_order}",
                key(&item.column_ref),
                direction(item)
            );
            if with_collation {
                write!(d, "{}", collate_clause(&item.collation));
            }
        });
        d.inline_hints(&self.hint_list);
    }
}

fn direction(item: &OrderByItem) -> &'static str {
    if item.is_descending { " DESC" } else { " ASC" }
}

impl MatchRecognizePatternExpr {
    fn dump(&self, d: &mut Dumper) {
        match self {
            MatchRecognizePatternExpr::Empty => write!(d, "()"),
            MatchRecognizePatternExpr::Anchor(MatchRecognizePatternAnchor::Start) => write!(d, "^"),
            MatchRecognizePatternExpr::Anchor(MatchRecognizePatternAnchor::End) => write!(d, "$"),
            MatchRecognizePatternExpr::VariableRef(name) => write!(d, "{name}"),
            MatchRecognizePatternExpr::Operation {
                op_type,
                operand_list,
            } => {
                let separator = match op_type {
                    MatchRecognizePatternOperationType::Concat => " ",
                    MatchRecognizePatternOperationType::Alternate => " | ",
                };
                write!(d, "(");
                d.separated(operand_list, separator, |d, operand| operand.dump(d));
                write!(d, ")");
            }
            MatchRecognizePatternExpr::Quantification {
                operand,
                lower_bound,
                upper_bound,
                is_reluctant,
            } => {
                operand.dump(d);
                write!(d, "{{");
                lower_bound.dump(d);
                write!(d, ",");
                if let Some(upper_bound) = upper_bound {
                    write!(d, " ");
                    upper_bound.dump(d);
                }
                write!(d, "}}{}", text_if(*is_reluctant, "?"));
            }
        }
    }
}

impl GraphLabelExpr {
    fn dump(&self, d: &mut Dumper) {
        match self {
            GraphLabelExpr::Wildcard { .. } => write!(d, "%"),
            GraphLabelExpr::Label(label) => match (&label.label, &label.label_name) {
                (Some(label), _) => write!(d, "{}", label.name()),
                (None, Some(name)) => name.dump(d),
                (None, None) => write!(d, "<unset>"),
            },
            GraphLabelExpr::Nary {
                op, operand_list, ..
            } => {
                let separator = match op {
                    GraphLabelLogicalOp::Not => {
                        write!(d, "!");
                        return operand_list
                            .iter()
                            .take(1)
                            .for_each(|operand| operand.dump(d));
                    }
                    GraphLabelLogicalOp::And => " & ",
                    GraphLabelLogicalOp::Or => " | ",
                };
                write!(d, "(");
                d.separated(operand_list, separator, |d, operand| operand.dump(d));
                write!(d, ")");
            }
        }
    }
}

impl Dumper<'_> {
    fn grouping_columns(&mut self, columns: &[Expr]) {
        self.separated(columns, ", ", |d, expr| match expr {
            Expr::ColumnRef {
                column: grouped,
                is_correlated: false,
            } => write!(d, "{}", column(grouped)),
            other => other.dump(d),
        });
    }

    fn graph_element(
        &mut self,
        label: &GraphLabelExpr,
        table_names: Vec<String>,
        filter: &Option<Expr>,
    ) {
        line!(self, "label: ");
        label.dump(self);
        if !table_names.is_empty() {
            line!(self, "targets: [{}]", table_names.join(", "));
        }
        self.exprs("filter", filter);
    }
}

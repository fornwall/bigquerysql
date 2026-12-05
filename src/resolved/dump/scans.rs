use super::*;

enum DumpItem<'a> {
    Scan(&'a Scan, usize),
    Line(&'static str, usize),
    WithEntry(&'a str, usize),
    LabelledColumns(&'static str, &'a [ResolvedColumn], usize),
}

fn dump_grouping_columns(out: &mut dyn fmt::Write, columns: &[Expr]) -> fmt::Result {
    for (i, expr) in columns.iter().enumerate() {
        if i > 0 {
            out.write_str(", ")?;
        }
        match expr {
            Expr::ColumnRef {
                column,
                is_correlated: false,
            } => write!(out, "{}", Col(column))?,
            other => other.dump(out, 0)?,
        }
    }
    Ok(())
}

fn dump_aggregate_scan(
    out: &mut dyn fmt::Write,
    depth: usize,
    node: &str,
    base: &AggregateBase,
) -> fmt::Result {
    write_line!(out, depth, "{node} [{}]", Columns(&base.column_list))?;
    for (label, list) in [
        ("group_by", &base.group_by_list),
        ("aggregate", &base.aggregate_list),
    ] {
        for cc in list {
            computed_column_line(out, depth + 1, Some(label), cc)?;
        }
    }
    for set in &base.grouping_set_list {
        indent(out, depth + 1)?;
        out.write_str("grouping sets: ")?;
        let (keyword, items) = match set {
            GroupingSet::Set(columns) => {
                out.write_str("SET (")?;
                dump_grouping_columns(out, columns)?;
                out.write_str(")\n")?;
                continue;
            }
            GroupingSet::Rollup(items) => ("ROLLUP (", items),
            GroupingSet::Cube(items) => ("CUBE (", items),
        };
        out.write_str(keyword)?;
        for (i, item) in items.iter().enumerate() {
            if i > 0 {
                out.write_str(", ")?;
            }
            out.write_char('(')?;
            dump_grouping_columns(out, &item.column_list)?;
            out.write_char(')')?;
        }
        out.write_str(")\n")?;
    }
    for call in &base.grouping_call_list {
        write_line!(
            out,
            depth + 1,
            "grouping_call: {}#{} := GROUPING({})",
            call.output_column.name,
            call.output_column.id,
            Col(&call.group_by_column),
        )?;
    }
    Ok(())
}

impl Scan {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        let mut stack = vec![DumpItem::Scan(self, depth)];
        while let Some(item) = stack.pop() {
            let (scan, depth) = match item {
                DumpItem::Line(text, depth) => {
                    indent(out, depth)?;
                    out.write_str(text)?;
                    out.write_char('\n')?;
                    continue;
                }
                DumpItem::WithEntry(name, depth) => {
                    write_line!(out, depth, "with_entry: {name}")?;
                    continue;
                }
                DumpItem::LabelledColumns(label, list, depth) => {
                    write_line!(out, depth, "{label}: [{}]", Columns(list))?;
                    continue;
                }
                DumpItem::Scan(scan, depth) => (scan, depth),
            };
            scan.dump_one(out, depth, &mut stack)?;
        }
        Ok(())
    }

    fn dump_one<'a>(
        &'a self,
        out: &mut dyn fmt::Write,
        depth: usize,
        stack: &mut Vec<DumpItem<'a>>,
    ) -> fmt::Result {
        match self {
            Scan::SingleRow => {
                write_line!(out, depth, "SingleRowScan")?;
            }
            Scan::Table(t) => t.dump_line(out, depth)?,
            Scan::RelationArgument(r) => {
                indent(out, depth)?;
                write!(out, "RelationArgumentScan({}", r.name)?;
                if r.is_value_table {
                    out.write_str(" VALUE TABLE")?;
                }
                writeln!(out, ") [{}]", Columns(&r.column_list))?;
            }
            Scan::Tvf(tvf) => {
                indent(out, depth)?;
                write!(out, "TvfScan(")?;
                match &tvf.tvf {
                    TableValuedFunctionIdentity::Builtin(builtin) => {
                        out.write_str(builtin.name())?;
                    }
                    TableValuedFunctionIdentity::GraphExpand(_) => out.write_str("GRAPH_EXPAND")?,
                    TableValuedFunctionIdentity::Catalog(function) => {
                        out.write_str(&function.name_path().join("."))?;
                    }
                };
                if let Some(alias) = &tvf.alias {
                    write!(out, " AS {alias}")?;
                }
                write!(
                    out,
                    ") [{}] column_index_list={:?}",
                    Columns(&tvf.column_list),
                    tvf.column_index_list
                )?;
                node_source_suffix(out, tvf.node_source)?;
                if let Some(bounds) = tvf.history_bounds {
                    write!(
                        out,
                        " history_input={} history_bounds={}",
                        bounds.input.label(),
                        bounds.evaluation.label()
                    )?;
                }
                out.write_char('\n')?;
                for argument in &tvf.argument_list {
                    match argument {
                        TvfArgument::Omitted => write_line!(out, depth + 1, "argument: omitted")?,
                        TvfArgument::Expr(expr) => {
                            nested_line(out, depth + 1, "argument", expr)?;
                        }
                        TvfArgument::Relation(relation) => {
                            write_line!(
                                out,
                                depth + 1,
                                "argument: relation [{}]",
                                Columns(&relation.argument_column_list)
                            )?;
                            stack.push(DumpItem::Scan(&relation.scan, depth + 2));
                        }
                        TvfArgument::Model(model) => {
                            write_line!(out, depth + 1, "argument: model {}", model.full_name())?;
                        }
                        TvfArgument::Connection(connection) => {
                            indent(out, depth + 1)?;
                            writeln!(out, "argument: connection {}", connection.full_name())?;
                        }
                        TvfArgument::Descriptor(descriptor) => {
                            write_line!(
                                out,
                                depth + 1,
                                "argument: descriptor({}) [{}]",
                                descriptor.descriptor_column_name_list.join(", "),
                                Columns(&descriptor.descriptor_column_list)
                            )?;
                        }
                    }
                }
            }
            Scan::Array(a) => {
                write_line!(out, depth, "ArrayScan [{}]", Columns(&a.column_list))?;
                for (column, expr) in a.element_column_list.iter().zip(&a.array_expr_list) {
                    indent(out, depth + 1)?;
                    write!(out, "element: {}#{} := ", column.name, column.id)?;
                    expr.dump(out, depth + 1)?;
                    out.write_char('\n')?;
                }
                if let Some(offset) = &a.array_offset_column {
                    write_line!(out, depth + 1, "offset: {}#{}", offset.name, offset.id)?;
                }
                if let Some(expr) = &a.join_expr {
                    nested_line(out, depth + 1, "join_expr", expr)?;
                }
                if a.is_outer {
                    write_line!(out, depth + 1, "is_outer")?;
                }
                if let Some(input) = &a.input {
                    stack.push(DumpItem::Scan(input, depth + 1));
                }
            }
            Scan::Sample(sample) => {
                write_line!(
                    out,
                    depth,
                    "SampleScan({}, {:?}) [{}]",
                    sample.method,
                    sample.unit,
                    Columns(&sample.column_list)
                )?;
                nested_line(out, depth + 1, "size", &sample.size)?;
                if let Some(repeatable) = &sample.repeatable_argument {
                    nested_line(out, depth + 1, "repeatable", repeatable)?;
                }
                if let Some(weight) = &sample.weight_column {
                    write_line!(out, depth + 1, "weight: {}", Col(weight))?;
                }
                for expr in &sample.partition_by_list {
                    nested_line(out, depth + 1, "partition_by", expr)?;
                }
                stack.push(DumpItem::Scan(&sample.input_scan, depth + 1));
            }
            Scan::Filter(fs) => {
                write_line!(out, depth, "FilterScan")?;
                nested_line(out, depth + 1, "predicate", &fs.predicate)?;
                stack.push(DumpItem::Scan(&fs.input, depth + 1));
            }
            Scan::Project(p) => {
                indent(out, depth)?;
                write!(out, "ProjectScan [{}]", Columns(&p.column_list))?;
                node_source_suffix(out, p.node_source)?;
                out.write_char('\n')?;
                for cc in &p.exprs {
                    computed_column_line(out, depth + 1, None, cc)?;
                }
                stack.push(DumpItem::Scan(&p.input, depth + 1));
            }
            Scan::Aggregate(a) => {
                dump_aggregate_scan(out, depth, "AggregateScan", &a.base)?;
                stack.push(DumpItem::Scan(&a.input, depth + 1));
            }
            Scan::DifferentialPrivacyAggregate(a) => {
                dump_aggregate_scan(out, depth, "DifferentialPrivacyAggregateScan", &a.base)?;
                options_block(out, depth + 1, "option_list", &a.option_list)?;
                stack.push(DumpItem::Scan(&a.input, depth + 1));
            }
            Scan::AggregationThresholdAggregate(a) => {
                dump_aggregate_scan(out, depth, "AggregationThresholdAggregateScan", &a.base)?;
                options_block(out, depth + 1, "option_list", &a.option_list)?;
                stack.push(DumpItem::Scan(&a.input, depth + 1));
            }
            Scan::Pivot(p) => {
                write_line!(out, depth, "PivotScan [{}]", Columns(&p.column_list))?;
                for cc in &p.group_by_list {
                    computed_column_line(out, depth + 1, Some("group_by"), cc)?;
                }
                for expr in &p.pivot_expr_list {
                    indent(out, depth + 1)?;
                    out.write_str("pivot_expr: ")?;
                    expr.expr.dump(out, depth + 1)?;
                    writeln!(
                        out,
                        " @{}-{}",
                        expr.parse_location.start, expr.parse_location.end
                    )?;
                }
                nested_line(out, depth + 1, "for_expr", &p.for_expr.expr)?;
                for value in &p.pivot_value_list {
                    indent(out, depth + 1)?;
                    out.write_str("pivot_value: ")?;
                    value.expr.dump(out, depth + 1)?;
                    if value.preserve_in_literal_remover {
                        out.write_str(" preserve_in_literal_remover")?;
                    }
                    out.write_char('\n')?;
                }
                for column in &p.pivot_column_list {
                    write_line!(
                        out,
                        depth + 1,
                        "pivot_column: {} expr={} value={}",
                        Col(&column.column),
                        column.pivot_expr_index,
                        column.pivot_value_index
                    )?;
                }
                stack.push(DumpItem::Scan(&p.input, depth + 1));
            }
            Scan::Unpivot(u) => {
                write_line!(out, depth, "UnpivotScan [{}]", Columns(&u.column_list))?;
                for column in &u.value_column_list {
                    write_line!(out, depth + 1, "value_column: {}", Col(column))?;
                }
                write_line!(out, depth + 1, "label_column: {}", Col(&u.label_column))?;
                for label in &u.label_list {
                    nested_line(out, depth + 1, "label", label)?;
                }
                for arg in &u.unpivot_arg_list {
                    indent(out, depth + 1)?;
                    out.write_str("arg: ")?;
                    dump_comma(out, depth + 1, &arg.column_list)?;
                    out.write_char('\n')?;
                }
                for cc in &u.projected_input_column_list {
                    computed_column_line(out, depth + 1, Some("projected_input"), cc)?;
                }
                write_line!(out, depth + 1, "include_nulls: {}", u.include_nulls)?;
                stack.push(DumpItem::Scan(&u.input, depth + 1));
            }
            Scan::Analytic(a) => {
                write_line!(out, depth, "AnalyticScan [{}]", Columns(&a.column_list))?;
                for group in &a.function_group_list {
                    indent(out, depth + 1)?;
                    out.write_str("group")?;
                    if let Some(p) = &group.partition_by {
                        out.write_str(" PARTITION BY ")?;
                        write!(out, "{}", Keys(&p.partition_by_list))?;
                        dump_inline_hints(out, depth, &p.hint_list)?;
                    }
                    if let Some(o) = &group.order_by {
                        out.write_str(" ORDER BY ")?;
                        order_by_items_inline(out, &o.order_by_item_list, false)?;
                        dump_inline_hints(out, depth, &o.hint_list)?;
                    }
                    out.write_char('\n')?;
                    for cc in &group.analytic_function_list {
                        computed_column_line(out, depth + 2, None, cc)?;
                    }
                }
                stack.push(DumpItem::Scan(&a.input, depth + 1));
            }
            Scan::MatchRecognize(m) => {
                indent(out, depth)?;
                writeln!(out, "MatchRecognizeScan [{}]", Columns(&m.column_list))?;
                options_block(out, depth + 1, "option_list", &m.option_list)?;
                for group in &m.analytic_function_group_list {
                    if let Some(partitioning) = &group.partition_by {
                        indent(out, depth + 1)?;
                        out.write_str("partition_by: ")?;
                        write!(out, "{}", Keys(&partitioning.partition_by_list))?;
                        dump_inline_hints(out, depth + 1, &partitioning.hint_list)?;
                        out.write_char('\n')?;
                    }
                    if let Some(ordering) = &group.order_by {
                        indent(out, depth + 1)?;
                        out.write_str("order_by: ")?;
                        order_by_items_inline(out, &ordering.order_by_item_list, true)?;
                        dump_inline_hints(out, depth + 1, &ordering.hint_list)?;
                        out.write_char('\n')?;
                    }
                }
                indent(out, depth + 1)?;
                out.write_str("pattern: ")?;
                dump_match_pattern(out, &m.pattern)?;
                out.write_char('\n')?;
                for definition in &m.pattern_variable_definition_list {
                    indent(out, depth + 1)?;
                    write!(out, "define {}: ", definition.name)?;
                    definition.predicate.dump(out, depth + 1)?;
                    out.write_char('\n')?;
                }
                write_line!(
                    out,
                    depth + 1,
                    "after_match_skip: {}",
                    match m.after_match_skip_mode {
                        AfterMatchSkipMode::EndOfMatch => "END OF MATCH",
                        AfterMatchSkipMode::NextRow => "NEXT ROW",
                    }
                )?;
                for group in &m.measure_group_list {
                    for cc in &group.aggregate_list {
                        computed_column_line(out, depth + 1, Some("measure"), cc)?;
                    }
                }
                stack.push(DumpItem::Scan(&m.input, depth + 1));
            }
            Scan::OrderBy(o) => {
                write_line!(out, depth, "OrderByScan [{}]", Columns(&o.column_list))?;
                for item in &o.items {
                    indent(out, depth + 1)?;
                    let key = &item.column_ref;
                    let correlated = if key.is_correlated {
                        ", correlated"
                    } else {
                        ""
                    };
                    write!(
                        out,
                        "order_by: ColumnRef({}{correlated}) [{}]",
                        Col(&key.column),
                        key.column.ty
                    )?;
                    out.write_str(if item.is_descending { " DESC" } else { " ASC" })?;
                    dump_null_order(out, item.null_order)?;
                    out.write_char('\n')?;
                }
                stack.push(DumpItem::Scan(&o.input, depth + 1));
            }
            Scan::LimitOffset(l) => {
                write_line!(out, depth, "LimitOffsetScan [{}]", Columns(&l.column_list))?;
                nested_line(out, depth + 1, "limit", &l.limit)?;
                if let Some(off) = &l.offset {
                    nested_line(out, depth + 1, "offset", off)?;
                }
                stack.push(DumpItem::Scan(&l.input, depth + 1));
            }
            Scan::Join(j) => {
                write_line!(
                    out,
                    depth,
                    "JoinScan({}) [{}]",
                    j.join_type.label(),
                    Columns(&j.column_list)
                )?;
                if let Some(expr) = &j.join_expr {
                    nested_line(out, depth + 1, "join_expr", expr)?;
                }
                if j.has_using {
                    write_line!(out, depth + 1, "has_using")?;
                }
                stack.push(DumpItem::Scan(&j.right, depth + 2));
                stack.push(DumpItem::Line("right:", depth + 1));
                stack.push(DumpItem::Scan(&j.left, depth + 2));
                stack.push(DumpItem::Line("left:", depth + 1));
            }
            Scan::SetOperation(so) => {
                write_line!(
                    out,
                    depth,
                    "SetOperationScan({}) [{}]",
                    so.op_type.label(),
                    Columns(&so.column_list)
                )?;
                let match_mode = match so.column_match_mode {
                    SetOperationColumnMatchMode::ByPosition => None,
                    SetOperationColumnMatchMode::Corresponding => Some("CORRESPONDING"),
                    SetOperationColumnMatchMode::CorrespondingBy => Some("CORRESPONDING_BY"),
                };
                if let Some(mode) = match_mode {
                    write_line!(out, depth + 1, "column_match_mode: {mode}")?;
                }
                let propagation_mode = match so.column_propagation_mode {
                    SetOperationColumnPropagationMode::Strict => None,
                    SetOperationColumnPropagationMode::Inner => Some("INNER"),
                    SetOperationColumnPropagationMode::Left => Some("LEFT"),
                    SetOperationColumnPropagationMode::Full => Some("FULL"),
                };
                if let Some(mode) = propagation_mode {
                    write_line!(out, depth + 1, "column_propagation_mode: {mode}")?;
                }
                for item in so.input_item_list.iter().rev() {
                    stack.push(DumpItem::Scan(&item.scan, depth + 2));
                    stack.push(DumpItem::LabelledColumns(
                        "input",
                        &item.output_column_list,
                        depth + 1,
                    ));
                }
            }
            Scan::Recursive(r) => {
                write_line!(
                    out,
                    depth,
                    "RecursiveScan({}) [{}]",
                    r.op_type.label(),
                    Columns(&r.column_list)
                )?;
                stack.push(DumpItem::Scan(&r.recursive_term.scan, depth + 2));
                stack.push(DumpItem::LabelledColumns(
                    "recursive_term",
                    &r.recursive_term.output_column_list,
                    depth + 1,
                ));
                stack.push(DumpItem::Scan(&r.non_recursive_term.scan, depth + 2));
                stack.push(DumpItem::LabelledColumns(
                    "non_recursive_term",
                    &r.non_recursive_term.output_column_list,
                    depth + 1,
                ));
            }
            Scan::RecursiveRef(r) => {
                indent(out, depth)?;
                write!(out, "RecursiveRefScan [{}]", Columns(&r.column_list))?;
                node_source_suffix(out, r.node_source)?;
                out.write_char('\n')?;
            }
            Scan::With(w) => {
                indent(out, depth)?;
                if w.recursive {
                    writeln!(out, "WithScan(recursive) [{}]", Columns(&w.column_list))?;
                } else {
                    writeln!(out, "WithScan [{}]", Columns(&w.column_list))?;
                }
                stack.push(DumpItem::Scan(&w.query, depth + 2));
                stack.push(DumpItem::Line("query:", depth + 1));
                for entry in w.entries.iter().rev() {
                    stack.push(DumpItem::Scan(&entry.subquery, depth + 2));
                    stack.push(DumpItem::WithEntry(&entry.name, depth + 1));
                }
            }
            Scan::WithRef(w) => {
                indent(out, depth)?;
                write!(
                    out,
                    "WithRefScan({}) [{}]",
                    w.with_query_name,
                    Columns(&w.column_list)
                )?;
                node_source_suffix(out, w.node_source)?;
                out.write_char('\n')?;
            }
            Scan::GraphRef(r) => {
                write_line!(out, depth, "GraphRefScan [{}]", Columns(&r.column_list))?;
            }
            Scan::GraphPattern(pattern) => {
                indent(out, depth)?;
                write!(out, "GraphPatternScan")?;
                if pattern.optional {
                    out.write_str("(optional)")?;
                }
                writeln!(out, " [{}]", Columns(&pattern.column_list))?;
                if let Some(filter) = &pattern.filter_expr {
                    nested_line(out, depth + 1, "filter", filter)?;
                }
                if let Some(input) = &pattern.input_scan {
                    stack.push(DumpItem::Scan(input, depth + 2));
                    stack.push(DumpItem::Line("input:", depth + 1));
                }
                for path in pattern.input_scan_list.iter().rev() {
                    stack.push(DumpItem::Scan(path, depth + 1));
                }
            }
            Scan::GraphNode(node) => {
                write_line!(out, depth, "GraphNodeScan [{}]", Columns(&node.column_list))?;
                dump_graph_element_fields(
                    out,
                    depth,
                    node.filter_expr.as_ref(),
                    &node.label_expr,
                    node.target_element_table_list
                        .iter()
                        .map(|table| table.element().full_name()),
                )?;
            }
            Scan::GraphEdge(edge) => {
                write_line!(
                    out,
                    depth,
                    "GraphEdgeScan({:?}) [{}]",
                    edge.orientation,
                    Columns(&edge.column_list)
                )?;
                dump_graph_element_fields(
                    out,
                    depth,
                    edge.filter_expr.as_ref(),
                    &edge.label_expr,
                    edge.target_element_table_list
                        .iter()
                        .map(|table| table.element().full_name()),
                )?;
                if let Some(cost) = &edge.cost_expr {
                    nested_line(out, depth + 1, "cost", cost)?;
                }
                dump_hint_lines(out, depth + 1, "lhs_hints", &edge.lhs_hint_list)?;
                dump_hint_lines(out, depth + 1, "rhs_hints", &edge.rhs_hint_list)?;
            }
            Scan::GraphPath(path) => {
                write_line!(out, depth, "GraphPathScan [{}]", Columns(&path.column_list))?;
                indent(out, depth + 1)?;
                writeln!(out, "head: {}, tail: {}", Col(&path.head), Col(&path.tail))?;
                if let Some(column) = &path.path {
                    write_line!(out, depth + 1, "path: {}", Col(column))?;
                }
                if let Some(filter) = &path.filter_expr {
                    nested_line(out, depth + 1, "filter", filter)?;
                }
                if let Some(mode) = path.path_mode {
                    write_line!(
                        out,
                        depth + 1,
                        "path_mode: {}",
                        match mode {
                            GraphPathMode::Walk => "WALK",
                            GraphPathMode::Trail => "TRAIL",
                            GraphPathMode::Simple => "SIMPLE",
                            GraphPathMode::Acyclic => "ACYCLIC",
                        }
                    )?;
                }
                if let Some(search) = &path.search_prefix {
                    indent(out, depth + 1)?;
                    write!(out, "search: {:?}", search.prefix_type)?;
                    if let Some(count) = &search.path_count {
                        out.write_char(' ')?;
                        count.dump(out, depth + 1)?;
                    }
                    out.write_char('\n')?;
                }
                dump_hint_lines(out, depth + 1, "path_hints", &path.path_hint_list)?;
                for child in path.input_scan_list.iter().rev() {
                    stack.push(DumpItem::Scan(child, depth + 1));
                }
            }
            Scan::GraphLinear(linear) => {
                indent(out, depth)?;
                writeln!(out, "GraphLinearScan [{}]", Columns(&linear.column_list))?;
                for child in linear.scan_list.iter().rev() {
                    stack.push(DumpItem::Scan(child, depth + 1));
                }
            }
            Scan::GraphTable(table) => {
                write_line!(
                    out,
                    depth,
                    "GraphTableScan({}) [{}]",
                    table.property_graph.full_name(),
                    Columns(&table.column_list)
                )?;
                for cc in &table.shape_expr_list {
                    computed_column_line(out, depth + 1, Some("shape"), cc)?;
                }
                stack.push(DumpItem::Scan(&table.input_scan, depth + 1));
            }
            Scan::GraphCall(call) => {
                indent(out, depth)?;
                write!(out, "GraphCallScan")?;
                if call.optional {
                    out.write_str("(optional)")?;
                }
                writeln!(out, " [{}]", Columns(&call.column_list))?;
                if !call.parameter_list.is_empty() {
                    indent(out, depth + 1)?;
                    out.write_str("parameters: [")?;
                    write!(out, "{}", Keys(&call.parameter_list))?;
                    out.write_str("]\n")?;
                }
                stack.push(DumpItem::Scan(&call.input_scan, depth + 2));
                stack.push(DumpItem::Line("input:", depth + 1));
                stack.push(DumpItem::Scan(&call.subquery, depth + 2));
                stack.push(DumpItem::Line("subquery:", depth + 1));
            }
        }
        dump_hint_lines(out, depth + 1, "hints", self.hint_list())
    }
}

fn dump_match_pattern(
    out: &mut dyn fmt::Write,
    pattern: &MatchRecognizePatternExpr,
) -> fmt::Result {
    match pattern {
        MatchRecognizePatternExpr::Empty => out.write_str("()"),
        MatchRecognizePatternExpr::Anchor(MatchRecognizePatternAnchor::Start) => {
            out.write_char('^')
        }
        MatchRecognizePatternExpr::Anchor(MatchRecognizePatternAnchor::End) => out.write_char('$'),
        MatchRecognizePatternExpr::VariableRef(name) => out.write_str(name),
        MatchRecognizePatternExpr::Operation {
            op_type,
            operand_list,
        } => {
            out.write_char('(')?;
            for (i, operand) in operand_list.iter().enumerate() {
                if i > 0 {
                    out.write_str(match op_type {
                        MatchRecognizePatternOperationType::Concat => " ",
                        MatchRecognizePatternOperationType::Alternate => " | ",
                    })?;
                }
                dump_match_pattern(out, operand)?;
            }
            out.write_char(')')
        }
        MatchRecognizePatternExpr::Quantification {
            operand,
            lower_bound,
            upper_bound,
            is_reluctant,
        } => {
            dump_match_pattern(out, operand)?;
            out.write_char('{')?;
            lower_bound.dump(out, 0)?;
            if let Some(upper_bound) = upper_bound {
                out.write_str(", ")?;
                upper_bound.dump(out, 0)?;
            } else {
                out.write_char(',')?;
            }
            out.write_char('}')?;
            if *is_reluctant {
                out.write_char('?')?;
            }
            Ok(())
        }
    }
}

fn order_by_items_inline(
    out: &mut dyn fmt::Write,
    items: &[OrderByItem],
    with_collation: bool,
) -> fmt::Result {
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            out.write_str(", ")?;
        }
        write!(out, "{}", Key(&item.column_ref))?;
        out.write_str(if item.is_descending { " DESC" } else { " ASC" })?;
        dump_null_order(out, item.null_order)?;
        if with_collation && item.collation.is_specified() {
            write!(out, " COLLATE {}", DumpCollation(&item.collation))?;
        }
    }
    Ok(())
}

fn dump_graph_element_fields(
    out: &mut dyn fmt::Write,
    depth: usize,
    filter: Option<&Expr>,
    label: &GraphLabelExpr,
    tables: impl Iterator<Item = String>,
) -> fmt::Result {
    indent(out, depth + 1)?;
    out.write_str("label: ")?;
    dump_graph_label(out, label)?;
    out.write_char('\n')?;
    let tables: Vec<String> = tables.collect();
    if !tables.is_empty() {
        write_line!(out, depth + 1, "targets: [{}]", tables.join(", "))?;
    }
    if let Some(filter) = filter {
        nested_line(out, depth + 1, "filter", filter)?;
    }
    Ok(())
}

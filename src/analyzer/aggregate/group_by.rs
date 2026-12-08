use super::group_key::{GroupKeyMatch, compare_for_group_by};
use super::*;
use crate::analyzer::scope::NamedColumn;

const EXTEND_TO_NAME_GROUPING_SET_EXPRESSIONS: &str = "Consider using the EXTEND operator to \
     pre-compute these expressions and assign names, and then reference those columns by name here";

#[derive(Clone, Copy)]
enum GroupingNames<'s, 'a> {
    SelectList(&'s SelectAliases<'a>),
    PipeAggregateInput,
}

impl Analyzer<'_> {
    pub(in crate::analyzer) fn resolve_group_by(
        &mut self,
        group_by: &ast::GroupBy,
        scope: &Scope,
        select_columns: &[SelectItem<'_>],
        each_grouping_item_is_an_output_column: bool,
    ) -> Result<()> {
        let hints = self.resolve_hint(group_by.hint.as_ref())?;
        if let Some(agg) = self.aggregation.as_mut() {
            agg.hints = hints;
            agg.has_group_by = true;
        }
        match &group_by.kind {
            ast::GroupByKind::All(_) => {
                self.resolve_group_by_all(select_columns)?;
            }
            ast::GroupByKind::Items(items) if each_grouping_item_is_an_output_column => {
                self.resolve_grouping_items(
                    items,
                    group_by.and_order_by,
                    scope,
                    GroupingNames::PipeAggregateInput,
                )?;
            }
            ast::GroupByKind::Items(items) => {
                let select_aliases = SelectAliases::new(select_columns);
                self.resolve_grouping_items(
                    items,
                    group_by.and_order_by,
                    scope,
                    GroupingNames::SelectList(&select_aliases),
                )?;
            }
        }
        Ok(())
    }

    fn resolve_grouping_items(
        &mut self,
        items: &[ast::GroupingItem],
        and_order_by: bool,
        scope: &Scope,
        names: GroupingNames<'_, '_>,
    ) -> Result<()> {
        let pipe_aggregate = matches!(names, GroupingNames::PipeAggregateInput);
        for item in items {
            if !pipe_aggregate && (item.alias.is_some() || item.order.is_some()) {
                return Err(Error::unsupported(
                    "`GROUP BY` item alias / ordering suffix resolution (pipe AGGREGATE only)",
                ));
            }
        }

        let only_grouping_item = |name: &str, at: Span| {
            if items.len() == 1 {
                return Ok(());
            }
            Err(Error::invalid_clause_argument(
                Some(at),
                format!(
                    "The GROUP BY clause only supports {name} when there are no other grouping \
                     elements"
                ),
            ))
        };
        let not_with_and_order_by = |name: &str, at: Span| {
            if !and_order_by {
                return Ok(());
            }
            Err(Error::invalid_clause_argument(
                Some(at),
                format!("GROUP AND ORDER BY cannot be used with {name}"),
            ))
        };

        for item in items {
            match &item.kind {
                ast::GroupingItemKind::Expr(expr) => {
                    if let unpack @ ast::Expr::Unpack { .. } = expr.unparenthesized() {
                        return Err(match &item.alias {
                            Some(alias) => Error::invalid_clause(
                                Some(alias.span),
                                "AS alias is not allowed on unpack expressions",
                            ),
                            None => crate::analyzer::select::star::unpack_is_not_supported(unpack),
                        });
                    }
                    let column = self.resolve_grouping_item(
                        expr,
                        scope,
                        names,
                        false,
                        item.alias.as_ref().map(|alias| alias.name.name.as_str()),
                    )?;
                    if pipe_aggregate {
                        reject_null_order_without_direction(item.order.as_ref(), and_order_by)?;
                        let name = item.alias.as_ref().map_or_else(
                            || column.name.clone(),
                            |alias| alias.name.name.clone().into(),
                        );
                        self.select_projects
                            .pipe_aggregate_group_columns
                            .push(NamedColumn::explicit(name, column));
                    }
                }
                ast::GroupingItemKind::Empty => {
                    if items.len() > 1 {
                        return Err(Error::invalid_clause_argument(
                            Some(item.span),
                            "GROUP BY () is only allowed when there are no other grouping items",
                        ));
                    }
                    not_with_and_order_by("GROUP BY ()", item.span)?;
                }
                ast::GroupingItemKind::RollupOrCube(node) => {
                    not_with_and_order_by(node.kind.keyword(), item.span)?;
                    only_grouping_item(node.kind.keyword(), node.span)?;
                    let before = self.group_by_len();
                    let set = self.resolve_rollup_or_cube(node, scope, names)?;
                    self.aggregation
                        .as_mut()
                        .expect("GROUP BY state")
                        .grouping_set_list
                        .push(set);
                    if pipe_aggregate {
                        self.append_pipe_group_columns_since(before);
                    }
                }
                ast::GroupingItemKind::GroupingSets(list) => {
                    not_with_and_order_by("GROUPING SETS", item.span)?;
                    only_grouping_item("GROUPING SETS", list.span)?;
                    let before = self.group_by_len();
                    for set in &list.sets {
                        let resolved = match &set.kind {
                            ast::GroupingSetKind::Empty => r::GroupingSet::Set(Vec::new()),
                            ast::GroupingSetKind::Expr(expr) => r::GroupingSet::Set(
                                self.resolve_grouping_set_columns(expr, scope, names, None)?,
                            ),
                            ast::GroupingSetKind::RollupOrCube(node) => {
                                self.resolve_rollup_or_cube(node, scope, names)?
                            }
                        };
                        self.aggregation
                            .as_mut()
                            .expect("GROUP BY state")
                            .grouping_set_list
                            .push(resolved);
                    }
                    if pipe_aggregate {
                        self.append_pipe_group_columns_since(before);
                    }
                }
            }
        }
        Ok(())
    }

    fn append_pipe_group_columns_since(&mut self, before: usize) {
        let grouped = &self
            .aggregation
            .as_ref()
            .expect("GROUP BY state")
            .group_by_list;
        self.select_projects.pipe_aggregate_group_columns.extend(
            grouped[before..]
                .iter()
                .map(|computed| NamedColumn::explicit_of(computed.column.clone())),
        );
    }

    fn resolve_rollup_or_cube(
        &mut self,
        node: &ast::RollupOrCube,
        scope: &Scope,
        names: GroupingNames<'_, '_>,
    ) -> Result<r::GroupingSet> {
        let mut elements = Vec::with_capacity(node.exprs.len());
        let keyword = node.kind.keyword();
        for expr in &node.exprs {
            elements.push(r::GroupingSetMultiColumn {
                column_list: self.resolve_grouping_set_columns(
                    expr,
                    scope,
                    names,
                    Some(keyword),
                )?,
            });
        }
        Ok(match node.kind {
            ast::RollupOrCubeKind::Rollup => r::GroupingSet::Rollup(elements),
            ast::RollupOrCubeKind::Cube => r::GroupingSet::Cube(elements),
        })
    }

    fn resolve_grouping_set_columns(
        &mut self,
        expr: &ast::Expr,
        scope: &Scope,
        names: GroupingNames<'_, '_>,
        tuple_owner: Option<&str>,
    ) -> Result<Vec<r::Expr>> {
        let expressions: Vec<&ast::Expr> =
            if let ast::Expr::StructConstructorWithParens { fields, .. } = expr.unparenthesized() {
                if let Some(tuple_owner) = tuple_owner
                    && fields.iter().any(|field| {
                        matches!(
                            field.unparenthesized(),
                            ast::Expr::StructConstructorWithParens { .. }
                        )
                    })
                {
                    return Err(Error::invalid_clause_argument(
                        Some(expr.span()),
                        format!("Nested column list is not allowed in {tuple_owner}"),
                    ));
                }
                fields.iter().collect()
            } else {
                vec![expr]
            };
        expressions
            .into_iter()
            .map(|expr| {
                if let ast::Expr::Unpack { span, .. } = expr.unparenthesized() {
                    return Err(Error::feature_not_enabled(
                        Some(*span),
                        "Unpack expression is not supported in GROUPING SETS, ROLLUP, or CUBE",
                    ));
                }
                self.resolve_grouping_item(expr, scope, names, true, None)
                    .map(r::Expr::local_column_ref)
            })
            .collect()
    }

    fn resolve_group_by_all(&mut self, select_columns: &[SelectItem<'_>]) -> Result<()> {
        let mut candidates = Vec::new();
        for (index, item) in select_columns.iter().enumerate() {
            let (has_aggregate, has_analytic) = self.select_item_findings(item);
            if has_aggregate || has_analytic {
                continue;
            }
            let written = match self.aggregation.as_ref() {
                Some(agg) => agg.pre_group_by_expr(item.resolved()),
                None => item.resolved(),
            }
            .clone();
            let mut referenced = Vec::new();
            collect_field_paths(&written, &mut referenced);
            referenced.retain(|(column, _)| !self.is_correlated_column(column));
            if referenced.is_empty() {
                continue;
            }
            let path = resolved_field_path(&written)
                .filter(|(column, _)| !self.is_correlated_column(column));
            candidates.push((index, referenced, path));
        }

        let mut paths: Vec<(usize, usize, Vec<String>)> = candidates
            .iter()
            .filter_map(|(index, _, path)| {
                path.as_ref()
                    .map(|(column, names)| (*index, column.id, names.clone()))
            })
            .collect();
        paths.sort_unstable_by_key(|(index, _, names)| (names.len(), *index));
        let mut selected = Vec::new();
        let mut selected_paths: Vec<(usize, Vec<String>)> = Vec::new();
        for (index, column, names) in paths {
            if selected_paths
                .iter()
                .any(|(base, prefix)| *base == column && starts_with_names(&names, prefix))
            {
                continue;
            }
            selected.push(index);
            selected_paths.push((column, names));
        }

        for (index, referenced, path) in &candidates {
            if path.is_some() {
                continue;
            }
            if referenced.iter().any(|(column, names)| {
                !selected_paths
                    .iter()
                    .any(|(base, prefix)| *base == column.id && starts_with_names(names, prefix))
            }) {
                selected.push(*index);
            }
        }
        selected.sort_unstable();
        selected.dedup();

        for index in selected {
            let item = &select_columns[index];
            let subject = if is_internal_alias(item.name()) {
                format!("Column in position {}", index + 1)
            } else {
                format!("Column `{}`", item.name())
            };
            if contains_volatile_function(item.resolved()) {
                return Err(Error::invalid_clause_argument(
                    Some(item.span()),
                    format!(
                        "{subject}, which is included in the grouping list by GROUP BY ALL, \
                         contains a volatile expression which must be explicitly listed as a \
                         group by key. To include this expression in GROUP BY, explicitly \
                         enumerate group by columns"
                    ),
                ));
            }
            if let Some(description) = types::ungroupable_description(item.resolved().ty()) {
                return Err(Error::type_mismatch(
                    Some(item.span()),
                    format!(
                        "{subject}, which is included in the grouping list by GROUP BY ALL, has \
                         type {description} which cannot be used in a grouping key"
                    ),
                ));
            }
            let column = self.group_by_all_key(item.shared_name(), item.resolved().clone());
            self.aggregation
                .as_mut()
                .expect("GROUP BY state")
                .record_select_column_key(index, column);
        }
        Ok(())
    }

    fn group_by_all_key(&mut self, name: Arc<str>, key: r::Expr) -> r::ResolvedColumn {
        let existing = self
            .aggregation
            .as_ref()
            .and_then(|agg| {
                agg.field_path_key(&key)
                    .or_else(|| agg.expression_key(&key))
            })
            .cloned();
        if let Some(column) = existing {
            return column;
        }
        let column = self.new_column_for_expr(
            self.aggregation_column_producer(GROUP_BY_PRODUCER),
            name,
            &key,
        );
        let agg = self.aggregation.as_mut().expect("GROUP BY state");
        agg.record_grouped_path(&key, column.clone());
        agg.push_group_key(column.clone(), key, None);
        column
    }

    fn resolve_grouping_item(
        &mut self,
        expr: &ast::Expr,
        scope: &Scope,
        names: GroupingNames<'_, '_>,
        from_grouping_set: bool,
        output_alias: Option<&str>,
    ) -> Result<r::ResolvedColumn> {
        let node = expr.unparenthesized();
        let at = node.span();
        let select_list = match names {
            GroupingNames::SelectList(aliases) => Some(aliases.items),
            GroupingNames::PipeAggregateInput => None,
        };
        let mut matched: Option<(usize, &SelectItem<'_>)> = None;
        if let GroupingNames::SelectList(aliases) = names
            && let ast::Expr::Path(path) = node
        {
            let head = &path.names[0].name;
            if let Some(index) = aliases.find(head, at)? {
                let item = &aliases.items[index];
                self.reject_aggregate_or_analytic_group_key(item, head, at)?;
                if path.names.len() != 1 {
                    return Err(Error::invalid_clause_argument(
                        Some(at),
                        format!("Cannot GROUP BY field references from SELECT list alias {head}"),
                    ));
                }
                matched = Some((index, item));
            }
        }

        let mut resolved = None;
        if matched.is_none() {
            let value = self.in_group_by(|analyzer| analyzer.resolve_expr(expr, scope))?;
            if let r::Expr::Literal {
                value: r::Value::Int64(ordinal),
                has_explicit_type: false,
                ..
            } = &value
            {
                let Some(select_list) = select_list else {
                    return Err(Error::invalid_clause_argument(
                        Some(at),
                        "GROUP BY ordinal not allowed in pipe AGGREGATE",
                    ));
                };
                let gql_operator = match self.aggregation.as_ref().map(|agg| agg.output) {
                    Some(super::AggregationOutput::GraphReturn) => Some("RETURN"),
                    Some(super::AggregationOutput::GraphWith) => Some("WITH"),
                    _ => None,
                };
                if let Some(operator) = gql_operator {
                    return Err(Error::invalid_clause_argument(
                        Some(at),
                        format!("GROUP BY ordinal is not allowed in {operator}"),
                    ));
                }
                let ordinal = *ordinal;
                let Some(index) = usize::try_from(ordinal)
                    .ok()
                    .and_then(|n| n.checked_sub(1))
                    .filter(|i| *i < select_list.len())
                else {
                    return Err(Error::invalid_clause_argument(
                        Some(at),
                        format!("GROUP BY is out of SELECT column number range: {ordinal}"),
                    ));
                };
                let item = &select_list[index];
                self.reject_aggregate_or_analytic_group_key(item, &ordinal.to_string(), at)?;
                matched = Some((index, item));
            } else {
                if select_list.is_none() && from_grouping_set && implicit_field_name(expr).is_none()
                {
                    return Err(Error::invalid_clause_argument(
                        Some(at),
                        format!(
                            "Anonymous columns are not allowed in grouping sets; \
                             {EXTEND_TO_NAME_GROUPING_SET_EXPRESSIONS}"
                        ),
                    ));
                }
                if let r::Expr::Literal {
                    has_explicit_type: false,
                    ..
                } = value
                {
                    return Err(Error::invalid_clause_argument(
                        Some(at),
                        "Cannot GROUP BY literal values",
                    ));
                }
                resolved = Some(value);
            }
        }

        let mut pre_expr = None;
        if let Some(value) = resolved.take() {
            resolved = Some(match self.precomputed_group_column(&value) {
                Some(column) => {
                    pre_expr = Some(value);
                    r::Expr::local_column_ref(column)
                }
                None => value,
            });
        }

        if let Some((index, _)) = matched
            && let Some(key) = self
                .aggregation
                .as_ref()
                .and_then(|agg| agg.select_column_key(index))
        {
            return Ok(key.clone());
        }

        let (key, name) = match matched {
            Some((_, item)) => (item.resolved().clone(), item.shared_name()),
            None => {
                let key = resolved.expect("one of the two branches produced an expression");
                let ordinal = self.group_by_len() + 1;
                let name: Arc<str> = output_alias.map_or_else(
                    || {
                        implicit_field_name(expr)
                            .unwrap_or_else(|| format!("$groupbycol{ordinal}"))
                            .into()
                    },
                    Arc::from,
                );
                (key, name)
            }
        };

        if let Some(description) = types::ungroupable_description(key.ty()) {
            return Err(Error::type_mismatch(
                Some(at),
                format!("Grouping by expressions of type {description} is not allowed"),
            ));
        }

        self.reject_struct_group_by_key(&key)?;

        let written_key = match (pre_expr, matched) {
            (Some(written), _) => Some(written),
            (None, Some(_)) => self
                .aggregation
                .as_ref()
                .and_then(|agg| agg.precomputed_definition(&key))
                .cloned(),
            (None, None) => None,
        };

        let existing = match names {
            GroupingNames::PipeAggregateInput if from_grouping_set => {
                self.equivalent_pipe_grouping_set_key(&key, at)?
            }
            GroupingNames::PipeAggregateInput | GroupingNames::SelectList(_) => self
                .aggregation
                .as_ref()
                .and_then(|agg| {
                    if from_grouping_set {
                        agg.expression_key(&key)
                    } else {
                        agg.field_path_key(&key)
                    }
                })
                .cloned(),
        };
        let column = match existing {
            Some(column) => column,
            None => {
                let column = self.new_column_for_expr(
                    self.aggregation_column_producer(GROUP_BY_PRODUCER),
                    name,
                    &key,
                );
                let agg = self
                    .aggregation
                    .as_mut()
                    .expect("a GROUP BY is only resolved with an aggregation context installed");
                agg.record_grouped_path(&key, column.clone());
                agg.push_group_key(column.clone(), key, written_key);
                column
            }
        };
        if let Some((index, _)) = matched
            && let Some(agg) = self.aggregation.as_mut()
        {
            agg.record_select_column_key(index, column.clone());
        }
        Ok(column)
    }

    fn equivalent_pipe_grouping_set_key(
        &self,
        key: &r::Expr,
        at: Span,
    ) -> Result<Option<r::ResolvedColumn>> {
        let Some(agg) = self.aggregation.as_ref() else {
            return Ok(None);
        };
        if grouping_expression_fingerprint(key).is_some() {
            return Ok(agg.expression_key(key).cloned());
        }
        for computed in &agg.group_by_list {
            match compare_for_group_by(key, &computed.expr) {
                GroupKeyMatch::Equal => return Ok(Some(computed.column.clone())),
                GroupKeyMatch::NotEqual => {}
                GroupKeyMatch::Unknown => {
                    return Err(Error::invalid_clause_argument(
                        Some(at),
                        format!(
                            "Unable to check whether multiple grouping set expressions are \
                             equivalent, so the output column list cannot be determined; \
                             {EXTEND_TO_NAME_GROUPING_SET_EXPRESSIONS}"
                        ),
                    ));
                }
            }
        }
        Ok(None)
    }

    fn reject_aggregate_or_analytic_group_key(
        &self,
        item: &SelectItem<'_>,
        written: &str,
        at: Span,
    ) -> Result<()> {
        let (has_aggregation, has_analytic) = self.select_item_findings(item);
        let findings = AggregateAndAnalyticFindings {
            contains_group_by_modifiers: matches!(
                item,
                SelectItem::Expr {
                    contains_group_by_modifiers: true,
                    ..
                }
            ),
            has_aggregation,
            has_analytic,
        };
        validate_aggregate_and_analytic_support(
            findings,
            written,
            &ExprContext::clause("GROUP BY"),
            at,
        )
    }

    fn precomputed_group_column(&self, value: &r::Expr) -> Option<r::ResolvedColumn> {
        self.aggregation
            .as_ref()?
            .pre_aggregate_list
            .iter()
            .find(|cc| same_expression_for_group_by(value, &cc.expr))
            .map(|cc| cc.column.clone())
    }

    fn group_by_len(&self) -> usize {
        self.aggregation
            .as_ref()
            .map_or(0, |agg| agg.group_by_list.len())
    }

    pub(super) fn reject_struct_group_by_key(&self, key: &r::Expr) -> Result<()> {
        let in_a_pivot = self
            .aggregation
            .as_ref()
            .is_some_and(|agg| agg.output == AggregationOutput::Pivot);
        if self.defers_body || in_a_pivot {
            return Ok(());
        }
        reject_struct_group_by_key(key)
    }

    fn in_group_by<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        self.in_context(ExprContext::clause("GROUP BY"), f)
    }
}

fn reject_null_order_without_direction(
    order: Option<&ast::GroupingItemOrder>,
    and_order_by: bool,
) -> Result<()> {
    let Some(order) = order else {
        return Ok(());
    };
    match (&order.null_order, order.direction) {
        (Some(null_order), ast::OrderingDirection::Unspecified) if !and_order_by => {
            Err(Error::invalid_clause_argument(
                Some(null_order.span),
                "GROUP BY items cannot have NULLS FIRST/LAST without ASC/DESC except when using \
                 GROUP AND ORDER BY",
            ))
        }
        _ => Ok(()),
    }
}

pub(super) struct SelectAliases<'a> {
    items: &'a [SelectItem<'a>],
    by_hash: HashMap<u64, Bucket<usize>>,
}

impl<'a> SelectAliases<'a> {
    pub(super) fn new(items: &'a [SelectItem<'a>]) -> Self {
        let mut by_hash = HashMap::with_capacity(items.len());
        for (index, item) in items.iter().enumerate() {
            insert_hash_index(
                &mut by_hash,
                case_insensitive_fingerprint(item.name()),
                index,
            );
        }
        Self { items, by_hash }
    }

    fn find(&self, alias: &str, span: Span) -> Result<Option<usize>> {
        if is_internal_alias(alias) {
            return Ok(None);
        }
        let Some(bucket) = self.by_hash.get(&case_insensitive_fingerprint(alias)) else {
            return Ok(None);
        };
        let mut hits = bucket
            .as_slice()
            .iter()
            .copied()
            .filter(|&index| self.items[index].name().eq_ignore_ascii_case(alias));
        match (hits.next(), hits.next()) {
            (Some(_), Some(_)) => Err(Error::name_ambiguous(
                Some(span),
                format!(
                    "Name {alias} in GROUP BY clause is ambiguous; it may refer to multiple \
                     columns in the SELECT-list"
                ),
            )),
            (found, _) => Ok(found),
        }
    }

    pub(super) fn is_ambiguous(&self, alias: &str) -> bool {
        let Some(bucket) = self.by_hash.get(&case_insensitive_fingerprint(alias)) else {
            return false;
        };
        let mut hits = bucket
            .as_slice()
            .iter()
            .filter(|&&index| self.items[index].name().eq_ignore_ascii_case(alias));
        hits.next().is_some() && hits.next().is_some()
    }
}

fn resolved_field_path(expr: &r::Expr) -> Option<(r::ResolvedColumn, Vec<String>)> {
    let (_, names) = field_path(expr)?;
    let mut base = expr;
    loop {
        match field_path_step(base) {
            FieldPathStep::Root(column) => return Some((column.clone(), names)),
            FieldPathStep::StructField(expr, ..)
            | FieldPathStep::ProtoField(expr, ..)
            | FieldPathStep::JsonField(expr, ..)
            | FieldPathStep::GraphProperty(expr, ..) => base = expr,
            FieldPathStep::ArgumentRoot(..) | FieldPathStep::NotAFieldPath => return None,
        }
    }
}

fn collect_scan_field_paths(scan: &r::Scan, out: &mut Vec<(r::ResolvedColumn, Vec<String>)>) {
    let mut nodes = r::visit::Node::Scan(scan).descendants();
    while let Some(node) = nodes.next() {
        if let Some(expr) = node.as_expr() {
            nodes.skip_children();
            collect_field_paths(expr, out);
        }
    }
}

fn collect_field_paths(expr: &r::Expr, out: &mut Vec<(r::ResolvedColumn, Vec<String>)>) {
    if let Some(path) = resolved_field_path(expr) {
        out.push(path);
        return;
    }
    match expr {
        r::Expr::FunctionCall { args, .. } | r::Expr::MakeStruct { fields: args, .. } => {
            for arg in args {
                collect_field_paths(arg, out);
            }
        }
        r::Expr::ArrayAggregate(array) => {
            collect_field_paths(&array.array, out);
            let start = out.len();
            for cc in &array.pre_aggregate_computed_column_list {
                collect_field_paths(&cc.expr, out);
            }
            collect_field_paths(&array.aggregate, out);
            let mut inside = out.split_off(start);
            inside.retain(|(column, _)| {
                column.id != array.element_column.id
                    && !array
                        .pre_aggregate_computed_column_list
                        .iter()
                        .any(|cc| cc.column.id == column.id)
            });
            out.append(&mut inside);
        }
        r::Expr::AggregateFunctionCall(call) => {
            for arg in &call.args {
                collect_field_paths(arg, out);
            }
        }
        r::Expr::AnalyticFunctionCall(call) => {
            for arg in &call.args {
                collect_field_paths(arg, out);
            }
        }
        r::Expr::MakeProto { fields, .. } => {
            for field in fields {
                collect_field_paths(&field.expr, out);
            }
        }
        r::Expr::Cast { expr, .. } => collect_field_paths(expr, out),
        r::Expr::GraphGetElementProperty(property) => collect_field_paths(&property.expr, out),
        r::Expr::SubqueryExpr(subquery) => {
            if let Some(in_expr) = &subquery.in_expr {
                collect_field_paths(in_expr, out);
            }
            let mut inside = Vec::new();
            collect_scan_field_paths(&subquery.subquery, &mut inside);
            inside.retain(|(column, _)| {
                subquery
                    .parameter_list
                    .iter()
                    .any(|parameter| parameter.column.id == column.id)
            });
            out.append(&mut inside);
        }
        r::Expr::WithExpr(with_expr) => {
            for assignment in &with_expr.assignment_list {
                collect_field_paths(&assignment.expr, out);
            }
            collect_field_paths(&with_expr.expr, out);
        }
        r::Expr::Literal { .. }
        | r::Expr::Constant { .. }
        | r::Expr::SystemVariable { .. }
        | r::Expr::ColumnRef { .. }
        | r::Expr::CatalogColumnRef { .. }
        | r::Expr::ArgumentRef { .. }
        | r::Expr::GetStructField { .. }
        | r::Expr::GetProtoField { .. }
        | r::Expr::GetJsonField { .. }
        | r::Expr::Parameter { .. } => {}
    }
}

fn contains_volatile_function(expr: &r::Expr) -> bool {
    match expr {
        r::Expr::FunctionCall { function, args, .. } => {
            function.is_volatile() || args.iter().any(contains_volatile_function)
        }
        r::Expr::MakeStruct { fields: args, .. } => args.iter().any(contains_volatile_function),
        r::Expr::ArrayAggregate(array) => {
            contains_volatile_function(&array.array)
                || array
                    .pre_aggregate_computed_column_list
                    .iter()
                    .any(|cc| contains_volatile_function(&cc.expr))
                || contains_volatile_function(&array.aggregate)
        }
        r::Expr::AggregateFunctionCall(call) => call.args.iter().any(contains_volatile_function),
        r::Expr::AnalyticFunctionCall(call) => call.args.iter().any(contains_volatile_function),
        r::Expr::MakeProto { fields, .. } => fields
            .iter()
            .any(|field| contains_volatile_function(&field.expr)),
        r::Expr::WithExpr(with_expr) => {
            with_expr
                .assignment_list
                .iter()
                .any(|assignment| contains_volatile_function(&assignment.expr))
                || contains_volatile_function(&with_expr.expr)
        }
        r::Expr::Cast { expr, .. }
        | r::Expr::GetStructField { expr, .. }
        | r::Expr::GetProtoField { expr, .. }
        | r::Expr::GetJsonField { expr, .. } => contains_volatile_function(expr),
        r::Expr::GraphGetElementProperty(property) => contains_volatile_function(&property.expr),
        r::Expr::SubqueryExpr(_)
        | r::Expr::Literal { .. }
        | r::Expr::Constant { .. }
        | r::Expr::SystemVariable { .. }
        | r::Expr::ColumnRef { .. }
        | r::Expr::CatalogColumnRef { .. }
        | r::Expr::ArgumentRef { .. }
        | r::Expr::Parameter { .. } => false,
    }
}

pub(crate) fn reject_struct_group_by_key(key: &r::Expr) -> Result<()> {
    if !matches!(key.ty(), Type::Struct(_)) {
        return Ok(());
    }
    let refuse = |what: &str| {
        Err(Error::product_restriction(
            None,
            format!(
                "Struct {what} are not supported within group by keys of type {}.",
                key.ty().external_name()
            ),
        ))
    };
    let descendants = |f: fn(&r::Expr) -> bool| {
        r::visit::Node::Expr(key)
            .descendants()
            .filter_map(r::visit::Node::as_expr)
            .any(f)
    };
    if descendants(|e| matches!(e, r::Expr::MakeStruct { .. })) {
        return refuse("constructors");
    }
    if descendants(|e| matches!(e, r::Expr::Literal { ty, .. } if matches!(ty, Type::Struct(_)))) {
        return refuse("literals");
    }
    Ok(())
}

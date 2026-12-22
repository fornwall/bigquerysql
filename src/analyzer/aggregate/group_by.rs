use super::group_key::{GroupKeyMatch, compare_for_group_by};
use super::*;
use crate::analyzer::scope::NamedColumn;
use crate::stable_sort;

const EXTEND_TO_NAME_GROUPING_SET_EXPRESSIONS: &str = "Consider using the EXTEND operator to \
     pre-compute these expressions and assign names, and then reference those columns by name here";

impl Analyzer<'_> {
    pub(in crate::analyzer) fn resolve_group_by(
        &mut self,
        group_by: &ast::GroupBy,
        scope: &Scope,
        select_columns: &[SelectItem<'_>],
        each_grouping_item_is_an_output_column: bool,
    ) -> Result<()> {
        let hints = self.resolve_hint(group_by.hint.as_ref())?;
        let aggregation = self.aggregation_mut();
        aggregation.hints = hints;
        aggregation.has_group_by = true;
        let items = match &group_by.kind {
            ast::GroupByKind::All(_) => return self.resolve_group_by_all(select_columns),
            ast::GroupByKind::Items(items) => items,
        };
        let select_list =
            (!each_grouping_item_is_an_output_column).then(|| SelectAliases::new(select_columns));
        self.resolve_grouping_items(items, group_by.and_order_by, scope, select_list.as_ref())
    }

    fn resolve_grouping_items(
        &mut self,
        items: &[ast::GroupingItem],
        and_order_by: bool,
        scope: &Scope,
        select_list: Option<&SelectAliases<'_>>,
    ) -> Result<()> {
        let pipe_aggregate = select_list.is_none();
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
                    if let (Some(alias), ast::Expr::Unpack { .. }) =
                        (&item.alias, expr.unparenthesized())
                    {
                        return Err(Error::invalid_clause(
                            Some(alias.span),
                            "AS alias is not allowed on unpack expressions",
                        ));
                    }
                    let column = self.resolve_grouping_item(
                        expr,
                        scope,
                        select_list,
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
                    let before = self.aggregation().group_by_list.len();
                    let set = self.resolve_rollup_or_cube(node, scope, select_list)?;
                    self.aggregation_mut().grouping_set_list.push(set);
                    if pipe_aggregate {
                        self.append_pipe_group_columns_since(before);
                    }
                }
                ast::GroupingItemKind::GroupingSets(list) => {
                    not_with_and_order_by("GROUPING SETS", item.span)?;
                    only_grouping_item("GROUPING SETS", list.span)?;
                    let before = self.aggregation().group_by_list.len();
                    for set in &list.sets {
                        let resolved = match &set.kind {
                            ast::GroupingSetKind::Empty => r::GroupingSet::Set(Vec::new()),
                            ast::GroupingSetKind::Expr(expr) => r::GroupingSet::Set(
                                self.resolve_grouping_set_columns(expr, scope, select_list, None)?,
                            ),
                            ast::GroupingSetKind::RollupOrCube(node) => {
                                self.resolve_rollup_or_cube(node, scope, select_list)?
                            }
                        };
                        self.aggregation_mut().grouping_set_list.push(resolved);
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
        let keys = &self
            .aggregation
            .as_ref()
            .expect("an open aggregation")
            .group_by_list;
        let columns = keys[before..].iter().map(|key| key.column.clone());
        self.select_projects
            .pipe_aggregate_group_columns
            .extend(columns.map(NamedColumn::explicit_of));
    }

    fn resolve_rollup_or_cube(
        &mut self,
        node: &ast::RollupOrCube,
        scope: &Scope,
        select_list: Option<&SelectAliases<'_>>,
    ) -> Result<r::GroupingSet> {
        let mut elements = Vec::with_capacity(node.exprs.len());
        let keyword = node.kind.keyword();
        for expr in &node.exprs {
            elements.push(r::GroupingSetMultiColumn {
                column_list: self.resolve_grouping_set_columns(
                    expr,
                    scope,
                    select_list,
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
        select_list: Option<&SelectAliases<'_>>,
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
        // A key written twice in one set groups once, as upstream lists it.
        let mut columns: Vec<r::ResolvedColumn> = Vec::with_capacity(expressions.len());
        for expr in expressions {
            let column = self.resolve_grouping_item(expr, scope, select_list, true, None)?;
            if !columns.iter().any(|seen| seen.id == column.id) {
                columns.push(column);
            }
        }
        Ok(columns.into_iter().map(r::Expr::local_column_ref).collect())
    }

    fn resolve_group_by_all(&mut self, select_columns: &[SelectItem<'_>]) -> Result<()> {
        let mut candidates = Vec::new();
        for (index, item) in select_columns.iter().enumerate() {
            if self.select_item_calls(item).any() {
                continue;
            }
            let expr = self
                .aggregation()
                .precomputed_definition(&item.resolved)
                .unwrap_or(&item.resolved);
            let mut referenced = Vec::new();
            collect_field_paths(expr, &mut referenced);
            referenced.retain(|(column, _)| !self.is_correlated_column(column));
            if referenced.is_empty() {
                continue;
            }
            let path = field_path(expr)
                .filter(|(column, _)| !self.is_correlated_column(column))
                .map(|(column, names)| (column.id, names));
            candidates.push((index, referenced, path));
        }

        let mut paths: Vec<(usize, usize, Vec<String>)> = candidates
            .iter()
            .filter_map(|(index, _, path)| {
                path.as_ref()
                    .map(|(column, names)| (*index, *column, names.clone()))
            })
            .collect();
        stable_sort::sort_by_key(&mut paths, |(index, _, names)| (names.len(), *index));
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
            let subject = if is_internal_alias(&item.name) {
                format!("Column in position {}", index + 1)
            } else {
                format!("Column `{}`", item.name)
            };
            if contains_volatile_function(&item.resolved) {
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
            if let Some(description) = types::ungroupable_description(item.resolved.ty()) {
                return Err(Error::type_mismatch(
                    Some(item.span()),
                    format!(
                        "{subject}, which is included in the grouping list by GROUP BY ALL, has \
                         type {description} which cannot be used in a grouping key"
                    ),
                ));
            }
            let column = self.group_by_all_key(Arc::clone(&item.name), item.resolved.clone());
            self.aggregation_mut()
                .select_item_keys
                .insert(index, column);
        }
        Ok(())
    }

    fn group_by_all_key(&mut self, name: Arc<str>, key: r::Expr) -> r::ResolvedColumn {
        let aggregation = self.aggregation();
        let existing = aggregation
            .field_path_key(&key)
            .or_else(|| aggregation.expression_key(&key));
        if let Some(column) = existing {
            return column.clone();
        }
        let producer = self.aggregation_column_producer(GROUP_BY_PRODUCER);
        self.add_group_key(producer, name, key, None)
    }

    /// Groups by `expr`, returning the column of its key. Without a select list, `expr` names an
    /// input column of a pipe AGGREGATE.
    fn resolve_grouping_item(
        &mut self,
        expr: &ast::Expr,
        scope: &Scope,
        select_list: Option<&SelectAliases<'_>>,
        from_grouping_set: bool,
        output_alias: Option<&str>,
    ) -> Result<r::ResolvedColumn> {
        let node = expr.unparenthesized();
        let at = node.span();
        let mut selected = match (select_list, node) {
            (Some(select_list), ast::Expr::Path(path)) => {
                self.select_item_of_alias(select_list, path, at)?
            }
            _ => None,
        };
        let mut value = None;
        if selected.is_none() {
            let resolved = self.resolve_expr_in_clause("GROUP BY", expr, scope)?;
            if let r::Expr::Literal {
                value: r::Value::Int64(ordinal),
                has_explicit_type: false,
                ..
            } = resolved
            {
                selected = Some(self.select_item_at_ordinal(select_list, ordinal, at)?);
            } else {
                let is_anonymous = implicit_field_name(expr).is_none();
                if select_list.is_none() && from_grouping_set && is_anonymous {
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
                } = resolved
                {
                    return Err(Error::invalid_clause_argument(
                        Some(at),
                        "Cannot GROUP BY literal values",
                    ));
                }
                value = Some(resolved);
            }
        }

        let aggregation = self.aggregation();
        let (key, name, definition) = if let Some((index, item)) = selected {
            if let Some(key) = aggregation.select_item_keys.get(&index) {
                return Ok(key.clone());
            }
            let definition = aggregation.precomputed_definition(&item.resolved).cloned();
            (item.resolved.clone(), Arc::clone(&item.name), definition)
        } else {
            let value = value.expect("an item that selects none has a value");
            let name = output_alias
                .or_else(|| implicit_field_name(expr))
                .map_or_else(
                    || format!("$groupbycol{}", aggregation.group_by_list.len() + 1).into(),
                    Arc::from,
                );
            match aggregation.precomputed_column_of(&value) {
                Some(column) => {
                    let key = r::Expr::local_column_ref(column.clone());
                    (key, name, Some(value))
                }
                None => (value, name, None),
            }
        };

        if let Some(description) = types::ungroupable_description(key.ty()) {
            return Err(Error::type_mismatch(
                Some(at),
                format!("Grouping by expressions of type {description} is not allowed"),
            ));
        }
        self.reject_struct_group_by_key(&key)?;

        let aggregation = self.aggregation();
        let existing = if !from_grouping_set {
            aggregation.field_path_key(&key)
        } else if select_list.is_some() {
            aggregation.expression_key(&key)
        } else {
            aggregation.pipe_grouping_set_key(&key, at)?
        };
        let column = match existing.cloned() {
            Some(column) => column,
            None => {
                let producer = self.aggregation_column_producer(GROUP_BY_PRODUCER);
                self.add_group_key(producer, name, key, definition)
            }
        };
        if let Some((index, _)) = selected {
            self.aggregation_mut()
                .select_item_keys
                .insert(index, column.clone());
        }
        Ok(column)
    }

    /// The select list item whose alias `path` starts with.
    fn select_item_of_alias<'s>(
        &self,
        select_list: &SelectAliases<'s>,
        path: &ast::PathExpression,
        at: Span,
    ) -> Result<Option<(usize, &'s SelectItem<'s>)>> {
        let alias = &path.names[0].name;
        let Some(index) = select_list.find(alias, at)? else {
            return Ok(None);
        };
        let item = &select_list.items[index];
        self.reject_aggregate_or_analytic_group_key(item, alias, at)?;
        if path.names.len() != 1 {
            return Err(Error::invalid_clause_argument(
                Some(at),
                format!("Cannot GROUP BY field references from SELECT list alias {alias}"),
            ));
        }
        Ok(Some((index, item)))
    }

    fn select_item_at_ordinal<'s>(
        &self,
        select_list: Option<&SelectAliases<'s>>,
        ordinal: i64,
        at: Span,
    ) -> Result<(usize, &'s SelectItem<'s>)> {
        let invalid = |message| Err(Error::invalid_clause_argument(Some(at), message));
        let Some(select_list) = select_list else {
            return invalid("GROUP BY ordinal not allowed in pipe AGGREGATE".to_owned());
        };
        for (output, operator) in [
            (AggregationOutput::GraphReturn, "RETURN"),
            (AggregationOutput::GraphWith, "WITH"),
        ] {
            if self.aggregates_into(output) {
                return invalid(format!("GROUP BY ordinal is not allowed in {operator}"));
            }
        }
        let index = usize::try_from(ordinal).unwrap_or(0).wrapping_sub(1);
        let Some(item) = select_list.items.get(index) else {
            return invalid(format!(
                "GROUP BY is out of SELECT column number range: {ordinal}"
            ));
        };
        self.reject_aggregate_or_analytic_group_key(item, &ordinal.to_string(), at)?;
        Ok((index, item))
    }

    fn reject_aggregate_or_analytic_group_key(
        &self,
        item: &SelectItem<'_>,
        name: &str,
        at: Span,
    ) -> Result<()> {
        validate_aggregate_and_analytic_support(
            self.select_item_calls(item),
            item.calls_group_by_modifiers(),
            name,
            &ExprContext::clause("GROUP BY"),
            at,
        )
    }

    pub(super) fn reject_struct_group_by_key(&self, key: &r::Expr) -> Result<()> {
        if self.defers_body || self.aggregates_into(AggregationOutput::Pivot) {
            return Ok(());
        }
        reject_struct_group_by_key(key)
    }
}

impl Aggregation {
    /// The key a pipe AGGREGATE's grouping set shares with `key`, which needs every key to be
    /// comparable, since each distinct one is an output column.
    fn pipe_grouping_set_key(&self, key: &r::Expr, at: Span) -> Result<Option<&r::ResolvedColumn>> {
        let existing = self.expression_key(key);
        let mut keys = self.group_by_list.iter();
        if existing.is_none()
            && keys.any(|other| compare_for_group_by(key, &other.expr) == GroupKeyMatch::Unknown)
        {
            return Err(Error::invalid_clause_argument(
                Some(at),
                format!(
                    "Unable to check whether multiple grouping set expressions are equivalent, \
                     so the output column list cannot be determined; \
                     {EXTEND_TO_NAME_GROUPING_SET_EXPRESSIONS}"
                ),
            ));
        }
        Ok(existing)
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

struct SelectAliases<'a> {
    items: &'a [SelectItem<'a>],
    index: NameIndex,
}

impl<'a> SelectAliases<'a> {
    fn new(items: &'a [SelectItem<'a>]) -> Self {
        Self {
            items,
            index: NameIndex::new(items),
        }
    }

    fn find(&self, alias: &str, span: Span) -> Result<Option<usize>> {
        if is_internal_alias(alias) {
            return Ok(None);
        }
        let Some(at) = self.index.position(self.items, alias, 0) else {
            return Ok(None);
        };
        if self.index.position(self.items, alias, at + 1).is_some() {
            return Err(Error::name_ambiguous(
                Some(span),
                format!(
                    "Name {alias} in GROUP BY clause is ambiguous; it may refer to multiple \
                     columns in the SELECT-list"
                ),
            ));
        }
        Ok(Some(at))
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
    if let Some((column, names)) = field_path(expr) {
        out.push((column.clone(), names));
        return;
    }
    match expr {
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
        _ => {
            any_operand(expr, &mut |operand| {
                collect_field_paths(operand, out);
                false
            });
        }
    }
}

fn contains_volatile_function(expr: &r::Expr) -> bool {
    matches!(expr, r::Expr::FunctionCall { function, .. } if function.is_volatile())
        || any_operand(expr, &mut contains_volatile_function)
}

pub(crate) fn reject_struct_group_by_key(key: &r::Expr) -> Result<()> {
    if !matches!(key.ty(), Type::Struct(_)) {
        return Ok(());
    }
    let reject = |what: &str| {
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
        return reject("constructors");
    }
    if descendants(|e| matches!(e, r::Expr::Literal { ty, .. } if matches!(ty, Type::Struct(_)))) {
        return reject("literals");
    }
    Ok(())
}

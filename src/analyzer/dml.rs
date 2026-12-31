use super::aggregate::same_field_path;
use super::*;
use crate::catalog::Column;
use crate::resolved::visit::Node;

const INSERT_PRODUCER: &str = "$insert";
const INSERT_CAST_PRODUCER: &str = "$insert_cast";

fn is_unwritable_partition_column(column: &Column) -> bool {
    let named = |name, ty| column.name.eq_ignore_case(name) && column.ty == ty;
    column.is_pseudo
        && !column.is_writable
        && (named("_PARTITIONDATE", Type::Date) || named("_PARTITION_LOAD_TIME", Type::Timestamp))
}

fn verify_update_target_is_writable(target: &r::Expr, at: Span) -> Result<()> {
    let refused = match target {
        r::Expr::ColumnRef { .. } => return Ok(()),
        r::Expr::GetStructField { expr, .. } => return verify_update_target_is_writable(expr, at),
        r::Expr::GetJsonField { .. } => "modifying a JSON field",
        r::Expr::MakeStruct { .. } => "updating the entire row",
        r::Expr::Constant { constant, .. } => {
            let name = &constant.name;
            reject!(at, "Constant {name} cannot be used as a column to update")
        }
        // GoogleSQL fails an internal check here; no target path is known to do that.
        _ => {
            return Err(Error::unsupported(
                "`UPDATE ... SET` on a target that is not a column or a field of one",
            ));
        }
    };
    reject!(at, "UPDATE ... SET does not support {refused}")
}

impl Analyzer<'_> {
    pub(super) fn resolve_insert(&mut self, stmt: &ast::InsertStatement) -> Result<r::Statement> {
        let path = non_nested_target(&stmt.target, "INSERT")?;
        let (mut table_scan, scope) = self.scan_table_operand(path, None)?;
        table_scan.hint_list = self.resolve_hint(stmt.hint.as_ref())?;

        let insert_column_list = insert_columns(stmt, path, &table_scan, &scope)?;
        self.reject_version("INSERT", stmt.span, &stmt.version)?;
        self.defer_inserted_partition_column(&table_scan, &insert_column_list, "statement");

        if stmt.insert_mode != ast::InsertMode::Default {
            let error = invalid!("Unsupported INSERT statement mode.");
            self.deferred_errors.defer(Before::Rules, error);
        }

        let source = match &stmt.source {
            ast::InsertSource::Values(rows) => {
                let (mut row_list, scope) = (Vec::with_capacity(rows.len()), Scope::default());
                for row in rows {
                    row_list.push(self.resolve_insert_row(row, &insert_column_list, &scope)?);
                }
                r::InsertSource::Rows(row_list)
            }
            ast::InsertSource::Query(query) => {
                r::InsertSource::Query(self.resolve_insert_query(query, &insert_column_list)?)
            }
        };

        self.check_assert_rows_modified("INSERT", &stmt.assert_rows_modified)?;
        refuse(stmt.returning.as_ref())?;
        refuse(stmt.on_conflict.as_ref())?;

        Ok(r::Statement::Insert(r::InsertStmt {
            table_scan,
            insert_column_list,
            source,
        }))
    }

    fn resolve_insert_row(
        &mut self,
        row: &ast::InsertValuesRow,
        insert_columns: &[r::ResolvedColumn],
        scope: &Scope,
    ) -> Result<r::InsertRow> {
        check_column_count(row.span, row.values.len(), insert_columns.len())?;
        let mut value_list = Vec::with_capacity(insert_columns.len());
        for (value, column) in row.values.iter().zip(insert_columns) {
            let (ty, message) = (&column.ty, cannot_insert_into_column(&column.name));
            value_list.push(self.resolve_dml_value(value, ty, scope, "INSERT VALUES", &message)?);
        }
        Ok(r::InsertRow { value_list })
    }

    fn resolve_insert_query(
        &mut self,
        query: &ast::Query,
        insert_columns: &[r::ResolvedColumn],
    ) -> Result<r::QueryStmt> {
        let (scan, scope) = self.resolve_query(query, INSERT_PRODUCER)?;
        let output = columns_of(&scope.columns);
        check_column_count(query.span, output.len(), insert_columns.len())?;
        self.recorded_column_access.extend(&output);
        let targets = insert_columns
            .iter()
            .map(|column| (column, column.collation.clone()));
        self.assign_query(scan, &output, INSERT_CAST_PRODUCER, targets, |i, from, to| {
            let (from, ty) = (from.short_type_name(), to.ty.short_type_name());
            mismatch!(
                query.span,
                "Query column {} has type {from} which cannot be inserted into column {}, which \
                 has type {ty}",
                i + 1,
                to.name
            )
        })
    }

    pub(super) fn resolve_delete(&mut self, stmt: &ast::DeleteStatement) -> Result<r::Statement> {
        let (table_scan, scope) = self.resolve_dml_target("DELETE", &stmt.target)?;
        if let Some(using) = &stmt.using {
            let error = not_supported(using.name, using.span);
            return Err(self.missing_table_error().unwrap_or(error));
        }
        self.reject_version("DELETE", stmt.span, &stmt.target.version)?;
        let where_expr = self.resolve_dml_where("DELETE", stmt.span, &stmt.where_expr, &scope)?;
        self.check_assert_rows_modified("DELETE", &stmt.assert_rows_modified)?;
        refuse(stmt.returning.as_ref())?;

        Ok(r::Statement::Delete(r::DeleteStmt {
            table_scan,
            where_expr,
        }))
    }

    fn reject_version(
        &self,
        verb: &str,
        statement: Span,
        version: &Option<ast::NotSupported>,
    ) -> Result<()> {
        let error = match version {
            None => return Ok(()),
            Some(at) if verb == "DELETE" && at.name == "AtVersionClause" => {
                invalid!(at.span, "DELETE statement does not support AT clause")
            }
            Some(_) => invalid!(statement, "Version-aware DML is not supported"),
        };
        Err(self.missing_table_error().unwrap_or(error))
    }

    /// BigQuery reports a missing table before it refuses a clause that it only parses.
    fn missing_table_error(&self) -> Option<Error> {
        self.root
            .catalog_table_paths()
            .into_iter()
            .find_map(|table| self.find_table(table.path).err())
    }

    pub(super) fn resolve_update(&mut self, stmt: &ast::UpdateStatement) -> Result<r::Statement> {
        let (table_scan, target_scope) = self.resolve_dml_target("UPDATE", &stmt.target)?;
        self.reject_version("UPDATE", stmt.span, &stmt.target.version)?;

        let (from_scan, update_scope) = match &stmt.from {
            None => (None, target_scope.clone()),
            Some(from) => {
                let (scan, mut from_scope) = self.resolve_table_expr(&from.table)?;
                let columns = from_scope.columns.iter().map(NamedColumn::listed_anew);
                from_scope.columns = shared_names(columns);
                let (source, at) = ("FROM clause", from.span);
                let scope = scope_with_target(from_scope, source, at, "UPDATE", &target_scope)?;
                (Some(scan), scope)
            }
        };

        let where_expr =
            self.resolve_dml_where("UPDATE", stmt.span, &stmt.where_expr, &update_scope)?;
        self.check_assert_rows_modified("UPDATE", &stmt.assert_rows_modified)?;
        refuse(stmt.returning.as_ref())?;
        let scopes = [&target_scope, &update_scope];
        let update_item_list = self.resolve_update_items(&stmt.items, &table_scan, scopes, true)?;

        Ok(r::Statement::Update(r::UpdateStmt {
            table_scan,
            where_expr,
            update_item_list,
            from_scan,
        }))
    }

    fn resolve_update_items(
        &mut self,
        items: &ast::UpdateItemList,
        table_scan: &r::TableScan,
        [target_scope, update_scope]: [&Scope; 2],
        allows_nested: bool,
    ) -> Result<Vec<r::UpdateItem>> {
        let mut targets = Vec::with_capacity(items.items.len());
        let mut resolved = Vec::with_capacity(items.items.len());
        for item in &items.items {
            let set = match &item.value {
                ast::UpdateItemValue::SetValue(set) => set,
                ast::UpdateItemValue::Nested(_) if allows_nested => {
                    let error = invalid!("Nested UPDATE not yet supported.");
                    self.deferred_errors.defer(Before::Rules, error);
                    continue;
                }
                ast::UpdateItemValue::Nested(_) => {
                    reject!(item.span, "Merge does not support nested DML statements");
                }
            };
            let target = self.in_context("UPDATE clause", |a| {
                a.resolve_update_target(&set.target, target_scope)
            })?;
            if let Some(r::Expr::ColumnRef { column, .. }) = field_prefixes(&target).last()
                && let Some(column) = catalog_column(table_scan, column)
            {
                verify_writable(column, "UPDATE", set.target.span())?;
                if is_unwritable_partition_column(column) {
                    let error = invalid!("Unsupported column in UPDATE statement.");
                    self.deferred_errors.defer(Before::Query, error);
                }
            }
            verify_update_item_overlap(&set.target, &target, &targets, &resolved)?;
            let message = |target: &str, arg: &str| {
                let path = generalized_path_string(&set.target);
                format!("Value of type {arg} cannot be assigned to {path}, which has type {target}")
            };
            let (ty, clause) = (target.ty(), "UPDATE clause");
            let set_value =
                self.resolve_dml_value(&set.value, ty, update_scope, clause, &message)?;
            if matches!(set_value, r::DmlValue::Default(_))
                && !matches!(target, r::Expr::ColumnRef { .. })
            {
                let error = invalid!("SET a struct field to DEFAULT is not supported in UPDATE.");
                self.deferred_errors.defer(Before::Rules, error);
            }
            targets.push(&set.target);
            resolved.push(r::UpdateItem { target, set_value });
        }
        Ok(resolved)
    }

    fn resolve_update_target(&mut self, target: &ast::Expr, scope: &Scope) -> Result<r::Expr> {
        self.one_level_deeper(|analyzer| match target {
            ast::Expr::Path(path) => {
                let resolved = analyzer.resolve_expr(target, scope)?;
                verify_update_target_is_writable(&resolved, path.span)?;
                Ok(resolved)
            }
            ast::Expr::DotIdentifier { expr, name, .. } => {
                let base = analyzer.resolve_update_target(expr, scope)?;
                expr::name::get_struct_field(base, name)
            }
            ast::Expr::DotGeneralizedField { path, .. } => Err(invalid!(
                path.span,
                "UPDATE ... SET does not support generalized field access"
            )),
            ast::Expr::ArrayElement {
                array, position, ..
            } => {
                let base = analyzer.resolve_update_target(array, scope)?;
                let modified = match base.ty() {
                    Type::Array(_) => "array modification with []".to_owned(),
                    ty => format!("value modification with [] for type {ty:#}"),
                };
                reject!(
                    position.span(),
                    "UPDATE ... SET does not support {modified}"
                )
            }
            other => unreachable!(
                "an UPDATE target is one of the path variants above: {:?}",
                other.span()
            ),
        })
    }

    pub(super) fn resolve_merge(&mut self, stmt: &ast::MergeStatement) -> Result<r::Statement> {
        let (table_scan, target_scope) =
            self.scan_table_operand(&stmt.target, stmt.alias.as_ref())?;
        if let Some(at) = &stmt.version {
            let error = invalid!(at.span, "MERGE statement does not support AT clause");
            return Err(self.missing_table_error().unwrap_or(error));
        }
        let (from_scan, source_scope) = self.resolve_table_expr(&stmt.source)?;
        self.dropped_an_alias = true;

        let (scope, at) = (source_scope.clone(), stmt.source.span());
        let all_scope = scope_with_target(scope, "source", at, "MERGE", &target_scope)?;
        let merge_expr = self.resolve_expr_in("merge condition", &stmt.on, &all_scope)?;
        let merge_expr = self.coerce_to_bool(merge_expr, "merge condition", stmt.on.span())?;

        let mut when_clause_list = Vec::with_capacity(stmt.when_clauses.len());
        let scopes = [&all_scope, &target_scope, &source_scope];
        for clause in &stmt.when_clauses {
            when_clause_list.push(self.resolve_merge_when(clause, &table_scan, scopes)?);
        }
        // BigQuery reads the columns that the clauses update before those that they insert.
        for clause in &when_clause_list {
            if let r::MergeAction::Insert { column_list, .. } = &clause.action {
                self.defer_inserted_partition_column(&table_scan, column_list, "clause");
            }
        }
        Ok(r::Statement::Merge(r::MergeStmt {
            table_scan,
            from_scan,
            merge_expr,
            when_clause_list,
        }))
    }

    fn resolve_merge_when(
        &mut self,
        clause: &ast::MergeWhenClause,
        table_scan: &r::TableScan,
        [all_scope, target_scope, source_scope]: [&Scope; 3],
    ) -> Result<r::MergeWhen> {
        let match_type = clause.match_type;
        let visible_scope = match match_type {
            ast::MergeMatchType::Matched => all_scope,
            ast::MergeMatchType::NotMatchedBySource => target_scope,
            ast::MergeMatchType::NotMatchedByTarget => source_scope,
        };
        let match_expr = if let Some(condition) = &clause.condition {
            let resolved = self.resolve_expr_in("match condition", condition, visible_scope)?;
            let resolved = self.coerce_to_bool(resolved, "match condition", condition.span())?;
            self.defer_correlated_subquery(Node::Expr(&resolved), "WHEN");
            Some(resolved)
        } else {
            None
        };

        let by_target = match_type == ast::MergeMatchType::NotMatchedByTarget;
        let misplaced = match &clause.action.kind {
            ast::MergeActionKind::Update(_) if by_target => Some("UPDATE is not allowed"),
            ast::MergeActionKind::Delete if by_target => Some("DELETE is not allowed"),
            ast::MergeActionKind::Insert { .. } if !by_target => Some("INSERT is only allowed"),
            _ => None,
        };
        if let Some(misplaced) = misplaced {
            reject!(
                clause.action.span,
                "{misplaced} for NOT MATCHED BY TARGET clause"
            );
        }

        let action = match &clause.action.kind {
            ast::MergeActionKind::Update(items) => {
                let scopes = [target_scope, visible_scope];
                let items = self.resolve_update_items(items, table_scan, scopes, false)?;
                for item in &items {
                    self.defer_correlated_subquery(Node::DmlValue(&item.set_value), "UPDATE");
                }
                r::MergeAction::Update(items)
            }
            ast::MergeActionKind::Insert { columns, row } => {
                let column_list = match columns {
                    None => writable_columns(table_scan, target_scope, clause.action.span)?,
                    Some(list) => listed_columns(list.iter(), None, table_scan, target_scope)?,
                };
                let row = self.resolve_merge_insert_row(row, &column_list, source_scope)?;
                self.defer_correlated_subquery(Node::InsertRow(&row), "INSERT");
                r::MergeAction::Insert { column_list, row }
            }
            ast::MergeActionKind::Delete => r::MergeAction::Delete,
        };
        Ok(r::MergeWhen {
            match_type,
            match_expr,
            action,
        })
    }

    fn defer_inserted_partition_column(
        &mut self,
        scan: &r::TableScan,
        columns: &[r::ResolvedColumn],
        clause: &str,
    ) {
        let mut columns = columns.iter().map(|column| insert_column(scan, column));
        if let Some(Column { name, .. }) = columns.find(|it| is_unwritable_partition_column(it)) {
            let error = invalid!("Unsupported column '{name}' in INSERT {clause}.");
            self.deferred_errors.defer(Before::Query, error);
        }
    }

    fn defer_correlated_subquery(&mut self, root: Node<'_>, clause: &str) {
        let is_correlated = |node| {
            matches!(node, Node::Expr(r::Expr::SubqueryExpr(subquery))
                if !subquery.parameter_list.is_empty())
        };
        if root.descendants().any(is_correlated) {
            let error = invalid!("Correlated Subquery is unsupported in {clause} clause.");
            self.deferred_errors.defer(Before::Declaration, error);
        }
    }

    fn resolve_merge_insert_row(
        &mut self,
        row: &ast::InsertValuesRow,
        insert_columns: &[r::ResolvedColumn],
        source_scope: &Scope,
    ) -> Result<r::InsertRow> {
        if !row.values.is_empty() {
            return self.resolve_insert_row(row, insert_columns, source_scope);
        }
        check_column_count(row.span, source_scope.columns.len(), insert_columns.len())?;
        let mut value_list = Vec::with_capacity(insert_columns.len());
        for (source, target) in source_scope.columns.iter().zip(insert_columns) {
            let value = r::Expr::local_column_ref(source.column.clone());
            let message = cannot_insert_into_column(&target.name);
            value_list.push(self.coerce_dml_value(value, &target.ty, row.span, &message)?);
        }
        Ok(r::InsertRow { value_list })
    }

    fn resolve_dml_target(
        &mut self,
        statement: &str,
        target: &ast::DmlTarget,
    ) -> Result<(r::TableScan, Scope)> {
        let path = non_nested_target(&target.path, statement)?;
        let (mut table_scan, scope) = self.scan_table_operand(path, target.alias.as_ref())?;
        table_scan.hint_list = self.resolve_hint(target.hint.as_ref())?;
        if let Some(offset) = &target.with_offset {
            reject!(
                offset.span,
                "Non-nested {statement} statement does not support WITH OFFSET"
            );
        }
        Ok((table_scan, scope))
    }

    fn resolve_dml_where(
        &mut self,
        statement: &str,
        span: Span,
        where_expr: &Option<ast::Expr>,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let Some(expr) = where_expr else {
            reject!(span, "{statement} must have a WHERE clause");
        };
        let clause = if statement == "UPDATE" {
            "UPDATE scope"
        } else {
            "WHERE clause"
        };
        let resolved = self.resolve_expr_in(clause, expr, scope)?;
        self.coerce_to_bool(resolved, "WHERE clause", expr.span())
    }

    fn resolve_dml_value(
        &mut self,
        value: &ast::Expr,
        target: &Type,
        scope: &Scope,
        clause: &'static str,
        message: &dyn Fn(&str, &str) -> String,
    ) -> Result<r::DmlValue> {
        if let ast::Expr::DefaultLiteral { .. } = value {
            return Ok(r::DmlValue::Default(target.clone()));
        }
        let resolved = self.resolve_expr_in(clause, value, scope)?;
        self.coerce_dml_value(resolved, target, value.span(), message)
    }

    fn coerce_dml_value(
        &self,
        resolved: r::Expr,
        target: &Type,
        span: Span,
        message: &dyn Fn(&str, &str) -> String,
    ) -> Result<r::DmlValue> {
        self.coerce_expr_to_type(resolved, target, Some(span), message)
            .map(r::DmlValue::Value)
    }

    /// BigQuery rejects the clause after resolution.
    fn check_assert_rows_modified(
        &mut self,
        statement: &str,
        assert: &Option<ast::ExprClause>,
    ) -> Result<()> {
        if let Some(clause) = assert {
            let error = invalid!("Unsupported {statement} statement.");
            self.deferred_errors.defer(Before::Rules, error);
            self.resolve_limit_operand(&clause.expr, &Scope::default(), "ASSERT_ROWS_MODIFIED")?;
        }
        Ok(())
    }
}

fn insert_columns(
    stmt: &ast::InsertStatement,
    path: &ast::PathExpression,
    table_scan: &r::TableScan,
    scope: &Scope,
) -> Result<Vec<r::ResolvedColumn>> {
    let Some(list) = &stmt.columns else {
        let mut names = scope.columns.iter().map(|column| &column.name);
        if let Some(name) = names.find(|name| columns_named(scope, name).nth(1).is_some()) {
            return Err(ambiguous_column(name, stmt.span));
        }
        return writable_columns(table_scan, scope, stmt.span);
    };
    let names = list.items.iter().map(|item| &item.identifier);
    let columns = listed_columns(names, Some(path), table_scan, scope)?;
    refuse(list.iter().find_map(|item| item.using.as_deref()))?;
    Ok(columns)
}

fn columns_named<'a>(scope: &'a Scope, name: &'a str) -> impl Iterator<Item = &'a NamedColumn> {
    let columns = scope.columns.iter().chain(scope.pseudo_columns.iter());
    columns.filter(move |column| column.name.eq_ignore_case(name))
}

/// The columns an INSERT statement into `path`, or an INSERT action of MERGE, lists.
fn listed_columns<'a>(
    names: impl Iterator<Item = &'a ast::Identifier>,
    path: Option<&ast::PathExpression>,
    table_scan: &r::TableScan,
    scope: &Scope,
) -> Result<Vec<r::ResolvedColumn>> {
    let mut listed = Vec::with_capacity(names.size_hint().0);
    let mut seen = NameSet::default();
    for ast::Identifier { name, span: at } in names {
        if !seen.insert(name) {
            let duplicate = match path {
                Some(_) => "INSERT has columns with duplicate name",
                None => "MERGE has INSERT operation with duplicated column names",
            };
            reject!(*at, "{duplicate}: {name}");
        }
        let mut matches = columns_named(scope, name);
        let Some(named) = matches.next() else {
            let table = path.map_or_else(
                || "target table ".to_owned(),
                |path| format!("table {path}"),
            );
            return Err(not_found!(*at, "Column {name} is not present in {table}"));
        };
        if path.is_some() && matches.next().is_some() {
            return Err(ambiguous_column(name, *at));
        }
        verify_writable(insert_column(table_scan, &named.column), "INSERT", *at)?;
        listed.push(named.column.clone());
    }
    Ok(listed)
}

fn non_nested_target<'a>(
    target: &'a ast::Expr,
    statement: &str,
) -> Result<&'a ast::PathExpression> {
    if let ast::Expr::Path(path) = target {
        return Ok(path);
    }
    let mut expr = target;
    let span = loop {
        let (lhs, rhs): (&ast::Expr, Span) = match expr {
            ast::Expr::DotGeneralizedField { expr, path, .. } => (expr, path.span),
            ast::Expr::DotIdentifier { expr, name, .. } => (expr, name.span),
            ast::Expr::ArrayElement {
                array, position, ..
            } => (array, position.span()),
            other => break other.span(),
        };
        if matches!(lhs, ast::Expr::Path(_)) {
            break rhs;
        }
        expr = lhs;
    };
    Err(invalid!(
        span,
        "Non-nested {statement} statement requires a table name"
    ))
}

fn verify_update_item_overlap(
    target_ast: &ast::Expr,
    target: &r::Expr,
    earlier_targets: &[&ast::Expr],
    earlier: &[r::UpdateItem],
) -> Result<()> {
    for (prior_ast, r::UpdateItem { target: prior, .. }) in earlier_targets.iter().zip(earlier) {
        let conflict = if same_field_path(target, prior) {
            "assigned more than once".to_string()
        } else if field_prefixes(target).any(|prefix| same_field_path(prefix, prior))
            || field_prefixes(prior).any(|prefix| same_field_path(prefix, target))
        {
            format!("overlaps with {}", generalized_path_string(prior_ast))
        } else {
            continue;
        };
        let item = generalized_path_string(target_ast);
        reject!(target_ast.span(), "Update item {item} {conflict}");
    }
    Ok(())
}

/// `path`, then the paths left by removing its last fields one at a time.
fn field_prefixes(path: &r::Expr) -> impl Iterator<Item = &r::Expr> {
    std::iter::successors(Some(path), |path| match path {
        r::Expr::GetStructField { expr, .. } | r::Expr::GetJsonField { expr, .. } => Some(expr),
        _ => None,
    })
}

fn generalized_path_string(path: &ast::Expr) -> String {
    match path {
        ast::Expr::Path(path) => path.to_sql(),
        ast::Expr::DotIdentifier { expr, name, .. } => {
            let field = to_identifier_literal(&name.name);
            format!("{}.{field}", generalized_path_string(expr))
        }
        other => unreachable!(
            "`resolve_update_target` rejects a target other than a path: {:?}",
            other.span()
        ),
    }
}

fn verify_writable(column: &Column, statement: &str, at: Span) -> Result<()> {
    if column.is_writable || is_unwritable_partition_column(column) {
        return Ok(());
    }
    let name = &column.name;
    reject!(
        at,
        "Cannot {statement} value on non-writable column: {name}"
    )
}

fn writable_columns(
    table_scan: &r::TableScan,
    scope: &Scope,
    at: Span,
) -> Result<Vec<r::ResolvedColumn>> {
    let columns = scope.columns.iter().map(|named| &named.column);
    let columns = columns.filter(|column| insert_column(table_scan, column).is_writable);
    let columns = Vec::from_iter(columns.cloned());
    if columns.is_empty() {
        reject!(at, "No writable column in target table");
    }
    Ok(columns)
}

fn insert_column<'a>(table_scan: &'a r::TableScan, column: &r::ResolvedColumn) -> &'a Column {
    catalog_column(table_scan, column)
        .expect("an INSERT column is in the target scan's column_list")
}

fn catalog_column<'a>(
    table_scan: &'a r::TableScan,
    column: &r::ResolvedColumn,
) -> Option<&'a Column> {
    let mut scanned = table_scan.column_list.iter();
    let position = scanned.position(|scanned| scanned.id == column.id)?;
    Some(&table_scan.table.columns[table_scan.column_index_list[position]])
}

fn ambiguous_column(name: &str, span: Span) -> Error {
    invalid!(span, "Column {name} is ambiguous and cannot be referenced")
}

fn cannot_insert_into_column(name: &str) -> impl Fn(&str, &str) -> String + '_ {
    move |target, arg| {
        format!(
            "Value has type {arg} which cannot be inserted into column {name}, which has type \
             {target}"
        )
    }
}

fn check_column_count(span: Span, has: usize, expected: usize) -> Result<()> {
    if has != expected {
        reject!(
            span,
            "Inserted row has wrong column count; Has {has}, expected {expected}"
        );
    }
    Ok(())
}

/// The names of `scope`, the `source` of a `statement`, followed by those of its target.
fn scope_with_target(
    scope: Scope,
    source: &str,
    at: Span,
    statement: &str,
    target: &Scope,
) -> Result<Scope> {
    scope.append(target, |alias| {
        let alias = to_identifier_literal(alias);
        invalid!(
            at,
            "Alias {alias} in the {source} was already defined as the {statement} target"
        )
    })
}

use super::ddl::AssignedColumn;
use super::{Analyzer, NamedColumn, Scope, TableNames, columns_of, prune, types};
use crate::ascii::EqIgnoreCase as _;
use crate::ascii::NameSet;
use crate::ast;
use crate::bigquery::ddl_pseudo_column::is_unwritable_partition_date;
use crate::bigquery::deferred_errors::Before;
use crate::error::{Error, Result, Span};
use crate::hash::FastMap;
use crate::lexer::keyword::to_identifier_literal;
use crate::resolved as r;
use crate::resolved::visit::{Node, Visitable};
use crate::types::Type;
use std::rc::Rc;

const INSERT_PRODUCER: &str = "$insert";
const INSERT_CAST_PRODUCER: &str = "$insert_cast";

fn verify_update_target_is_writable(target: &r::Expr, at: Span) -> Result<()> {
    match target {
        r::Expr::ColumnRef { .. } => Ok(()),
        r::Expr::GetStructField { expr, .. } => verify_update_target_is_writable(expr, at),
        r::Expr::GetJsonField { .. } => Err(invalid!(
            at,
            "UPDATE ... SET does not support modifying a JSON field"
        )),
        r::Expr::MakeStruct { .. } => Err(invalid!(
            at,
            "UPDATE ... SET does not support updating the entire row"
        )),
        r::Expr::Constant { constant, .. } => Err(invalid!(
            at,
            "Constant {} cannot be used as a column to update",
            constant.name
        )),
        // GoogleSQL fails an internal check on any other target; no target path is known to
        // resolve to one.
        _ => Err(Error::unsupported(
            "`UPDATE ... SET` on a target that is not a column or a field of one",
        )),
    }
}

fn element_update_error(ty: &Type, at: Span) -> Error {
    match ty {
        Type::Array(_) => {
            invalid!(
                at,
                "UPDATE ... SET does not support array modification with []"
            )
        }
        _ => invalid!(
            at,
            "UPDATE ... SET does not support value modification with [] for type {}",
            ty.short_type_name()
        ),
    }
}

impl Analyzer<'_> {
    pub(super) fn resolve_insert(&mut self, stmt: &ast::InsertStatement) -> Result<r::Statement> {
        let path = non_nested_target(&stmt.target, "INSERT")?;
        let (mut table_scan, names) = self.scan_table(path, None)?;
        table_scan.hint_list = self.resolve_hint(stmt.hint.as_ref())?;

        let insert_column_list = insert_columns(stmt, path, &table_scan, &names)?;
        self.defer_inserted_partition_date(&table_scan, &insert_column_list, "statement");

        if stmt.insert_mode != ast::InsertMode::Default {
            self.deferred_errors.defer(
                Before::Rules,
                invalid!("Unsupported INSERT statement mode."),
            );
        }

        let source = match stmt.source.as_ref() {
            Some(ast::InsertSource::Values(rows)) => {
                let mut row_list = Vec::with_capacity(rows.len());
                for row in rows {
                    row_list.push(self.resolve_insert_row(
                        row,
                        &insert_column_list,
                        &Scope::default(),
                    )?);
                }
                r::InsertSource::Rows(row_list)
            }
            Some(ast::InsertSource::Query(q)) => {
                let (query, output_column_list) =
                    self.resolve_insert_query(q, &insert_column_list)?;
                r::InsertSource::Query {
                    query,
                    output_column_list,
                }
            }
            None => {
                return Err(Error::unsupported(
                    "pipe `|> INSERT` resolution (the rows come from the pipe input)",
                ));
            }
        };

        self.check_assert_and_returning("INSERT", &stmt.assert_rows_modified, &stmt.returning)?;
        reject_on_conflict(&stmt.on_conflict)?;

        let mut access = AccessList::default();
        access.record_writes(&insert_column_list);
        for row in source.row_list() {
            row.value_list
                .iter()
                .for_each(|value| access.record_value(value));
        }
        let mut insert = r::InsertStmt {
            hint_list: Vec::new(),
            table_scan,
            insert_column_list,
            source,
            column_access_list: Vec::new(),
        };
        self.prune_columns(&mut insert);
        insert.column_access_list = access.list_for(&insert.table_scan);
        Ok(r::Statement::Insert(insert))
    }

    fn resolve_insert_row(
        &mut self,
        row: &ast::InsertValuesRow,
        insert_columns: &[r::ResolvedColumn],
        scope: &Scope,
    ) -> Result<r::InsertRow> {
        if row.values.len() != insert_columns.len() {
            return Err(wrong_column_count(
                row.span,
                row.values.len(),
                insert_columns.len(),
            ));
        }
        let mut value_list = Vec::with_capacity(row.values.len());
        for (value, column) in row.values.iter().zip(insert_columns) {
            value_list.push(self.resolve_dml_value(
                value,
                &column.ty,
                scope,
                "INSERT VALUES",
                &cannot_insert_into_column(&column.name),
            )?);
        }
        Ok(r::InsertRow { value_list })
    }

    fn resolve_insert_query(
        &mut self,
        query: &ast::Query,
        insert_columns: &[r::ResolvedColumn],
    ) -> Result<(r::Scan, Vec<r::ResolvedColumn>)> {
        let (scan, scope) = self.resolve_query(query, INSERT_PRODUCER)?;
        let output = columns_of(&scope.columns);
        if output.len() != insert_columns.len() {
            return Err(wrong_column_count(
                query.span,
                output.len(),
                insert_columns.len(),
            ));
        }
        self.recorded_column_access
            .extend(output.iter().map(|column| column.id));
        let mut needs_cast = false;
        for (i, (from, to)) in output.iter().zip(insert_columns).enumerate() {
            if from.ty.equals(&to.ty) {
                continue;
            }
            if !types::type_is_assignable(&from.ty, &to.ty)
                && !super::produces_untyped_literal(&scan, from)
            {
                return Err(Error::type_mismatch(
                    query.span,
                    format!(
                        "Query column {} has type {} which cannot be inserted into column {}, \
                         which has type {}",
                        i + 1,
                        from.ty.short_type_name(),
                        to.name,
                        to.ty.short_type_name()
                    ),
                ));
            }
            needs_cast = true;
        }
        if !needs_cast {
            return Ok((scan, output));
        }
        let assignments = output
            .iter()
            .zip(insert_columns)
            .map(|(from, to)| AssignedColumn {
                source: from,
                ty: &to.ty,
                collation: to.collation.clone(),
            });
        self.cast_query_output_to_assigned_types(scan, INSERT_CAST_PRODUCER, assignments)
    }

    pub(super) fn resolve_delete(&mut self, stmt: &ast::DeleteStatement) -> Result<r::Statement> {
        let (table_scan, scope) = self.resolve_dml_target(
            "DELETE",
            &stmt.target,
            &stmt.alias,
            &stmt.hint,
            &stmt.with_offset,
        )?;
        if let Some(using) = &stmt.using {
            return Err(self.missing_table_error().unwrap_or_else(|| {
                invalid!(using.span, "DELETE with USING clause is not supported")
            }));
        }
        let where_expr = self.resolve_dml_where("DELETE", stmt.span, &stmt.where_expr, &scope)?;
        self.check_assert_and_returning("DELETE", &stmt.assert_rows_modified, &stmt.returning)?;

        let mut access = AccessList::default();
        access.record_reads(&where_expr);
        let mut delete = r::DeleteStmt {
            hint_list: Vec::new(),
            table_scan,
            column_access_list: Vec::new(),
            where_expr,
        };
        self.prune_columns(&mut delete);
        delete.column_access_list = access.list_for(&delete.table_scan);
        Ok(r::Statement::Delete(delete))
    }

    /// BigQuery parses a DELETE's USING clause but looks up every table the statement names
    /// before it rejects the clause.
    fn missing_table_error(&self) -> Option<Error> {
        self.prefetch
            .root
            .into_iter()
            .flat_map(ast::visit::Node::catalog_table_paths)
            .find_map(|table| self.find_table(table.path).err())
    }

    pub(super) fn resolve_truncate(
        &mut self,
        stmt: &ast::TruncateStatement,
    ) -> Result<r::Statement> {
        if stmt.where_expr.is_some() {
            reject!(
                stmt.span,
                "TRUNCATE TABLE with WHERE clause is not supported."
            );
        }
        let (table_scan, _) = self.scan_table(&stmt.target, None)?;
        Ok(r::Statement::Truncate(r::TruncateStmt {
            hint_list: Vec::new(),
            table_scan,
        }))
    }

    pub(super) fn resolve_update(&mut self, stmt: &ast::UpdateStatement) -> Result<r::Statement> {
        let (table_scan, target_scope) = self.resolve_dml_target(
            "UPDATE",
            &stmt.target,
            &stmt.alias,
            &stmt.hint,
            &stmt.with_offset,
        )?;

        let (from_scan, update_scope) = match &stmt.from {
            None => (None, target_scope.clone()),
            Some(from) => {
                let (scan, from_scope) = self.resolve_table_expr(&from.table)?;
                let scope = scope_with_target(
                    from_scope,
                    "FROM clause",
                    from.span,
                    "UPDATE",
                    &target_scope,
                )?;
                (Some(scan), scope)
            }
        };

        let where_expr =
            self.resolve_dml_where("UPDATE", stmt.span, &stmt.where_expr, &update_scope)?;
        self.check_assert_and_returning("UPDATE", &stmt.assert_rows_modified, &stmt.returning)?;
        let update_item_list = self.resolve_update_items(
            &stmt.items,
            &table_scan,
            &target_scope,
            &update_scope,
            true,
        )?;

        let mut access = AccessList::default();
        access.record_reads(&where_expr);
        access.record_updates(&update_item_list);
        let mut update = r::UpdateStmt {
            hint_list: Vec::new(),
            table_scan,
            column_access_list: Vec::new(),
            where_expr,
            update_item_list,
            from_scan,
        };
        self.prune_columns(&mut update);
        update.column_access_list = access.list_for(&update.table_scan);
        Ok(r::Statement::Update(update))
    }

    fn resolve_update_items(
        &mut self,
        items: &ast::UpdateItemList,
        table_scan: &r::TableScan,
        target_scope: &Scope,
        update_scope: &Scope,
        allows_nested: bool,
    ) -> Result<Vec<r::UpdateItem>> {
        let mut targets = Vec::with_capacity(items.items.len());
        let mut resolved = Vec::with_capacity(items.items.len());
        for item in &items.items {
            let set = match &item.value {
                ast::UpdateItemValue::SetValue(set) => set,
                ast::UpdateItemValue::Nested(_) if allows_nested => {
                    self.deferred_errors
                        .defer(Before::Rules, invalid!("Nested UPDATE not yet supported."));
                    continue;
                }
                ast::UpdateItemValue::Nested(_) => {
                    reject!(item.span, "Merge does not support nested DML statements");
                }
            };
            let target = self.in_context("UPDATE clause", |a| {
                a.resolve_update_target(&set.target, target_scope)
            })?;
            if let Some(column) = updated_column(&target)
                && let Some(column) = catalog_column(table_scan, column)
            {
                verify_writable(column, "UPDATE", set.target.span())?;
                if is_unwritable_partition_date(column) {
                    self.deferred_errors.defer(
                        Before::Declaration,
                        invalid!("Unsupported column in UPDATE statement."),
                    );
                }
            }
            verify_update_item_overlap(&set.target, &target, &targets, &resolved)?;
            let set_value = self.resolve_dml_value(
                &set.value,
                target.ty(),
                update_scope,
                "UPDATE clause",
                &|target, arg| {
                    format!(
                        "Value of type {arg} cannot be assigned to {}, which has type {target}",
                        generalized_path_string(&set.target),
                    )
                },
            )?;
            if matches!(set_value, r::DmlValue::Default(_))
                && !matches!(target, r::Expr::ColumnRef { .. })
            {
                self.deferred_errors.defer(
                    Before::Rules,
                    invalid!("SET a struct field to DEFAULT is not supported in UPDATE."),
                );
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
                super::expr::name::get_struct_field(base, name)
            }
            ast::Expr::DotGeneralizedField { path, .. } => Err(invalid!(
                path.span,
                "UPDATE ... SET does not support generalized field access"
            )),
            ast::Expr::ArrayElement {
                array, position, ..
            } => {
                let base = analyzer.resolve_update_target(array, scope)?;
                Err(element_update_error(base.ty(), position.span()))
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
        let (from_scan, source_scope) = self.resolve_table_expr(&stmt.source)?;

        let all_scope = scope_with_target(
            source_scope.clone(),
            "source",
            stmt.source.span(),
            "MERGE",
            &target_scope,
        )?;
        let merge_expr = self.resolve_expr_in("merge condition", &stmt.on, &all_scope)?;
        let merge_expr = self.coerce_to_bool(merge_expr, "merge condition", stmt.on.span())?;

        let mut when_clause_list = Vec::with_capacity(stmt.when_clauses.len());
        let mut access = AccessList::default();
        access.record_reads(&merge_expr);

        for clause in &stmt.when_clauses {
            let match_type = clause.match_type;
            let visible_scope = match match_type {
                ast::MergeMatchType::Matched => &all_scope,
                ast::MergeMatchType::NotMatchedBySource => &target_scope,
                ast::MergeMatchType::NotMatchedByTarget => &source_scope,
            };

            let match_expr = clause
                .condition
                .as_ref()
                .map(|condition| {
                    let resolved =
                        self.resolve_expr_in("match condition", condition, visible_scope)?;
                    self.coerce_to_bool(resolved, "match condition", condition.span())
                })
                .transpose()?;
            if let Some(expr) = &match_expr {
                access.record_reads(expr);
                self.defer_correlated_subquery(Node::Expr(expr), "WHEN");
            }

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

            let mut insert_column_list = Vec::new();
            let mut insert_row = None;
            let mut update_item_list = Vec::new();
            let action_type = match &clause.action.kind {
                ast::MergeActionKind::Update(items) => {
                    update_item_list = self.resolve_update_items(
                        items,
                        &table_scan,
                        &target_scope,
                        visible_scope,
                        false,
                    )?;
                    access.record_updates(&update_item_list);
                    for item in &update_item_list {
                        self.defer_correlated_subquery(Node::DmlValue(&item.set_value), "UPDATE");
                    }
                    r::MergeActionType::Update
                }
                ast::MergeActionKind::Insert { columns, row } => {
                    insert_column_list = match columns {
                        None => writable_columns(
                            &table_scan,
                            &target_scope.columns,
                            clause.action.span,
                        )?,
                        Some(list) => listed_columns(
                            list.iter(),
                            None,
                            &table_scan,
                            &target_scope.columns,
                            &target_scope.pseudo_columns,
                        )?,
                    };
                    self.defer_inserted_partition_date(&table_scan, &insert_column_list, "clause");
                    let row =
                        self.resolve_merge_insert_row(row, &insert_column_list, &source_scope)?;
                    self.defer_correlated_subquery(Node::InsertRow(&row), "INSERT");
                    access.record_writes(&insert_column_list);
                    row.value_list
                        .iter()
                        .for_each(|value| access.record_value(value));
                    insert_row = Some(row);
                    r::MergeActionType::Insert
                }
                ast::MergeActionKind::Delete => r::MergeActionType::Delete,
            };

            when_clause_list.push(r::MergeWhen {
                match_type,
                match_expr,
                action_type,
                insert_column_list,
                insert_row,
                update_item_list,
            });
        }

        let mut merge = r::MergeStmt {
            hint_list: Vec::new(),
            table_scan,
            column_access_list: Vec::new(),
            from_scan,
            merge_expr,
            when_clause_list,
        };
        self.prune_columns(&mut merge);
        merge.column_access_list = access.list_for(&merge.table_scan);
        Ok(r::Statement::Merge(merge))
    }

    fn defer_inserted_partition_date(
        &mut self,
        scan: &r::TableScan,
        columns: &[r::ResolvedColumn],
        clause: &str,
    ) {
        let mut columns = columns.iter().map(|column| insert_column(scan, column));
        if columns.any(is_unwritable_partition_date) {
            self.deferred_errors.defer(
                Before::Declaration,
                invalid!("Unsupported column '_PARTITIONDATE' in INSERT {clause}."),
            );
        }
    }

    fn defer_correlated_subquery(&mut self, root: Node<'_>, clause: &str) {
        let is_correlated = |node| {
            matches!(node, Node::Expr(r::Expr::SubqueryExpr(subquery))
                if !subquery.parameter_list.is_empty())
        };
        if root.descendants().any(is_correlated) {
            self.deferred_errors.defer(
                Before::Declaration,
                invalid!("Correlated Subquery is unsupported in {clause} clause."),
            );
        }
    }

    fn resolve_merge_insert_row(
        &mut self,
        row: &ast::InsertValuesRow,
        insert_columns: &[r::ResolvedColumn],
        source_scope: &Scope,
    ) -> Result<r::InsertRow> {
        if row.values.is_empty() {
            if source_scope.columns.len() != insert_columns.len() {
                return Err(wrong_column_count(
                    row.span,
                    source_scope.columns.len(),
                    insert_columns.len(),
                ));
            }
            let mut value_list = Vec::with_capacity(insert_columns.len());
            for (source, target) in source_scope.columns.iter().zip(insert_columns) {
                let value = r::Expr::local_column_ref(source.column.clone());
                value_list.push(self.coerce_dml_value(
                    value,
                    &target.ty,
                    row.span,
                    &cannot_insert_into_column(&target.name),
                )?);
            }
            return Ok(r::InsertRow { value_list });
        }

        self.resolve_insert_row(row, insert_columns, source_scope)
    }

    fn resolve_dml_target(
        &mut self,
        statement: &str,
        target: &ast::Expr,
        alias: &Option<ast::Alias>,
        hint: &Option<ast::Hint>,
        with_offset: &Option<ast::WithOffset>,
    ) -> Result<(r::TableScan, Scope)> {
        let path = non_nested_target(target, statement)?;
        let (mut table_scan, scope) = self.scan_table_operand(path, alias.as_ref())?;
        table_scan.hint_list = self.resolve_hint(hint.as_ref())?;
        if let Some(offset) = with_offset {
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
        let resolved = types::coerce_null(resolved, target, self.fold_env());
        self.coerce_dml_value(resolved, target, value.span(), message)
    }

    fn coerce_dml_value(
        &self,
        resolved: r::Expr,
        target: &Type,
        span: Span,
        message: &dyn Fn(&str, &str) -> String,
    ) -> Result<r::DmlValue> {
        Ok(r::DmlValue::Value(self.coerce_expr_to_type(
            resolved,
            target,
            Some(span),
            message,
        )?))
    }

    /// Resolves the `ASSERT_ROWS_MODIFIED` clause, which BigQuery rejects after resolution, and
    /// rejects `THEN RETURN`.
    fn check_assert_and_returning(
        &mut self,
        statement: &str,
        assert: &Option<ast::AssertRowsModified>,
        returning: &Option<ast::ReturningClause>,
    ) -> Result<()> {
        if let Some(clause) = assert {
            self.deferred_errors.defer(
                Before::Rules,
                invalid!("Unsupported {statement} statement."),
            );
            self.resolve_limit_operand(&clause.value, &Scope::default(), "ASSERT_ROWS_MODIFIED")?;
        }
        match returning {
            Some(returning) => Err(invalid!(returning.span, "THEN RETURN is not supported")),
            None => Ok(()),
        }
    }
}

fn insert_columns(
    stmt: &ast::InsertStatement,
    path: &ast::PathExpression,
    table_scan: &r::TableScan,
    names: &TableNames,
) -> Result<Vec<r::ResolvedColumn>> {
    let Some(list) = &stmt.columns else {
        if let Some(column) = names.columns.iter().find(|column| {
            columns_named(&names.columns, &names.pseudo_columns, &column.name)
                .nth(1)
                .is_some()
        }) {
            return Err(ambiguous_column(&column.name, stmt.span));
        }
        return writable_columns(table_scan, &names.columns, stmt.span);
    };
    let columns = listed_columns(
        list.items.iter().map(|item| &item.identifier),
        Some(path),
        table_scan,
        &names.columns,
        &names.pseudo_columns,
    )?;
    if let Some(using) = list.iter().find_map(|item| item.using.as_ref()) {
        reject!(
            using.span,
            "USING clause in INSERT column list is not supported"
        );
    }
    Ok(columns)
}

fn columns_named<'a>(
    columns: &'a [NamedColumn],
    pseudo_columns: &'a [NamedColumn],
    name: &'a str,
) -> impl Iterator<Item = &'a NamedColumn> {
    columns
        .iter()
        .chain(pseudo_columns)
        .filter(move |column| column.name.eq_ignore_case(name))
}

/// The columns an INSERT lists: those of an INSERT statement into `path`, or of an INSERT action
/// of MERGE without one.
fn listed_columns<'a>(
    names: impl Iterator<Item = &'a ast::Identifier>,
    path: Option<&ast::PathExpression>,
    table_scan: &r::TableScan,
    columns: &[NamedColumn],
    pseudo_columns: &[NamedColumn],
) -> Result<Vec<r::ResolvedColumn>> {
    let mut listed = Vec::with_capacity(names.size_hint().0);
    let mut seen = NameSet::default();
    for name in names {
        if !seen.insert(&name.name) {
            let duplicate = match path {
                Some(_) => "INSERT has columns with duplicate name",
                None => "MERGE has INSERT operation with duplicated column names",
            };
            reject!(name.span, "{duplicate}: {}", name.name);
        }
        let mut matches = columns_named(columns, pseudo_columns, &name.name);
        let Some(named) = matches.next() else {
            let table = match path {
                Some(path) => format!("table {path}"),
                None => "target table ".to_string(),
            };
            return Err(Error::name_not_found(
                name.span,
                format!("Column {} is not present in {table}", name.name),
            ));
        };
        if path.is_some() && matches.next().is_some() {
            return Err(ambiguous_column(&name.name, name.span));
        }
        verify_writable(
            insert_column(table_scan, &named.column),
            "INSERT",
            name.span,
        )?;
        listed.push(named.column.clone());
    }
    Ok(listed)
}

fn reject_on_conflict(clause: &Option<ast::OnConflictClause>) -> Result<()> {
    match clause {
        Some(clause) => Err(invalid!(clause.span, "ON CONFLICT is not supported")),
        None => Ok(()),
    }
}

#[derive(Default)]
struct AccessList {
    by_column: FastMap<usize, r::ObjectAccess>,
}

impl AccessList {
    fn record(&mut self, id: usize, access: r::ObjectAccess) {
        let entry = self.by_column.entry(id).or_insert(r::ObjectAccess::None);
        *entry = entry.union_with(access);
    }

    fn record_writes(&mut self, columns: &[r::ResolvedColumn]) {
        for column in columns {
            self.record(column.id, r::ObjectAccess::Write);
        }
    }

    fn record_value(&mut self, value: &r::DmlValue) {
        if let r::DmlValue::Value(value) = value {
            self.record_reads(value);
        }
    }

    fn record_updates(&mut self, items: &[r::UpdateItem]) {
        for item in items {
            if let Some(column) = updated_column(&item.target) {
                self.record(column.id, r::ObjectAccess::Write);
                if !matches!(item.target, r::Expr::ColumnRef { .. }) {
                    self.record(column.id, r::ObjectAccess::Read);
                }
            }
            self.record_value(&item.set_value);
        }
    }

    fn record_reads(&mut self, expr: &r::Expr) {
        let mut ids = prune::ColumnIdSet::default();
        prune::referenced_column_ids(expr.as_node(), &mut ids);
        for id in ids.iter() {
            self.record(id, r::ObjectAccess::Read);
        }
    }

    fn list_for(&self, table_scan: &r::TableScan) -> Vec<r::ObjectAccess> {
        table_scan
            .column_list
            .iter()
            .map(|c| {
                self.by_column
                    .get(&c.id)
                    .copied()
                    .unwrap_or(r::ObjectAccess::None)
            })
            .collect()
    }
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
    for (prior_ast, prior) in earlier_targets.iter().zip(earlier) {
        let conflict = if *target == prior.target {
            "assigned more than once".to_string()
        } else if field_prefixes(target).any(|prefix| *prefix == prior.target)
            || field_prefixes(&prior.target).any(|prefix| prefix == target)
        {
            format!("overlaps with {}", generalized_path_string(prior_ast))
        } else {
            continue;
        };
        reject!(
            target_ast.span(),
            "Update item {} {conflict}",
            generalized_path_string(target_ast)
        );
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

fn updated_column(target: &r::Expr) -> Option<&r::ResolvedColumn> {
    match field_prefixes(target).last()? {
        r::Expr::ColumnRef { column, .. } => Some(column),
        _ => None,
    }
}

fn generalized_path_string(path: &ast::Expr) -> String {
    match path {
        ast::Expr::Path(path) => path.to_sql(),
        ast::Expr::DotIdentifier { expr, name, .. } => format!(
            "{}.{}",
            generalized_path_string(expr),
            to_identifier_literal(&name.name)
        ),
        other => unreachable!(
            "`resolve_update_target` rejects a target other than a path: {:?}",
            other.span()
        ),
    }
}

fn verify_writable(column: &crate::Column, statement: &str, at: Span) -> Result<()> {
    if column.is_writable || is_unwritable_partition_date(column) {
        return Ok(());
    }
    Err(invalid!(
        at,
        "Cannot {statement} value on non-writable column: {}",
        column.name
    ))
}

fn writable_columns(
    table_scan: &r::TableScan,
    columns: &[NamedColumn],
    at: Span,
) -> Result<Vec<r::ResolvedColumn>> {
    let columns: Vec<_> = columns
        .iter()
        .filter(|named| insert_column(table_scan, &named.column).is_writable)
        .map(|named| named.column.clone())
        .collect();
    if columns.is_empty() {
        reject!(at, "No writable column in target table");
    }
    Ok(columns)
}

fn insert_column<'a>(
    table_scan: &'a r::TableScan,
    column: &r::ResolvedColumn,
) -> &'a crate::Column {
    catalog_column(table_scan, column)
        .expect("an INSERT column is in the target scan's column_list")
}

fn catalog_column<'a>(
    table_scan: &'a r::TableScan,
    column: &r::ResolvedColumn,
) -> Option<&'a crate::Column> {
    let position = table_scan
        .column_list
        .iter()
        .position(|scanned| scanned.id == column.id)?;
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

fn wrong_column_count(span: Span, has: usize, expected: usize) -> Error {
    invalid!(
        span,
        "Inserted row has wrong column count; Has {has}, expected {expected}"
    )
}

/// The names of `scope`, the `source` of a `statement`, followed by those of its target.
fn scope_with_target(
    mut scope: Scope,
    source: &str,
    at: Span,
    statement: &str,
    target: &Scope,
) -> Result<Scope> {
    for range_var in target.range_vars.iter() {
        if scope.range_vars.first(&range_var.name).is_some() {
            reject!(
                at,
                "Alias {} in the {source} was already defined as the {statement} target",
                to_identifier_literal(&range_var.name)
            );
        }
    }
    Rc::make_mut(&mut scope.range_vars).extend(target.range_vars.iter().cloned());
    Rc::make_mut(&mut scope.columns).extend(target.columns.iter().cloned());
    if !target.pseudo_columns.is_empty() {
        Rc::make_mut(&mut scope.pseudo_columns).extend(target.pseudo_columns.iter().cloned());
    }
    Ok(scope)
}

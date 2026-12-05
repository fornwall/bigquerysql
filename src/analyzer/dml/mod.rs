use super::ddl::AssignedColumn;
use super::{
    Analyzer, ExprContext, LimitOperandClause, NamedColumn, Scope, TableNames, WrittenStatement,
    join, prune, types,
};
use crate::ascii::NameSet;
use crate::ast;
use crate::error::{AnalysisKind, Error, Result, Span};
use crate::lexer::keyword::to_identifier_literal;
use crate::product::rejection_priority::RejectionPriority;
use crate::resolved as r;
use crate::resolved::visit::Visitable;
use crate::types::Type;
use std::collections::HashMap;
use std::rc::Rc;

mod nested;

use nested::{NestedDml, UpdateValue};

const INSERT_PRODUCER: &str = "$insert";
const INSERT_CAST_PRODUCER: &str = "$insert_cast";

fn verify_update_target_is_writable(target: &r::Expr, at: Span) -> Result<()> {
    match target {
        r::Expr::ColumnRef { .. } => Ok(()),
        r::Expr::GetProtoField {
            expr, get_has_bit, ..
        } => {
            if *get_has_bit {
                return Err(Error::invalid_clause(
                    Some(at),
                    "UPDATE ... SET cannot modify proto has bit",
                ));
            }
            verify_update_target_is_writable(expr, at)
        }
        r::Expr::GetStructField { expr, .. } => verify_update_target_is_writable(expr, at),
        r::Expr::GetJsonField { .. } => Err(Error::analysis_of(
            AnalysisKind::FeatureNotEnabled,
            Some(at),
            "UPDATE ... SET does not support modifying a JSON field",
        )),
        r::Expr::MakeStruct { .. } => Err(Error::invalid_clause(
            Some(at),
            "UPDATE ... SET does not support updating the entire row",
        )),
        r::Expr::Constant { constant, .. } => Err(Error::invalid_clause(
            Some(at),
            format!(
                "Constant {} cannot be used as a column to update",
                constant.name()
            ),
        )),
        _ => Err(Error::unsupported(
            "`UPDATE ... SET` on a target upstream's VerifyUpdateTargetIsWritable has no arm \
             for — it RET_CHECKs there, so every shape a DML target's path expression is \
             known to resolve to is answered above",
        )),
    }
}

fn element_update_error(ty: &Type, at: Span) -> Error {
    let unsupported_for_type = || {
        format!(
            "UPDATE ... SET does not support value modification with [] for type {}",
            ty.short_type_name()
        )
    };
    match ty {
        Type::Array(_) => Error::analysis_of(
            AnalysisKind::FeatureNotEnabled,
            Some(at),
            "UPDATE ... SET does not support array modification with []",
        ),
        Type::Json => Error::analysis_of(
            AnalysisKind::FeatureNotEnabled,
            Some(at),
            unsupported_for_type(),
        ),
        _ => Error::invalid_clause(Some(at), unsupported_for_type()),
    }
}

impl Analyzer<'_> {
    pub(super) fn resolve_insert(&mut self, stmt: &ast::InsertStatement) -> Result<r::Statement> {
        let path = non_nested_target(&stmt.target, WrittenStatement::Insert)?;
        let (mut table_scan, names) = self.scan_table(path, None)?;
        table_scan.hint_list = self.resolve_hint(stmt.hint.as_ref())?;

        let insert_column_list = insert_columns(stmt, path, &table_scan, &names)?;

        self.note_unsupported_insert_surface(stmt);
        let insert_mode = match stmt.insert_mode {
            ast::InsertMode::Default => r::InsertMode::OrError,
            ast::InsertMode::Ignore => r::InsertMode::OrIgnore,
            ast::InsertMode::Replace => r::InsertMode::OrReplace,
            ast::InsertMode::Update => r::InsertMode::OrUpdate,
        };

        let source = match stmt.source.as_ref() {
            Some(ast::InsertSource::Values(rows)) => {
                let mut row_list = Vec::with_capacity(rows.rows.len());
                for row in &rows.rows {
                    row_list.push(self.resolve_insert_row(
                        row,
                        &insert_column_list,
                        &Scope::empty(),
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

        let assert_rows_modified = self.resolve_assert_rows_modified(&stmt.assert_rows_modified)?;
        reject_returning(&stmt.returning)?;
        if let Some(on_conflict) = &stmt.on_conflict {
            return Err(Error::analysis_of(
                AnalysisKind::FeatureNotEnabled,
                Some(on_conflict.span),
                "ON CONFLICT is not supported",
            ));
        }

        let mut access = AccessList::default();
        access.record_all(&insert_column_list, r::ObjectAccess::Write);
        for row in source.row_list() {
            for value in &row.value_list {
                if let r::DmlValue::Value(e) = value {
                    access.record_reads(e);
                }
            }
        }
        Ok(self.finish_dml(
            r::Statement::Insert(r::InsertStmt {
                hint_list: Vec::new(),
                table_scan,
                insert_mode,
                assert_rows_modified,
                insert_column_list,
                source,
                column_access_list: Vec::new(),
            }),
            &access,
        ))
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
        let (scan, namelist) = self.resolve_statement_query(query, INSERT_PRODUCER)?;
        let output: Vec<r::ResolvedColumn> = namelist.into_iter().map(|nc| nc.column).collect();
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
            let assignment = types::assignment_coercion(
                &from.ty,
                &to.ty,
                super::produces_untyped_literal(&scan, from),
            );
            match assignment {
                types::AssignmentCoercion::Equal => continue,
                types::AssignmentCoercion::Coercible => needs_cast = true,
                types::AssignmentCoercion::Incompatible => {
                    return Err(Error::type_mismatch(
                        Some(query.span),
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
            }
        }
        if !needs_cast {
            return Ok((scan, output));
        }
        let at = |index: usize| match &query.body {
            ast::QueryBody::Primary(ast::QueryPrimary::Select(select))
                if select.select_list.len() == output.len() =>
            {
                select.select_list[index].span()
            }
            body => body.span(),
        };
        let assignments =
            output
                .iter()
                .zip(insert_columns)
                .enumerate()
                .map(|(index, (from, to))| AssignedColumn {
                    source: from,
                    ty: &to.ty,
                    collation: to.collation.clone(),
                    at: Some(at(index)),
                });
        self.cast_query_output_to_assigned_types(scan, INSERT_CAST_PRODUCER, assignments)
    }

    pub(super) fn resolve_delete(&mut self, stmt: &ast::DeleteStatement) -> Result<r::Statement> {
        let (mut table_scan, scope) =
            self.resolve_dml_target(&stmt.target, stmt.alias.as_ref(), WrittenStatement::Delete)?;
        table_scan.hint_list = self.resolve_hint(stmt.hint.as_ref())?;
        if let Some(offset) = &stmt.with_offset {
            return Err(Error::invalid_clause(
                Some(offset.span),
                "Non-nested DELETE statement does not support WITH OFFSET",
            ));
        }
        if let Some(using) = &stmt.using {
            return Err(self.table_missing_from_the_statement().unwrap_or_else(|| {
                Error::feature_not_enabled(
                    Some(using.span),
                    "DELETE with USING clause is not supported",
                )
            }));
        }
        let Some(where_ast) = &stmt.where_expr else {
            return Err(Error::invalid_clause(
                Some(stmt.span),
                "DELETE must have a WHERE clause",
            ));
        };
        let where_expr = self.resolve_dml_predicate(where_ast, &scope, "WHERE clause")?;
        self.note_unsupported_dml_surface("DELETE", stmt.assert_rows_modified.is_some());
        let assert_rows_modified = self.resolve_assert_rows_modified(&stmt.assert_rows_modified)?;
        reject_returning(&stmt.returning)?;

        let mut access = AccessList::default();
        access.record_reads(&where_expr);
        Ok(self.finish_dml(
            r::Statement::Delete(r::DeleteStmt {
                hint_list: Vec::new(),
                table_scan,
                assert_rows_modified,
                column_access_list: Vec::new(),
                where_expr,
            }),
            &access,
        ))
    }

    /// BigQuery parses a DELETE's USING clause but looks up every table the statement names
    /// before it refuses the clause.
    pub(super) fn table_missing_from_the_statement(&self) -> Option<Error> {
        self.prefetch
            .root
            .into_iter()
            .flat_map(|root| root.catalog_table_paths(&[]))
            .find_map(|table| self.find_table(table.path).err())
    }

    pub(super) fn resolve_truncate(
        &mut self,
        stmt: &ast::TruncateStatement,
    ) -> Result<r::Statement> {
        if stmt.where_expr.is_some() {
            return Err(Error::analysis_of(
                AnalysisKind::ProductRestriction,
                Some(stmt.span),
                crate::product::TRUNCATE_TABLE_WITH_WHERE_IS_NOT_SUPPORTED,
            ));
        }
        let (table_scan, _) = self.scan_table(&stmt.target, None)?;
        Ok(
            self.finish_statement(r::Statement::Truncate(r::TruncateStmt {
                hint_list: Vec::new(),
                table_scan,
            })),
        )
    }

    pub(super) fn resolve_update(&mut self, stmt: &ast::UpdateStatement) -> Result<r::Statement> {
        let (mut table_scan, target_scope) =
            self.resolve_dml_target(&stmt.target, stmt.alias.as_ref(), WrittenStatement::Update)?;
        table_scan.hint_list = self.resolve_hint(stmt.hint.as_ref())?;
        if let Some(offset) = &stmt.with_offset {
            return Err(Error::invalid_clause(
                Some(offset.span),
                "Non-nested UPDATE statement does not support WITH OFFSET",
            ));
        }

        let (from_scan, update_scope) = match &stmt.from {
            None => (None, target_scope.clone()),
            Some(from) => {
                let (scan, from_scope) = self.resolve_table_expr(&from.table)?;
                (
                    Some(scan),
                    merge_update_scope(from_scope, &target_scope, from.span)?,
                )
            }
        };

        let Some(where_ast) = &stmt.where_expr else {
            return Err(Error::invalid_clause(
                Some(stmt.span),
                "UPDATE must have a WHERE clause",
            ));
        };
        let where_expr = self.resolve_dml_predicate(where_ast, &update_scope, "UPDATE scope")?;
        self.note_unsupported_dml_surface("UPDATE", stmt.assert_rows_modified.is_some());
        let assert_rows_modified = self.resolve_assert_rows_modified(&stmt.assert_rows_modified)?;
        reject_returning(&stmt.returning)?;

        let mut resolved_items: Vec<UpdateItemAndPath> = Vec::new();
        for item in &stmt.items.items {
            let resolved = self.resolve_update_item(
                item,
                Some(&table_scan),
                &target_scope,
                &update_scope,
                &resolved_items,
            )?;
            resolved_items.push(resolved);
        }
        let update_item_list: Vec<r::UpdateItem> = resolved_items
            .into_iter()
            .filter_map(UpdateItemAndPath::into_resolved)
            .collect();

        let mut access = AccessList::default();
        access.record_reads(&where_expr);
        for item in &update_item_list {
            access.record_update_target(&item.target);
            if let r::DmlValue::Value(e) = &item.set_value {
                access.record_reads(e);
            }
        }
        Ok(self.finish_dml(
            r::Statement::Update(r::UpdateStmt {
                hint_list: Vec::new(),
                table_scan,
                column_access_list: Vec::new(),
                assert_rows_modified,
                where_expr,
                update_item_list,
                from_scan,
            }),
            &access,
        ))
    }

    fn resolve_update_item(
        &mut self,
        item: &ast::UpdateItem,
        table_scan: Option<&r::TableScan>,
        target_scope: &Scope,
        update_scope: &Scope,
        already: &[UpdateItemAndPath],
    ) -> Result<UpdateItemAndPath> {
        self.one_level_deeper(|analyzer| {
            analyzer.resolve_update_item_at(item, table_scan, target_scope, update_scope, already)
        })
    }

    fn resolve_update_item_at(
        &mut self,
        item: &ast::UpdateItem,
        table_scan: Option<&r::TableScan>,
        target_scope: &Scope,
        update_scope: &Scope,
        already: &[UpdateItemAndPath],
    ) -> Result<UpdateItemAndPath> {
        let (target_ast, nested) = match &item.value {
            ast::UpdateItemValue::SetValue(set) => (&set.target, None),
            ast::UpdateItemValue::Nested(stmt) => {
                let nested = NestedDml::of(stmt);
                nested::verify_nested_target(nested.target())?;
                (nested.target(), Some(nested))
            }
        };
        let target = self.in_context(ExprContext::clause("UPDATE clause"), |a| {
            a.resolve_update_target(target_ast, target_scope, table_scan.is_none())
        })?;
        if let Some(table_scan) = table_scan {
            let value = match &item.value {
                ast::UpdateItemValue::SetValue(set) => Some(&set.value),
                ast::UpdateItemValue::Nested(_) => None,
            };
            verify_update_column_is_writable(table_scan, &target, value, target_ast.span())?;
        }
        let path = generalized_path_string(target_ast);
        nested::verify_update_item_overlap(item, target_ast, &target, &path, nested, already)?;
        if let Some(nested) = nested {
            self.resolve_nested_dml(nested, &target, &path)?;
            return Ok(UpdateItemAndPath {
                path,
                target,
                value: UpdateValue::Nested(nested.kind()),
            });
        }
        let ast::UpdateItemValue::SetValue(set) = &item.value else {
            unreachable!("nested DML returns after resolving its body")
        };

        let ty = target.ty().clone();
        let set_value = self.resolve_dml_value(
            &set.value,
            &ty,
            update_scope,
            "UPDATE clause",
            &|target, arg| {
                format!("Value of type {arg} cannot be assigned to {path}, which has type {target}")
            },
        )?;
        if matches!(set_value, r::DmlValue::Default(_))
            && !matches!(target, r::Expr::ColumnRef { .. })
        {
            self.collected_rejections.note(
                RejectionPriority::DmlSurface,
                "SET a struct field to DEFAULT is not supported in UPDATE.",
            );
        }
        Ok(UpdateItemAndPath {
            path,
            target,
            value: UpdateValue::Set(set_value),
        })
    }

    fn resolve_update_target(
        &mut self,
        target: &ast::Expr,
        scope: &Scope,
        is_nested: bool,
    ) -> Result<r::Expr> {
        self.one_level_deeper(|analyzer| {
            analyzer.resolve_update_target_at(target, scope, is_nested)
        })
    }

    fn resolve_update_target_at(
        &mut self,
        target: &ast::Expr,
        scope: &Scope,
        is_nested: bool,
    ) -> Result<r::Expr> {
        match target {
            ast::Expr::Path(path) => {
                let resolved = self.resolve_expr(target, scope)?;
                if !is_nested {
                    verify_update_target_is_writable(&resolved, path.span)?;
                }
                Ok(resolved)
            }
            ast::Expr::DotIdentifier { expr, name, .. } => {
                let base = self.resolve_update_target(expr, scope, is_nested)?;
                super::expr::name::get_struct_field(base, name)
            }
            ast::Expr::DotGeneralizedField { path, .. } => Err(Error::feature_not_enabled(
                Some(path.span),
                "UPDATE ... SET does not support generalized field access",
            )),
            ast::Expr::ArrayElement {
                array, position, ..
            } => {
                let base = self.resolve_update_target(array, scope, is_nested)?;
                Err(element_update_error(base.ty(), position.span()))
            }
            other => unreachable!(
                "an UPDATE target is one of the path variants above: {:?}",
                other.span()
            ),
        }
    }

    pub(super) fn resolve_merge(&mut self, stmt: &ast::MergeStatement) -> Result<r::Statement> {
        let (table_scan, target_scope) =
            self.scan_table_operand(&stmt.target, stmt.alias.as_ref())?;
        let (from_scan, source_scope) = self.resolve_table_expr(&stmt.source)?;

        let target_alias = target_scope
            .range_vars
            .first()
            .expect("a DML target always contributes one range variable")
            .name
            .clone();
        if source_scope.range_var(&target_alias).is_some() {
            return Err(Error::duplicate_name(
                Some(stmt.source.span()),
                format!(
                    "Alias {} in the source was already defined as the MERGE target",
                    to_identifier_literal(&target_alias)
                ),
            ));
        }

        let all_scope = merge_merge_scope(source_scope.clone(), &target_scope);
        let merge_expr = self.in_context(ExprContext::clause("merge condition"), |a| {
            a.resolve_expr(&stmt.on, &all_scope)
        })?;
        let merge_expr = self.coerce_to_bool(merge_expr, "merge condition", stmt.on.span())?;

        let mut when_clause_list = Vec::with_capacity(stmt.when_clauses.clauses.len());
        let mut access = AccessList::default();
        access.record_reads(&merge_expr);

        for clause in &stmt.when_clauses.clauses {
            let (match_type, visible_scope) = match clause.match_type {
                ast::MergeMatchType::Matched => (r::MergeMatchType::Matched, &all_scope),
                ast::MergeMatchType::NotMatchedBySource => {
                    (r::MergeMatchType::NotMatchedBySource, &target_scope)
                }
                ast::MergeMatchType::NotMatchedByTarget => {
                    (r::MergeMatchType::NotMatchedByTarget, &source_scope)
                }
            };

            let match_expr = clause
                .condition
                .as_ref()
                .map(|condition| {
                    let resolved = self
                        .in_context(ExprContext::clause("match condition"), |a| {
                            a.resolve_expr(condition, visible_scope)
                        })?;
                    self.coerce_to_bool(resolved, "match condition", condition.span())
                })
                .transpose()?;
            if let Some(expr) = &match_expr {
                access.record_reads(expr);
            }

            let mut insert_column_list = Vec::new();
            let mut insert_row = None;
            let mut resolved_items: Vec<UpdateItemAndPath> = Vec::new();
            let action_type = match &clause.action.kind {
                ast::MergeActionKind::Update(items) => {
                    if match_type == r::MergeMatchType::NotMatchedByTarget {
                        return Err(Error::invalid_clause(
                            Some(clause.action.span),
                            "UPDATE is not allowed for NOT MATCHED BY TARGET clause",
                        ));
                    }
                    for item in &items.items {
                        if matches!(item.value, ast::UpdateItemValue::Nested(_)) {
                            return Err(Error::invalid_clause(
                                Some(item.span),
                                "Merge does not support nested DML statements",
                            ));
                        }
                        let resolved = self.resolve_update_item(
                            item,
                            Some(&table_scan),
                            &target_scope,
                            visible_scope,
                            &resolved_items,
                        )?;
                        access.record_update_target(&resolved.target);
                        if let UpdateValue::Set(r::DmlValue::Value(value)) = &resolved.value {
                            access.record_reads(value);
                        }
                        resolved_items.push(resolved);
                    }
                    r::MergeActionType::Update
                }
                ast::MergeActionKind::Insert { columns, row } => {
                    if match_type != r::MergeMatchType::NotMatchedByTarget {
                        return Err(Error::invalid_clause(
                            Some(clause.action.span),
                            "INSERT is only allowed for NOT MATCHED BY TARGET clause",
                        ));
                    }
                    insert_column_list = resolve_merge_insert_columns(
                        columns.as_ref(),
                        &table_scan,
                        &target_scope,
                        &clause.action,
                    )?;
                    insert_row = Some(self.resolve_merge_insert_row(
                        row,
                        &insert_column_list,
                        &source_scope,
                    )?);
                    access.record_all(&insert_column_list, r::ObjectAccess::Write);
                    if let Some(row) = &insert_row {
                        for value in &row.value_list {
                            if let r::DmlValue::Value(value) = value {
                                access.record_reads(value);
                            }
                        }
                    }
                    r::MergeActionType::Insert
                }
                ast::MergeActionKind::Delete => {
                    if match_type == r::MergeMatchType::NotMatchedByTarget {
                        return Err(Error::invalid_clause(
                            Some(clause.action.span),
                            "DELETE is not allowed for NOT MATCHED BY TARGET clause",
                        ));
                    }
                    r::MergeActionType::Delete
                }
            };

            when_clause_list.push(r::MergeWhen {
                match_type,
                match_expr,
                action_type,
                insert_column_list,
                insert_row,
                update_item_list: resolved_items
                    .into_iter()
                    .filter_map(UpdateItemAndPath::into_resolved)
                    .collect(),
            });
        }

        Ok(self.finish_dml(
            r::Statement::Merge(r::MergeStmt {
                hint_list: Vec::new(),
                table_scan,
                column_access_list: Vec::new(),
                from_scan,
                merge_expr,
                when_clause_list,
            }),
            &access,
        ))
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
        target: &ast::Expr,
        alias: Option<&ast::Alias>,
        written: WrittenStatement,
    ) -> Result<(r::TableScan, Scope)> {
        let path = non_nested_target(target, written)?;
        self.scan_table_operand(path, alias)
    }

    fn resolve_dml_predicate(
        &mut self,
        expr: &ast::Expr,
        scope: &Scope,
        clause: &'static str,
    ) -> Result<r::Expr> {
        let resolved =
            self.in_context(ExprContext::clause(clause), |a| a.resolve_expr(expr, scope))?;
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
        let resolved = self.in_context(ExprContext::clause(clause), |a| {
            a.resolve_expr(value, scope)
        })?;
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
            types::CoercionMode::ImplicitAssignment,
            Some(span),
            AnalysisKind::TypeMismatch,
            message,
        )?))
    }

    fn note_unsupported_insert_surface(&mut self, stmt: &ast::InsertStatement) {
        let sentence = match stmt.insert_mode {
            ast::InsertMode::Ignore | ast::InsertMode::Replace | ast::InsertMode::Update => {
                "Unsupported INSERT statement mode."
            }
            ast::InsertMode::Default if stmt.assert_rows_modified.is_some() => {
                "Unsupported INSERT statement."
            }
            ast::InsertMode::Default => return,
        };
        self.collected_rejections
            .note(RejectionPriority::DmlSurface, sentence);
    }

    fn note_unsupported_dml_surface(&mut self, statement: &str, assert_rows_modified: bool) {
        if !assert_rows_modified {
            return;
        }
        self.collected_rejections.note(
            RejectionPriority::DmlSurface,
            format!("Unsupported {statement} statement."),
        );
    }

    fn resolve_assert_rows_modified(
        &mut self,
        clause: &Option<ast::AssertRowsModified>,
    ) -> Result<Option<r::AssertRowsModified>> {
        let Some(clause) = clause else {
            return Ok(None);
        };
        let scope = Scope::empty();
        let rows = self.resolve_limit_operand(
            &clause.value,
            &scope,
            LimitOperandClause::AssertRowsModified,
        )?;
        Ok(Some(r::AssertRowsModified { rows }))
    }

    fn finish_dml(&mut self, stmt: r::Statement, access: &AccessList) -> r::Statement {
        let mut stmt = self.finish_statement(stmt);
        let (table_scan, column_access_list) = match &mut stmt {
            r::Statement::Insert(s) => (&s.table_scan, &mut s.column_access_list),
            r::Statement::Delete(s) => (&s.table_scan, &mut s.column_access_list),
            r::Statement::Update(s) => (&s.table_scan, &mut s.column_access_list),
            r::Statement::Merge(s) => (&s.table_scan, &mut s.column_access_list),
            r::Statement::Query(_)
            | r::Statement::Truncate(_)
            | r::Statement::CreateTable(_)
            | r::Statement::CreateTableAsSelect(_)
            | r::Statement::CreateExternalTable(_)
            | r::Statement::CreateModel(_)
            | r::Statement::CreateView(_)
            | r::Statement::CreateMaterializedView(_)
            | r::Statement::CreateSnapshotTable(_)
            | r::Statement::CreateSchema(_)
            | r::Statement::CreateFunction(_)
            | r::Statement::CreateTableFunction(_)
            | r::Statement::CreateProcedure(_)
            | r::Statement::CreateRowAccessPolicy(_)
            | r::Statement::Drop(_)
            | r::Statement::DropFunction(_)
            | r::Statement::DropTableFunction(_)
            | r::Statement::DropMaterializedView(_)
            | r::Statement::DropSnapshotTable(_)
            | r::Statement::DropRowAccessPolicy(_)
            | r::Statement::CreateEntity(_)
            | r::Statement::AlterEntity(_)
            | r::Statement::CreateIndex(_)
            | r::Statement::AlterIndex(_)
            | r::Statement::DropIndex(_)
            | r::Statement::ExportData(_)
            | r::Statement::ExportModel(_)
            | r::Statement::LoadData(_)
            | r::Statement::CreateConnection(_)
            | r::Statement::CreateExternalSchema(_)
            | r::Statement::Undrop(_)
            | r::Statement::AlterObject(_)
            | r::Statement::AlterTableSetOptions(_)
            | r::Statement::CreatePropertyGraph(_)
            | r::Statement::Grant(_)
            | r::Statement::Revoke(_)
            | r::Statement::Assert(_)
            | r::Statement::Call(_)
            | r::Statement::Begin(_)
            | r::Statement::Commit(_)
            | r::Statement::Rollback(_) => return stmt,
        };
        *column_access_list = access.list_for(table_scan);
        stmt
    }
}

fn insert_columns(
    stmt: &ast::InsertStatement,
    path: &ast::PathExpression,
    table_scan: &r::TableScan,
    names: &TableNames,
) -> Result<Vec<r::ResolvedColumn>> {
    let namelist = &names.columns;
    let ambiguous = |name: &str| {
        names
            .columns
            .iter()
            .chain(&names.pseudo_columns)
            .filter(|nc| nc.name.eq_ignore_ascii_case(name))
            .nth(1)
            .is_some()
    };
    let Some(list) = &stmt.columns else {
        if let Some(name) = namelist
            .iter()
            .map(|nc| &*nc.name)
            .find(|name| ambiguous(name))
        {
            return Err(ambiguous_column(name, stmt.span));
        }
        return writable_columns(table_scan, namelist.iter(), stmt.span);
    };

    let mut columns = Vec::with_capacity(list.items.len());
    let mut seen = NameSet::default();
    for name in list.items.iter().map(|item| &item.identifier) {
        if !seen.insert(&name.name) {
            return Err(Error::duplicate_name(
                Some(name.span),
                format!("INSERT has columns with duplicate name: {}", name.name),
            ));
        }
        let mut hits = names
            .columns
            .iter()
            .chain(&names.pseudo_columns)
            .filter(|nc| nc.name.eq_ignore_ascii_case(&name.name));
        match (hits.next(), hits.next()) {
            (Some(_), Some(_)) => return Err(ambiguous_column(&name.name, name.span)),
            (Some(nc), None) => {
                verify_table_scan_column_is_writable(table_scan, &nc.column, name.span)?;
                columns.push(nc.column.clone());
            }
            _ => {
                return Err(Error::name_not_found(
                    Some(name.span),
                    format!(
                        "Column {} is not present in table {}",
                        name.name,
                        path.written_path()
                    ),
                ));
            }
        }
    }
    Ok(columns)
}

fn resolve_merge_insert_columns(
    list: Option<&ast::ColumnList>,
    table_scan: &r::TableScan,
    target_scope: &Scope,
    action: &ast::MergeAction,
) -> Result<Vec<r::ResolvedColumn>> {
    let Some(list) = list else {
        return writable_columns(table_scan, target_scope.columns.iter(), action.span);
    };

    let mut columns = Vec::with_capacity(list.names.len());
    let mut seen = NameSet::default();
    for name in &list.names {
        if !seen.insert(&name.name) {
            return Err(Error::duplicate_name(
                Some(name.span),
                format!(
                    "MERGE has INSERT operation with duplicated column names: {}",
                    name.name
                ),
            ));
        }
        let found = target_scope
            .columns
            .iter()
            .chain(target_scope.pseudo_columns.iter())
            .find(|column| column.name.eq_ignore_ascii_case(&name.name));
        let Some(found) = found else {
            return Err(Error::name_not_found(
                Some(name.span),
                format!("Column {} is not present in target table ", name.name),
            ));
        };
        verify_table_scan_column_is_writable(table_scan, &found.column, name.span)?;
        columns.push(found.column.clone());
    }
    Ok(columns)
}

fn reject_returning(returning: &Option<ast::ReturningClause>) -> Result<()> {
    let Some(returning) = returning else {
        return Ok(());
    };
    Err(Error::analysis_of(
        AnalysisKind::FeatureNotEnabled,
        Some(returning.span),
        "THEN RETURN is not supported",
    ))
}

#[derive(Default)]
struct AccessList {
    by_column: HashMap<usize, r::ObjectAccess, prune::BuildColumnIdHasher>,
}

impl AccessList {
    fn record(&mut self, id: usize, access: r::ObjectAccess) {
        let entry = self.by_column.entry(id).or_insert(r::ObjectAccess::None);
        *entry = entry.union_with(access);
    }

    fn record_all(&mut self, columns: &[r::ResolvedColumn], access: r::ObjectAccess) {
        for column in columns {
            self.record(column.id, access);
        }
    }

    fn record_update_target(&mut self, target: &r::Expr) {
        let Some(column) = updated_column(target) else {
            return;
        };
        self.record(column.id, r::ObjectAccess::Write);
        if !matches!(target, r::Expr::ColumnRef { .. }) {
            self.record(column.id, r::ObjectAccess::Read);
        }
    }

    fn record_reads(&mut self, expr: &r::Expr) {
        let mut ids = prune::ColumnIdSet::default();
        prune::referenced_column_ids(expr.as_node(), &mut ids);
        #[expect(
            clippy::iter_over_hash_type,
            reason = "recording reads is order-independent"
        )]
        for id in ids {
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

fn non_nested_target(
    target: &ast::Expr,
    written: WrittenStatement,
) -> Result<&ast::PathExpression> {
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
    Err(Error::invalid_clause(
        Some(span),
        format!(
            "Non-nested {} statement requires a table name",
            written.name()
        ),
    ))
}

struct UpdateItemAndPath {
    path: String,
    target: r::Expr,
    value: UpdateValue,
}

impl UpdateItemAndPath {
    fn into_resolved(self) -> Option<r::UpdateItem> {
        match self.value {
            UpdateValue::Set(set_value) => Some(r::UpdateItem {
                target: self.target,
                set_value,
            }),
            UpdateValue::Nested(_) => None,
        }
    }
}

fn updated_column(target: &r::Expr) -> Option<&r::ResolvedColumn> {
    match target {
        r::Expr::ColumnRef { column, .. } => Some(column),
        r::Expr::GetStructField { expr, .. }
        | r::Expr::GetProtoField { expr, .. }
        | r::Expr::GetJsonField { expr, .. } => updated_column(expr),
        _ => None,
    }
}

fn field_path_depth(path: &r::Expr) -> usize {
    match path {
        r::Expr::GetStructField { expr, .. }
        | r::Expr::GetProtoField { expr, .. }
        | r::Expr::GetJsonField { expr, .. } => 1 + field_path_depth(expr),
        _ => 0,
    }
}

fn strip_last_fields(path: &r::Expr, count: usize) -> &r::Expr {
    let Some(remaining) = count.checked_sub(1) else {
        return path;
    };
    match path {
        r::Expr::GetStructField { expr, .. }
        | r::Expr::GetProtoField { expr, .. }
        | r::Expr::GetJsonField { expr, .. } => strip_last_fields(expr, remaining),
        _ => path,
    }
}

fn is_same_field_path(left: &r::Expr, right: &r::Expr) -> bool {
    if left.ty().kind() != right.ty().kind() {
        return false;
    }
    match (left, right) {
        (r::Expr::ColumnRef { column: left, .. }, r::Expr::ColumnRef { column: right, .. }) => {
            left.id == right.id
        }
        (
            r::Expr::GetStructField {
                expr: left,
                field_idx: left_idx,
                ..
            },
            r::Expr::GetStructField {
                expr: right,
                field_idx: right_idx,
                ..
            },
        ) => left_idx == right_idx && is_same_field_path(left, right),
        (
            r::Expr::GetProtoField {
                expr: left,
                field: left_field,
                get_has_bit: left_bit,
                ..
            },
            r::Expr::GetProtoField {
                expr: right,
                field: right_field,
                get_has_bit: right_bit,
                ..
            },
        ) => {
            left_field.number() == right_field.number()
                && left_bit == right_bit
                && is_same_field_path(left, right)
        }
        (
            r::Expr::GetJsonField {
                expr: left,
                field_name: left_name,
                ty: left_ty,
            },
            r::Expr::GetJsonField {
                expr: right,
                field_name: right_name,
                ty: right_ty,
            },
        ) => left_name == right_name && left_ty == right_ty && is_same_field_path(left, right),
        _ => false,
    }
}

fn are_field_paths_overlapping(left: &r::Expr, right: &r::Expr) -> bool {
    let left_depth = field_path_depth(left);
    let right_depth = field_path_depth(right);
    let common = left_depth.min(right_depth);
    is_same_field_path(
        strip_last_fields(left, left_depth - common),
        strip_last_fields(right, right_depth - common),
    )
}

fn generalized_path_string(path: &ast::Expr) -> String {
    match path {
        ast::Expr::Path(p) => p.to_sql(),
        ast::Expr::DotIdentifier { expr, name, .. } => format!(
            "{}.{}",
            generalized_path_string(expr),
            to_identifier_literal(&name.name)
        ),
        ast::Expr::DotGeneralizedField { expr, path, .. } => {
            format!("{}.({})", generalized_path_string(expr), path.to_sql())
        }
        ast::Expr::ArrayElement { array, .. } => {
            format!("{}[]", generalized_path_string(array))
        }
        other => unreachable!(
            "`resolve_update_target` accepted a target outside the four generalized path \
             variants: {:?}",
            other.span()
        ),
    }
}

fn verify_table_scan_column_is_writable(
    table_scan: &r::TableScan,
    column: &r::ResolvedColumn,
    at: Span,
) -> Result<()> {
    let catalog_column = table_scan_catalog_column(table_scan, column);
    if catalog_column.is_writable_column()
        || crate::product::ddl_pseudo_column::write_is_rejected_after_resolution(catalog_column)
    {
        return Ok(());
    }
    Err(Error::invalid_clause(
        Some(at),
        format!(
            "Cannot INSERT value on non-writable column: {}",
            catalog_column.name()
        ),
    ))
}

fn verify_update_column_is_writable(
    table_scan: &r::TableScan,
    target: &r::Expr,
    value: Option<&ast::Expr>,
    at: Span,
) -> Result<()> {
    let Some(column) = updated_column(target) else {
        return Ok(());
    };
    let Some(position) = table_scan
        .column_list
        .iter()
        .position(|c| c.id == column.id)
    else {
        return Ok(());
    };
    let catalog_column = &table_scan.table.columns()[table_scan.column_index_list[position]];
    if catalog_column.is_writable_column()
        || crate::product::ddl_pseudo_column::write_is_rejected_after_resolution(catalog_column)
        || (matches!(value, Some(ast::Expr::DefaultLiteral { .. }))
            && catalog_column.can_update_unwritable_to_default())
    {
        return Ok(());
    }
    Err(Error::invalid_clause(
        Some(at),
        format!(
            "Cannot UPDATE value on non-writable column: {}",
            catalog_column.name()
        ),
    ))
}

fn writable_columns<'a>(
    table_scan: &r::TableScan,
    candidates: impl Iterator<Item = &'a NamedColumn>,
    at: Span,
) -> Result<Vec<r::ResolvedColumn>> {
    let columns: Vec<_> = candidates
        .filter(|nc| table_scan_catalog_column(table_scan, &nc.column).is_writable_column())
        .map(|nc| nc.column.clone())
        .collect();
    if columns.is_empty() {
        return Err(Error::invalid_clause(
            Some(at),
            "No writable column in target table",
        ));
    }
    Ok(columns)
}

fn table_scan_catalog_column<'a>(
    table_scan: &'a r::TableScan,
    column: &r::ResolvedColumn,
) -> &'a crate::Column {
    let position = table_scan
        .column_list
        .iter()
        .position(|scanned| scanned.id == column.id)
        .expect("an INSERT column is in the target scan's column_list");
    &table_scan.table.columns()[table_scan.column_index_list[position]]
}

fn ambiguous_column(name: &str, span: Span) -> Error {
    Error::name_ambiguous(
        Some(span),
        format!("Column {name} is ambiguous and cannot be referenced"),
    )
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
    Error::invalid_clause(
        Some(span),
        format!("Inserted row has wrong column count; Has {has}, expected {expected}"),
    )
}

fn merge_update_scope(from: Scope, target: &Scope, at: Span) -> Result<Scope> {
    let mut scope = from;
    for range_var in target.range_vars.iter() {
        if scope.range_var(&range_var.name).is_some() {
            return Err(Error::duplicate_name(
                Some(at),
                format!(
                    "Alias {} in the FROM clause was already defined as the UPDATE target",
                    to_identifier_literal(&range_var.name)
                ),
            ));
        }
        Rc::make_mut(&mut scope.range_vars).push(range_var.clone());
    }
    extend_with_target_columns(&mut scope, target);
    Ok(scope)
}

fn merge_merge_scope(source: Scope, target: &Scope) -> Scope {
    let mut scope = source;
    Rc::make_mut(&mut scope.range_vars).extend(target.range_vars.iter().cloned());
    extend_with_target_columns(&mut scope, target);
    scope
}

fn extend_with_target_columns(scope: &mut Scope, target: &Scope) {
    Rc::make_mut(&mut scope.columns).extend(target.columns.iter().cloned());
    if !target.pseudo_columns.is_empty() {
        Rc::make_mut(&mut scope.pseudo_columns).extend(target.pseudo_columns.iter().cloned());
    }
}

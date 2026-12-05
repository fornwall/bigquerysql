use super::{
    AnalysisKind, Analyzer, Error, NamedColumn, RejectionPriority, Result, Scope, Type,
    UpdateItemAndPath, are_field_paths_overlapping, ast, is_same_field_path, join, r,
    reject_returning,
};

pub(super) enum UpdateValue {
    Set(r::DmlValue),
    Nested(NestedKind),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum NestedKind {
    Delete,
    Update,
    Insert,
}

impl NestedKind {
    fn name(self) -> &'static str {
        match self {
            Self::Delete => "DELETE",
            Self::Update => "UPDATE",
            Self::Insert => "INSERT",
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum NestedDml<'a> {
    Delete(&'a ast::DeleteStatement),
    Update(&'a ast::UpdateStatement),
    Insert(&'a ast::InsertStatement),
}

impl<'a> NestedDml<'a> {
    pub(super) fn of(stmt: &'a ast::Statement) -> Self {
        match &stmt.kind {
            ast::StatementKind::Delete(stmt) => Self::Delete(stmt),
            ast::StatementKind::Update(stmt) => Self::Update(stmt),
            ast::StatementKind::Insert(stmt) => Self::Insert(stmt),
            _ => unreachable!("the nested DML production only parses DELETE, UPDATE, INSERT"),
        }
    }

    pub(super) fn kind(self) -> NestedKind {
        match self {
            Self::Delete(_) => NestedKind::Delete,
            Self::Update(_) => NestedKind::Update,
            Self::Insert(_) => NestedKind::Insert,
        }
    }

    pub(super) fn target(self) -> &'a ast::Expr {
        match self {
            Self::Delete(stmt) => &stmt.target,
            Self::Update(stmt) => &stmt.target,
            Self::Insert(stmt) => &stmt.target,
        }
    }

    fn alias(self) -> Option<&'a ast::Alias> {
        match self {
            Self::Delete(stmt) => stmt.alias.as_ref(),
            Self::Update(stmt) => stmt.alias.as_ref(),
            Self::Insert(_) => None,
        }
    }

    fn hint(self) -> Option<&'a ast::Hint> {
        match self {
            Self::Delete(stmt) => stmt.hint.as_ref(),
            Self::Update(stmt) => stmt.hint.as_ref(),
            Self::Insert(stmt) => stmt.hint.as_ref(),
        }
    }
}

impl Analyzer<'_> {
    pub(super) fn resolve_nested_dml(
        &mut self,
        nested: NestedDml<'_>,
        target: &r::Expr,
        path: &str,
    ) -> Result<()> {
        let Type::Array(element_type) = target.ty() else {
            return Err(Error::type_mismatch(
                Some(nested.target().span()),
                format!(
                    "Update target {path} for nested {} must be of type ARRAY, but was {}",
                    nested.kind().name(),
                    target.ty().short_type_name(),
                ),
            ));
        };
        let alias = nested.alias().map_or_else(
            || match nested.target() {
                ast::Expr::Path(path) => path.names.last().unwrap().name.as_str(),
                ast::Expr::DotIdentifier { name, .. } => name.name.as_str(),
                _ => "$element",
            },
            |alias| alias.name.name.as_str(),
        );
        let element = self.new_column("$array", alias, (**element_type).clone());
        let scope = join::operand_scope(
            alias.to_string(),
            vec![NamedColumn::value_table_of(element.clone())],
            Vec::new(),
        );
        if let Some(hint) = nested.hint() {
            return Err(Error::invalid_clause(
                Some(hint.span),
                format!(
                    "Nested {} statement does not support hints",
                    nested.kind().name()
                ),
            ));
        }
        self.collected_rejections.note(
            RejectionPriority::DmlSurface,
            "Nested UPDATE not yet supported.",
        );
        match nested {
            NestedDml::Delete(stmt) => {
                if let Some(using) = &stmt.using {
                    return Err(self.table_missing_from_the_statement().unwrap_or_else(|| {
                        Error::invalid_clause(
                            Some(using.span),
                            "Nested DELETE statement does not support USING clause",
                        )
                    }));
                }
                if let Some(offset) = &stmt.with_offset {
                    return Err(Error::analysis_of(
                        AnalysisKind::FeatureNotEnabled,
                        Some(offset.span),
                        "DELETE does not support WITH OFFSET",
                    ));
                }
                let Some(predicate) = &stmt.where_expr else {
                    return Err(Error::invalid_clause(
                        Some(stmt.span),
                        "DELETE must have a WHERE clause",
                    ));
                };
                self.resolve_dml_predicate(predicate, &scope, "WHERE clause")?;
                self.resolve_assert_rows_modified(&stmt.assert_rows_modified)?;
                reject_returning(&stmt.returning)?;
            }
            NestedDml::Update(stmt) => {
                if let Some(offset) = &stmt.with_offset {
                    return Err(Error::analysis_of(
                        AnalysisKind::FeatureNotEnabled,
                        Some(offset.span),
                        "UPDATE ... SET does not support WITH OFFSET",
                    ));
                }
                let Some(predicate) = &stmt.where_expr else {
                    return Err(Error::invalid_clause(
                        Some(stmt.span),
                        "UPDATE must have a WHERE clause",
                    ));
                };
                self.resolve_dml_predicate(predicate, &scope, "UPDATE scope")?;
                self.resolve_assert_rows_modified(&stmt.assert_rows_modified)?;
                reject_returning(&stmt.returning)?;
                let mut already = Vec::with_capacity(stmt.items.items.len());
                for item in &stmt.items.items {
                    already.push(self.resolve_update_item(item, None, &scope, &scope, &already)?);
                }
            }
            NestedDml::Insert(stmt) => {
                let mode = match stmt.insert_mode {
                    ast::InsertMode::Default => None,
                    ast::InsertMode::Ignore => Some("IGNORE"),
                    ast::InsertMode::Replace => Some("REPLACE"),
                    ast::InsertMode::Update => Some("UPDATE"),
                };
                if let Some(mode) = mode {
                    return Err(Error::invalid_clause(
                        Some(stmt.span),
                        format!("Nested INSERTs cannot have insert mode {mode}"),
                    ));
                }
                let columns = [element];
                match stmt.source.as_ref() {
                    Some(ast::InsertSource::Values(rows)) => {
                        for row in &rows.rows {
                            self.resolve_insert_row(row, &columns, &Scope::empty())?;
                        }
                    }
                    Some(ast::InsertSource::Query(query)) => {
                        self.resolve_insert_query(query, &columns)?;
                    }
                    None => unreachable!("the nested INSERT grammar requires a source"),
                }
                self.resolve_assert_rows_modified(&stmt.assert_rows_modified)?;
                reject_returning(&stmt.returning)?;
                if let Some(conflict) = &stmt.on_conflict {
                    return Err(Error::analysis_of(
                        AnalysisKind::FeatureNotEnabled,
                        Some(conflict.span),
                        "ON CONFLICT is not supported",
                    ));
                }
            }
        }
        Ok(())
    }
}

pub(super) fn verify_nested_target(mut target: &ast::Expr) -> Result<()> {
    loop {
        match target {
            ast::Expr::ArrayElement { position, .. } => {
                return Err(Error::invalid_clause(
                    Some(position.span()),
                    "The target of a nested DML statement cannot reference an array element",
                ));
            }
            ast::Expr::DotIdentifier { expr, .. } => target = expr,
            _ => return Ok(()),
        }
    }
}

pub(super) fn verify_update_item_overlap(
    item: &ast::UpdateItem,
    target_ast: &ast::Expr,
    target: &r::Expr,
    path: &str,
    nested: Option<NestedDml<'_>>,
    already: &[UpdateItemAndPath],
) -> Result<()> {
    for prior in already {
        if is_same_field_path(target, &prior.target) {
            let message = match (nested, &prior.value) {
                (None, UpdateValue::Set(_)) => {
                    format!("Update item {path} assigned more than once")
                }
                (None, UpdateValue::Nested(_)) => format!(
                    "Update item {path} cannot be assigned and also updated with a nested statement"
                ),
                (Some(nested), UpdateValue::Set(_)) => format!(
                    "Update item {path} cannot be updated with a nested {} and also assigned a \
                     value",
                    nested.kind().name(),
                ),
                (Some(nested), UpdateValue::Nested(prior)) => {
                    let kind = nested.kind();
                    let invalid_order = matches!(
                        (kind, prior),
                        (NestedKind::Delete, NestedKind::Update | NestedKind::Insert)
                            | (NestedKind::Update, NestedKind::Insert)
                    );
                    if !invalid_order {
                        continue;
                    }
                    return Err(Error::invalid_clause(
                        Some(item.span),
                        format!(
                            "{} occurs after {} for {path}; nested statements referencing the \
                             same field must be written in the order DELETE, UPDATE, INSERT",
                            kind.name(),
                            prior.name(),
                        ),
                    ));
                }
            };
            return Err(Error::duplicate_name(Some(target_ast.span()), message));
        }
        if are_field_paths_overlapping(target, &prior.target) {
            return Err(Error::duplicate_name(
                Some(target_ast.span()),
                format!("Update item {path} overlaps with {}", prior.path),
            ));
        }
    }
    Ok(())
}

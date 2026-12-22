use super::{
    Analyzer, Error, ErrorPriority, NamedColumn, Result, Scope, Type, UpdateItemAndPath, ast,
    field_prefixes, r, reject_on_conflict,
};
use crate::analyzer::shared_names;

pub(super) enum UpdateValue {
    Set(r::DmlValue),
    Nested(NestedKind),
}

/// A nested DML statement's kind, ordered as the nested statements on one field must be written.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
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
pub(super) struct NestedDml<'a> {
    pub(super) kind: NestedKind,
    pub(super) target: &'a ast::Expr,
    alias: Option<&'a ast::Alias>,
    hint: Option<&'a ast::Hint>,
    statement: &'a ast::StatementKind,
}

impl<'a> NestedDml<'a> {
    pub(super) fn of(statement: &'a ast::Statement) -> Self {
        let statement = &statement.kind;
        let (kind, target, alias, hint) = match statement {
            ast::StatementKind::Delete(stmt) => {
                (NestedKind::Delete, &stmt.target, &stmt.alias, &stmt.hint)
            }
            ast::StatementKind::Update(stmt) => {
                (NestedKind::Update, &stmt.target, &stmt.alias, &stmt.hint)
            }
            ast::StatementKind::Insert(stmt) => {
                (NestedKind::Insert, &stmt.target, &None, &stmt.hint)
            }
            _ => unreachable!("the nested DML production only parses DELETE, UPDATE, INSERT"),
        };
        NestedDml {
            kind,
            target,
            alias: alias.as_ref(),
            hint: hint.as_ref(),
            statement,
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
                Some(nested.target.span()),
                format!(
                    "Update target {path} for nested {} must be of type ARRAY, but was {}",
                    nested.kind.name(),
                    target.ty().short_type_name(),
                ),
            ));
        };
        let alias = nested.alias.map_or_else(
            || match nested.target {
                ast::Expr::Path(path) => path.names.last().unwrap().name.as_str(),
                ast::Expr::DotIdentifier { name, .. } => name.name.as_str(),
                _ => "$element",
            },
            |alias| alias.name.name.as_str(),
        );
        let element = self.new_column("$array", alias, (**element_type).clone());
        let names = shared_names([NamedColumn::value_table_of(element.clone())]);
        let scope = self.operand_scope(Some(alias.to_string()), names);
        if let Some(hint) = nested.hint {
            return Err(Error::invalid_clause(
                Some(hint.span),
                format!(
                    "Nested {} statement does not support hints",
                    nested.kind.name()
                ),
            ));
        }
        self.deferred_errors.defer(
            ErrorPriority::DmlFeature,
            "Nested UPDATE not yet supported.",
        );
        match nested.statement {
            ast::StatementKind::Delete(stmt) => {
                if let Some(using) = &stmt.using {
                    return Err(self.missing_table_error().unwrap_or_else(|| {
                        Error::invalid_clause(
                            Some(using.span),
                            "Nested DELETE statement does not support USING clause",
                        )
                    }));
                }
                if let Some(offset) = &stmt.with_offset {
                    return Err(Error::feature_not_enabled(
                        Some(offset.span),
                        "DELETE does not support WITH OFFSET",
                    ));
                }
                self.resolve_dml_where("DELETE", stmt.span, &stmt.where_expr, &scope)?;
                self.check_assert_and_returning(
                    "DELETE",
                    &stmt.assert_rows_modified,
                    &stmt.returning,
                )?;
            }
            ast::StatementKind::Update(stmt) => {
                if let Some(offset) = &stmt.with_offset {
                    return Err(Error::feature_not_enabled(
                        Some(offset.span),
                        "UPDATE ... SET does not support WITH OFFSET",
                    ));
                }
                self.resolve_dml_where("UPDATE", stmt.span, &stmt.where_expr, &scope)?;
                self.check_assert_and_returning(
                    "UPDATE",
                    &stmt.assert_rows_modified,
                    &stmt.returning,
                )?;
                self.resolve_update_items(&stmt.items, None, &scope, &scope, true)?;
            }
            ast::StatementKind::Insert(stmt) => {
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
                        for row in rows {
                            self.resolve_insert_row(row, &columns, &Scope::default())?;
                        }
                    }
                    Some(ast::InsertSource::Query(query)) => {
                        self.resolve_insert_query(query, &columns)?;
                    }
                    None => unreachable!("the nested INSERT grammar requires a source"),
                }
                self.check_assert_and_returning(
                    "INSERT",
                    &stmt.assert_rows_modified,
                    &stmt.returning,
                )?;
                reject_on_conflict(&stmt.on_conflict)?;
            }
            _ => unreachable!("`NestedDml::of` takes only DELETE, UPDATE and INSERT"),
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
    earlier: &[UpdateItemAndPath],
) -> Result<()> {
    for prior in earlier {
        if *target == prior.target {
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
                    nested.kind.name(),
                ),
                (Some(nested), UpdateValue::Nested(prior)) => {
                    let kind = nested.kind;
                    if kind >= *prior {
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
        if field_prefixes(target).any(|prefix| *prefix == prior.target)
            || field_prefixes(&prior.target).any(|prefix| prefix == target)
        {
            return Err(Error::duplicate_name(
                Some(target_ast.span()),
                format!("Update item {path} overlaps with {}", prior.path),
            ));
        }
    }
    Ok(())
}

use super::{Alter, column_action_name, column_named};
use crate::analyzer::{Analyzer, NamedColumn, Scope, column_default, range_variable_name, types};
use crate::ascii::EqIgnoreCase as _;
use crate::ast;
use crate::bigquery::ddl_option::OptionTarget;
use crate::bigquery::deferred_errors::ErrorPriority;
use crate::bigquery::field_name::reserved_column_name_error;
use crate::error::{Error, Result, Span};
use crate::resolved as r;
use crate::types::Type;
use std::rc::Rc;
use std::sync::Arc;

impl Analyzer<'_> {
    pub(super) fn resolve_add_column(
        &mut self,
        add: &ast::AddColumnAction,
        alter: &mut Alter<'_>,
    ) -> Result<r::AlterAction> {
        let table = alter.table_or_none()?;
        let name = &add.definition.name;
        let schema = &add.definition.schema;
        if matches!(schema.info.as_deref(), Some(ast::ColumnInfo::Generated(_)))
            && alter
                .stmt
                .actions
                .iter()
                .any(|action| matches!(action, ast::AlterAction::DropColumn { .. }))
        {
            return Err(Error::invalid_clause(
                Some(add.span),
                "ALTER TABLE does not support mixing ADD COLUMN of generated columns with DROP \
                 COLUMN yet",
            ));
        }
        if alter.adds(&name.name) {
            return Err(Error::duplicate_name(
                Some(name.span),
                format!(
                    "Duplicate column name {} in ALTER TABLE ADD COLUMN",
                    name.name
                ),
            ));
        }
        if let Some(fill) = &add.fill {
            return Err(Error::invalid_clause(
                Some(fill.span()),
                "ALTER TABLE ADD COLUMN with FILL USING is not supported yet",
            ));
        }
        let has = |wanted: fn(&ast::ColumnAttribute) -> bool| {
            crate::analyzer::ddl::column_attributes(schema).any(wanted)
        };
        let key = if has(|a| matches!(a, ast::ColumnAttribute::PrimaryKey { .. })) {
            Some("primary key")
        } else if has(|a| matches!(a, ast::ColumnAttribute::ForeignKey { .. })) {
            Some("foreign key")
        } else {
            None
        };
        if let Some(key) = key {
            return Err(Error::invalid_clause(
                Some(name.span),
                format!(
                    "ALTER TABLE ADD COLUMN does not support {key} attribute (column: {})",
                    name.name
                ),
            ));
        }
        if let Some(position) = &add.position {
            return Err(Error::invalid_clause(
                Some(position.span),
                format!(
                    "ALTER TABLE ADD COLUMN with column position is not supported (column: {})",
                    name.name
                ),
            ));
        }
        let exists = table.is_some_and(|table| column_named(table, &name.name).is_some());
        if exists && !add.is_if_not_exists && !alter.drops(&name.name) {
            return Err(Error::duplicate_name(
                Some(name.span),
                format!("Column already exists: {}", name.name),
            ));
        }

        let scope = match schema.info.as_deref() {
            None => Scope::default(),
            Some(ast::ColumnInfo::Default(_)) => column_default::scope_rejecting_every_column(
                table
                    .into_iter()
                    .flat_map(|table| table.columns())
                    .map(|column| column.name.as_ref())
                    .chain(alter.added_columns.iter().map(|added| &*added.name))
                    .chain([name.as_str()])
                    .filter(|name| !alter.drops(name)),
            ),
            Some(ast::ColumnInfo::Generated(generated)) => {
                if matches!(generated.value, ast::GeneratedColumnValue::Identity(_)) {
                    return Err(Error::invalid_clause(
                        Some(name.span),
                        "ALTER TABLE ADD COLUMN does not support generated identity columns yet",
                    ));
                }
                let (_, table) = self.scan_table(&alter.stmt.name, None)?;
                let table_name = alter.stmt.name.names.last().map(ast::Identifier::as_str);
                let range_variable = range_variable_name(None, table_name);
                let mut scope = self.operand_scope(Some(range_variable), table.columns);
                Rc::make_mut(&mut scope.columns).extend(alter.added_columns.iter().cloned());
                scope
            }
        };
        let column_definition = self.resolve_column_definition(
            &add.definition,
            &alter.stmt.name.to_sql(),
            &scope,
            OptionTarget::Column,
        )?;
        alter
            .added_columns
            .push(NamedColumn::explicit_of(column_definition.column.clone()));
        if !(exists && add.is_if_not_exists) {
            self.defer_field_name_error(reserved_column_name_error(
                &column_definition.name,
                &column_definition.ty,
            ));
        }
        Ok(r::AlterAction::AddColumn(Box::new(r::AddColumnAction {
            is_if_not_exists: add.is_if_not_exists,
            column_definition,
        })))
    }

    pub(super) fn defer_field_name_error(&mut self, error: Option<String>) {
        if let Some(message) = error {
            self.deferred_errors.defer_error(
                ErrorPriority::AlteredFieldName,
                Error::invalid_value(None, message),
            );
        }
    }

    pub(super) fn resolve_alter_column(
        &mut self,
        action: &ast::AlterColumnAction,
        alter: &Alter<'_>,
    ) -> Result<r::AlterAction> {
        let name = column_action_name(&action.kind);
        let sets_generated = |kind: &_| matches!(kind, ast::AlterColumnKind::SetGenerated(_));
        if sets_generated(&action.kind)
            && alter.earlier_actions.iter().any(|earlier| {
                matches!(earlier, ast::AlterAction::AlterColumn(earlier)
                    if sets_generated(&earlier.kind))
            })
        {
            return Err(Error::invalid_clause(
                Some(action.span),
                "ALTER TABLE does not support multiple SET GENERATED actions",
            ));
        }
        if alter.object == r::AlterObject::MaterializedView {
            alter.table_or_none()?;
            return Err(Error::feature_not_enabled(
                Some(action.span),
                format!("ALTER MATERIALIZED VIEW does not support {name}"),
            ));
        }
        let (missing_span, restriction) = match &action.kind {
            ast::AlterColumnKind::SetDataType(_) => (
                action.span,
                format!("ALTER TABLE {name} cannot change the type of"),
            ),
            ast::AlterColumnKind::SetOptions(_) | ast::AlterColumnKind::DropNotNull => {
                (action.name.span, format!("{name} not supported for"))
            }
            _ => (action.name.span, format!("{name} is not supported for")),
        };
        alter.check_column(
            &action.name,
            action.is_if_exists,
            missing_span,
            "Column not found",
            &restriction,
        )?;

        let is_if_exists = action.is_if_exists;
        let column = action.name.name.clone();
        match &action.kind {
            ast::AlterColumnKind::SetOptions(options) => {
                let target = match alter.object {
                    r::AlterObject::View => OptionTarget::ViewColumn,
                    _ => OptionTarget::AlterTableSetOptions,
                };
                Ok(r::AlterAction::AlterColumnOptions {
                    is_if_exists,
                    column,
                    option_list: self.resolve_options_list(Some(options), Some(target))?,
                })
            }
            ast::AlterColumnKind::DropNotNull => Ok(r::AlterAction::AlterColumnDropNotNull {
                is_if_exists,
                column,
            }),
            ast::AlterColumnKind::DropDefault => Ok(r::AlterAction::AlterColumnDropDefault {
                is_if_exists,
                column,
            }),
            ast::AlterColumnKind::DropGenerated => Ok(r::AlterAction::AlterColumnDropGenerated {
                is_if_exists,
                column,
            }),
            ast::AlterColumnKind::SetDataType(schema) => {
                self.resolve_set_data_type(action, schema, alter)
            }
            ast::AlterColumnKind::SetDefault(expr) => {
                let table = alter.table_or_none()?;
                let ty = table
                    .and_then(|table| column_named(table, &column))
                    .map(|column| &column.ty);
                let scope = column_default::scope_rejecting_every_column(
                    table
                        .into_iter()
                        .flat_map(|table| table.columns())
                        .map(|column| column.name.as_ref()),
                );
                Ok(r::AlterAction::AlterColumnSetDefault(Box::new(
                    r::AlterColumnSetDefaultAction {
                        is_if_exists,
                        column,
                        default_value: self.resolve_column_default_value(expr, ty, &scope)?,
                    },
                )))
            }
            ast::AlterColumnKind::SetGenerated(generated) => {
                let ast::GeneratedColumnValue::Identity(identity) = &generated.value else {
                    unreachable!("ALTER COLUMN SET GENERATED parses only an identity clause");
                };
                let table = alter.table_or_none()?;
                let ty = table
                    .and_then(|table| column_named(table, &column))
                    .map(|column| &column.ty);
                let mode = generated.generated_mode;
                let (identity, error) = self.resolve_identity(mode, identity, ty, is_if_exists)?;
                if let Some(error) = error {
                    self.deferred_errors
                        .defer(ErrorPriority::AlteredIdentity, error);
                }
                Ok(r::AlterAction::AlterColumnSetGenerated {
                    is_if_exists,
                    column,
                    identity,
                })
            }
        }
    }

    fn resolve_set_data_type(
        &mut self,
        action: &ast::AlterColumnAction,
        schema: &ast::ColumnSchema,
        alter: &Alter<'_>,
    ) -> Result<r::AlterAction> {
        let Some(table) = alter.table_or_none()? else {
            return Err(Error::unsupported(
                "`ALTER COLUMN ... SET DATA TYPE` in `ALTER TABLE IF EXISTS` on a table that does \
                 not exist",
            ));
        };
        let existing = column_named(table, &action.name.name);
        assert!(
            schema.info.is_none(),
            "SET DATA TYPE parses neither a DEFAULT value nor a generated expression",
        );
        let (mut updated_type, updated_annotations) =
            self.resolve_column_schema(schema, true, OptionTarget::Column)?;
        let annotated = |wanted: fn(&r::ColumnAnnotations) -> bool| {
            updated_annotations
                .as_ref()
                .is_some_and(|annotations| any_annotation(annotations, wanted))
        };
        for (present, what) in [
            (annotated(|a| !a.option_list.is_empty()), "OPTIONS"),
            (annotated(|a| a.not_null), "NOT NULL"),
        ] {
            if present {
                return Err(Error::invalid_clause(
                    Some(schema.span),
                    format!(
                        "For ALTER TABLE ALTER COLUMN SET DATA TYPE, the updated data type \
                         cannot contain {what}"
                    ),
                ));
            }
        }
        let updated_type_parameter_tree =
            r::ColumnAnnotations::type_parameter_tree(updated_annotations.as_ref(), &updated_type);

        if let Some(column) = existing {
            if !types::type_is_assignable(&column.ty, &updated_type) {
                return Err(Error::type_mismatch(
                    Some(action.span),
                    format!(
                        "ALTER TABLE ALTER COLUMN SET DATA TYPE requires that the existing \
                         column type ({}) is assignable to the new type ({})",
                        column.ty.short_type_name(),
                        updated_type.short_type_name(),
                    ),
                ));
            }
            keep_struct_field_case(&column.ty, &mut updated_type);
        }

        Ok(r::AlterAction::AlterColumnSetDataType(Box::new(
            r::AlterColumnSetDataTypeAction {
                is_if_exists: action.is_if_exists,
                column: action.name.name.clone(),
                existing_type: existing.map(|column| column.ty.clone()),
                existing_collation_names: existing
                    .map_or_default(|column| column.collation_names().clone()),
                existing_type_parameters: existing
                    .map_or_default(|column| column.type_parameter_tree().clone()),
                updated_collation: crate::analyzer::ddl::column_annotations_collation(
                    updated_annotations.as_ref(),
                    &updated_type,
                ),
                updated_type,
                updated_type_parameters: updated_type_parameter_tree.parameters,
                updated_type_parameter_tree,
                updated_annotations,
            },
        )))
    }
}

/// Gives the fields of `updated` the names of the same fields of `existing`, which may differ
/// in case.
fn keep_struct_field_case(existing: &Type, updated: &mut Type) {
    match (existing, updated) {
        (Type::Struct(existing), Type::Struct(updated)) if existing.len() == updated.len() => {
            for (existing, updated) in existing.iter().zip(Arc::make_mut(updated)) {
                let updated_name = updated.name.as_deref().unwrap_or("");
                if updated_name.eq_ignore_case(existing.name.as_deref().unwrap_or("")) {
                    updated.name.clone_from(&existing.name);
                    keep_struct_field_case(&existing.ty, &mut updated.ty);
                }
            }
        }
        (Type::Array(existing), Type::Array(updated)) => {
            keep_struct_field_case(existing, Arc::make_mut(updated));
        }
        _ => {}
    }
}

impl<'a> Alter<'a> {
    /// Whether an earlier action adds the column.
    fn adds(&self, name: &str) -> bool {
        let mut added = self.added_columns.iter();
        added.any(|added| added.name.eq_ignore_case(name))
    }

    /// Whether an earlier action drops the column.
    fn drops(&self, column: &str) -> bool {
        self.earlier_actions.iter().any(|action| {
            matches!(action, ast::AlterAction::DropColumn { name, .. }
                if name.name.eq_ignore_case(column))
        })
    }

    pub(super) fn resolve_drop_column(
        &self,
        is_if_exists: bool,
        name: &ast::Identifier,
    ) -> Result<r::AlterAction> {
        if self.drops(&name.name) {
            return Err(Error::invalid_clause(
                Some(name.span),
                format!(
                    "ALTER TABLE DROP COLUMN cannot drop column {} multiple times",
                    name.name
                ),
            ));
        }
        if self.adds(&name.name) {
            return Err(Error::invalid_clause(
                Some(name.span),
                format!(
                    "Column {} cannot be added and dropped by the same ALTER TABLE statement",
                    name.name
                ),
            ));
        }
        self.check_column(
            name,
            is_if_exists,
            name.span,
            "Column not found",
            "ALTER TABLE DROP COLUMN cannot drop",
        )?;
        Ok(r::AlterAction::DropColumn {
            is_if_exists,
            name: name.name.clone(),
        })
    }

    pub(super) fn resolve_rename_column(
        &mut self,
        is_if_exists: bool,
        name: &'a ast::Identifier,
        new_name: &'a ast::Identifier,
    ) -> Result<r::AlterAction> {
        let renamed_to = |names: &[&str], name: &ast::Identifier| {
            names
                .iter()
                .position(|new_name| new_name.eq_ignore_case(&name.name))
        };
        if renamed_to(&self.new_column_names, new_name).is_some() {
            return Err(Error::duplicate_name(
                Some(new_name.span),
                format!(
                    "Another column was renamed to {} in a previous command of the same ALTER \
                     TABLE statement",
                    new_name.name
                ),
            ));
        }
        if let Some(table) = self.table_or_none()? {
            if !self.renamed_columns.contains(&new_name.name)
                && column_named(table, &new_name.name).is_some()
            {
                return Err(Error::duplicate_name(
                    Some(new_name.span),
                    format!("Column already exists: {}", new_name.name),
                ));
            }
            if let Some(index) = renamed_to(&self.new_column_names, name) {
                self.new_column_names[index] = &new_name.name;
            } else if self.renamed_columns.contains(&name.name) {
                return Err(Error::invalid_clause(
                    Some(name.span),
                    format!(
                        "Column {} has been renamed in a previous alter action",
                        name.name
                    ),
                ));
            } else {
                self.check_column(
                    name,
                    is_if_exists,
                    name.span,
                    "ALTER TABLE RENAME COLUMN not found",
                    "ALTER TABLE RENAME COLUMN cannot rename",
                )?;
                self.new_column_names.push(&new_name.name);
                self.renamed_columns.insert(&name.name);
            }
        }
        Ok(r::AlterAction::RenameColumn {
            is_if_exists,
            name: name.name.clone(),
            new_name: new_name.name.clone(),
        })
    }

    /// Rejects a column the table lacks, as `missing` at `missing_span`, and a pseudo-column,
    /// which `restriction` says the action may not name.
    fn check_column(
        &self,
        name: &ast::Identifier,
        is_if_exists: bool,
        missing_span: Span,
        missing: &str,
        restriction: &str,
    ) -> Result<()> {
        let Some(table) = self.table_or_none()? else {
            return Ok(());
        };
        match column_named(table, &name.name) {
            None if !is_if_exists => Err(Error::name_not_found(
                Some(missing_span),
                format!("{missing}: {}", name.name),
            )),
            Some(column) if column.is_pseudo_column() => Err(Error::invalid_clause(
                Some(name.span),
                format!("{restriction} pseudo-column {}", name.name),
            )),
            _ => Ok(()),
        }
    }
}

fn any_annotation(
    annotations: &r::ColumnAnnotations,
    wanted: fn(&r::ColumnAnnotations) -> bool,
) -> bool {
    wanted(annotations)
        || annotations
            .child_list
            .iter()
            .any(|child| any_annotation(child, wanted))
}

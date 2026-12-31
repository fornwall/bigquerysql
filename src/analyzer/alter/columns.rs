use super::*;
use crate::analyzer::ddl::column_attributes;
use crate::bigquery::field_name::reserved_column_name_error;
use crate::catalog::column_named;

impl Analyzer<'_> {
    pub(super) fn resolve_add_column(
        &mut self,
        add: &ast::AddColumnAction,
        alter: &mut Alter<'_>,
    ) -> Result<r::AlterAction> {
        let table = alter.table_or_none()?;
        let ast::Identifier { name, span: at } = &add.definition.name;
        let schema = &add.definition.schema;
        let mut actions = alter.stmt.actions.iter();
        if matches!(schema.info.as_deref(), Some(ast::ColumnInfo::Generated(_)))
            && actions.any(|action| matches!(action, ast::AlterAction::DropColumn { .. }))
        {
            reject!(
                add.span,
                "ALTER TABLE does not support mixing ADD COLUMN of generated columns with DROP \
                 COLUMN yet"
            );
        }
        if alter.adds(name) {
            reject!(
                *at,
                "Duplicate column name {name} in ALTER TABLE ADD COLUMN"
            );
        }
        if let Some(fill) = &add.fill {
            reject!(
                fill.span(),
                "ALTER TABLE ADD COLUMN with FILL USING is not supported yet"
            );
        }
        let has = |wanted: fn(&_) -> bool| column_attributes(schema).any(wanted);
        let is_primary = has(|it| matches!(it, ast::ColumnAttribute::PrimaryKey { .. }));
        if is_primary || has(|it| matches!(it, ast::ColumnAttribute::ForeignKey { .. })) {
            let key = if is_primary { "primary" } else { "foreign" };
            reject!(
                *at,
                "ALTER TABLE ADD COLUMN does not support {key} key attribute (column: {name})"
            );
        }
        if let Some(position) = &add.position {
            reject!(
                position.span,
                "ALTER TABLE ADD COLUMN with column position is not supported (column: {name})"
            );
        }
        let exists = table.is_some_and(|table| column_named(&table.columns, name).is_some());
        if exists && !add.is_if_not_exists && !alter.drops(name) {
            reject!(*at, "Column already exists: {name}");
        }

        let scope = match schema.info.as_deref() {
            None => Scope::default(),
            Some(ast::ColumnInfo::Default(_)) => {
                let mut names = column_names(table);
                names.extend(alter.added_columns.iter().map(|added| &*added.name));
                names.push(&**name);
                names.retain(|name| !alter.drops(name));
                column_default::scope_rejecting_every_column(&names)
            }
            Some(ast::ColumnInfo::Generated(generated)) => {
                if matches!(generated.value, ast::GeneratedColumnValue::Identity(_)) {
                    reject!(
                        *at,
                        "ALTER TABLE ADD COLUMN does not support generated identity columns yet"
                    );
                }
                let (scan, table) = self.scan_table(&alter.stmt.name, None)?;
                alter.table_scan = Some(Box::new(scan));
                let range_variable = range_variable_name(None, &alter.stmt.name);
                let columns = self.scope_of(table.columns);
                let mut scope = self.operand_scope(Some(range_variable), columns);
                Rc::make_mut(&mut scope.columns).extend(alter.added_columns.iter().cloned());
                scope
            }
        };
        let producer = alter.stmt.name.to_sql();
        let column_definition = self.resolve_column_definition(
            &add.definition,
            &producer,
            &scope,
            OptionTarget::Column,
        )?;
        let added = NamedColumn::explicit_of(column_definition.column.clone());
        alter.added_columns.push(added);
        if !(exists && add.is_if_not_exists) {
            let (name, ty) = (&column_definition.name, &column_definition.ty);
            self.defer_field_name_error(reserved_column_name_error(name, ty));
        }
        Ok(r::AlterAction::AddColumn(Box::new(r::AddColumnAction {
            is_if_not_exists: add.is_if_not_exists,
            column_definition,
        })))
    }

    pub(super) fn defer_field_name_error(&mut self, error: Option<String>) {
        self.deferred_errors
            .defer(Before::Names, error.map(Error::invalid_value));
    }

    pub(super) fn resolve_alter_column(
        &mut self,
        action: &ast::AlterColumnAction,
        alter: &Alter<'_>,
    ) -> Result<r::AlterAction> {
        let (name, at) = (column_action_name(&action.kind), action.span);
        let sets_generated = |kind: &_| matches!(kind, ast::AlterColumnKind::SetGenerated(_));
        if sets_generated(&action.kind)
            && alter.earlier_actions.iter().any(|earlier| {
                matches!(earlier, ast::AlterAction::AlterColumn(earlier)
                    if sets_generated(&earlier.kind))
            })
        {
            reject!(
                at,
                "ALTER TABLE does not support multiple SET GENERATED actions"
            );
        }
        if alter.stmt.object == ast::AlterObject::MaterializedView {
            alter.table_or_none()?;
            reject!(at, "ALTER MATERIALIZED VIEW does not support {name}");
        }
        let (missing_span, restriction) = match &action.kind {
            ast::AlterColumnKind::SetDataType(_) => {
                (at, format!("ALTER TABLE {name} cannot change the type of"))
            }
            ast::AlterColumnKind::SetOptions(_) | ast::AlterColumnKind::DropNotNull => {
                (action.name.span, format!("{name} not supported for"))
            }
            _ => (action.name.span, format!("{name} is not supported for")),
        };
        let is_if_exists = action.is_if_exists;
        let missing = "Column not found";
        alter.check_column(
            &action.name,
            is_if_exists,
            missing_span,
            missing,
            &restriction,
        )?;

        let table = alter.table_or_none()?;
        let column = table.and_then(|table| column_named(&table.columns, &action.name.name));
        let change = match &action.kind {
            ast::AlterColumnKind::SetOptions(options) => {
                let target = match alter.stmt.object {
                    ast::AlterObject::View => OptionTarget::ViewColumn,
                    _ => OptionTarget::AlterTableSetOptions,
                };
                r::ColumnChange::SetOptions {
                    option_list: self.resolve_altered_options(options, target)?,
                }
            }
            ast::AlterColumnKind::DropNotNull => r::ColumnChange::DropNotNull,
            ast::AlterColumnKind::DropDefault => r::ColumnChange::DropDefault,
            ast::AlterColumnKind::DropGenerated => r::ColumnChange::DropGenerated,
            ast::AlterColumnKind::SetDataType(_) if table.is_none() => {
                return Err(Error::unsupported(
                    "`ALTER COLUMN ... SET DATA TYPE` in `ALTER TABLE IF EXISTS` on a table that \
                     does not exist",
                ));
            }
            ast::AlterColumnKind::SetDataType(schema) => {
                self.resolve_set_data_type(action, schema, column, &alter.stmt.name)?
            }
            ast::AlterColumnKind::SetDefault(expr) => {
                let ty = column.map(|column| &column.ty);
                let scope = column_default::scope_rejecting_every_column(&column_names(table));
                r::ColumnChange::SetDefault {
                    type_parameters: column
                        .filter(|column| *column.name == *action.name.name)
                        .map_or_default(|column| column.type_parameters.clone()),
                    default_value: self.resolve_column_default_value(expr, ty, &scope)?,
                }
            }
            ast::AlterColumnKind::SetGenerated(generated) => {
                let ast::GeneratedColumnValue::Identity(identity) = &generated.value else {
                    unreachable!("ALTER COLUMN SET GENERATED parses only an identity clause");
                };
                let ty = column.map(|column| &column.ty);
                let mode = generated.generated_mode;
                let (identity, error) = self.resolve_identity(mode, identity, ty, is_if_exists)?;
                self.deferred_errors
                    .defer(Before::Declaration, error.map(|error| invalid!("{error}")));
                r::ColumnChange::SetGenerated { identity }
            }
        };
        let column = action.name.name.to_string();
        let altered = r::AlterColumnAction {
            is_if_exists,
            column,
            change,
        };
        Ok(r::AlterAction::AlterColumn(Box::new(altered)))
    }

    fn resolve_set_data_type(
        &mut self,
        action: &ast::AlterColumnAction,
        schema: &ast::ColumnSchema,
        existing: Option<&crate::catalog::Column>,
        table: &ast::PathExpression,
    ) -> Result<r::ColumnChange> {
        assert!(
            schema.info.is_none(),
            "SET DATA TYPE parses neither a DEFAULT value nor a generated expression",
        );
        let (mut updated_type, updated_annotations) =
            self.resolve_column_schema(schema, true, OptionTarget::Column)?;
        let has = |wanted| {
            let annotations = updated_annotations.as_ref();
            annotations.is_some_and(|annotations| any_annotation(annotations, wanted))
        };
        let what = if has(|a| !a.option_list.is_empty()) {
            "OPTIONS"
        } else {
            "NOT NULL"
        };
        if what == "OPTIONS" || has(|a| a.not_null) {
            reject!(
                schema.span,
                "For ALTER TABLE ALTER COLUMN SET DATA TYPE, the updated data type cannot contain \
                 {what}"
            );
        }
        if let Some(column) = existing {
            if !types::type_is_assignable(&column.ty, &updated_type) {
                return Err(mismatch!(
                    action.span,
                    "ALTER TABLE ALTER COLUMN SET DATA TYPE requires that the existing column \
                         type ({}) is assignable to the new type ({})",
                    column.ty.short_type_name(),
                    updated_type.short_type_name()
                ));
            }
            keep_struct_field_case(&column.ty, &mut updated_type);
        }

        let name = &action.name.name;
        let column = self.new_column(&table.to_sql(), Arc::clone(name), updated_type);
        Ok(r::ColumnChange::SetDataType {
            existing: existing.cloned(),
            updated: Box::new(r::ColumnDefinition {
                annotations: updated_annotations,
                ..r::ColumnDefinition::plain(name.to_string(), column)
            }),
        })
    }
}

fn column_names(table: Option<&CatalogTable>) -> Vec<&str> {
    table.map_or_default(|table| table.columns.iter().map(|column| &*column.name).collect())
}

/// Gives the fields of `updated` the case that their names have in `existing`.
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
    fn adds(&self, name: &str) -> bool {
        let mut added = self.added_columns.iter();
        added.any(|added| added.name.eq_ignore_case(name))
    }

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
        let (dropped, at) = (&name.name, name.span);
        if self.drops(dropped) {
            reject!(
                at,
                "ALTER TABLE DROP COLUMN cannot drop column {dropped} multiple times"
            );
        }
        if self.adds(dropped) {
            reject!(
                at,
                "Column {dropped} cannot be added and dropped by the same ALTER TABLE statement"
            );
        }
        let restriction = "ALTER TABLE DROP COLUMN cannot drop";
        self.check_column(name, is_if_exists, at, "Column not found", restriction)?;
        let name = dropped.to_string();
        Ok(r::AlterAction::DropColumn { is_if_exists, name })
    }

    pub(super) fn resolve_rename_column(
        &mut self,
        is_if_exists: bool,
        name: &'a ast::Identifier,
        new_name: &'a ast::Identifier,
    ) -> Result<r::AlterAction> {
        let (old, new) = (&name.name, &new_name.name);
        let renamed_to = |names: &[&str], name: &str| {
            names
                .iter()
                .position(|new_name| new_name.eq_ignore_case(name))
        };
        if renamed_to(&self.new_column_names, new).is_some() {
            reject!(
                new_name.span,
                "Another column was renamed to {new} in a previous command of the same ALTER \
                 TABLE statement"
            );
        }
        if let Some(table) = self.table_or_none()? {
            if !self.renamed_columns.contains(new) && column_named(&table.columns, new).is_some() {
                reject!(new_name.span, "Column already exists: {new}");
            }
            if let Some(index) = renamed_to(&self.new_column_names, old) {
                self.new_column_names[index] = new;
            } else if self.renamed_columns.contains(old) {
                reject!(
                    name.span,
                    "Column {old} has been renamed in a previous alter action"
                );
            } else {
                let missing = "ALTER TABLE RENAME COLUMN not found";
                let restriction = "ALTER TABLE RENAME COLUMN cannot rename";
                self.check_column(name, is_if_exists, name.span, missing, restriction)?;
                self.new_column_names.push(new);
                self.renamed_columns.insert(old);
            }
        }
        Ok(r::AlterAction::RenameColumn {
            is_if_exists,
            name: old.to_string(),
            new_name: new.to_string(),
        })
    }

    /// Rejects a missing column as `missing`, and a pseudo-column as `restriction` says.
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
        let ast::Identifier { name, span } = name;
        match column_named(&table.columns, name) {
            None if !is_if_exists => Err(not_found!(missing_span, "{missing}: {name}")),
            Some(column) if column.is_pseudo => {
                Err(invalid!(*span, "{restriction} pseudo-column {name}"))
            }
            _ => Ok(()),
        }
    }
}

fn any_annotation(
    annotations: &r::ColumnAnnotations,
    wanted: fn(&r::ColumnAnnotations) -> bool,
) -> bool {
    let mut children = annotations.child_list.iter();
    wanted(annotations) || children.any(|child| any_annotation(child, wanted))
}

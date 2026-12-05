use super::AlterObjectActions;
use super::gates::column_not_found;
use crate::analyzer::{Analyzer, column_default, types};
use crate::ast;
use crate::error::{Error, Result};
use crate::product::ddl_option::OptionSite;
use crate::product::field_name::the_first_reserved_field_name;
use crate::product::rejection_priority::RejectionPriority;
use crate::resolved as r;
use crate::types::{Type, TypeParameterTree};
use std::sync::Arc;

impl Analyzer<'_> {
    pub(super) fn resolve_add_column<'a>(
        &mut self,
        add: &'a ast::AddColumnAction,
        alter: &mut AlterObjectActions<'a>,
    ) -> Result<r::AlterAction> {
        alter.table_or_none()?;
        if let Some(ast::ColumnInfo::Generated(_)) = add.definition.schema.info.as_deref()
            && alter.has_drop_column_action
        {
            return Err(Error::invalid_clause(
                Some(add.span),
                "ALTER TABLE does not support mixing ADD COLUMN of generated columns with DROP \
                 COLUMN yet",
            ));
        }

        let name = &add.definition.name;
        if !alter.new_columns.insert(&name.name) {
            return Err(Error::duplicate_name(
                Some(name.span),
                format!(
                    "Duplicate column name {} in ALTER TABLE ADD COLUMN",
                    name.name
                ),
            ));
        }
        alter.new_columns_in_order.push(&name.name);
        if let Some(fill) = &add.fill {
            return Err(Error::invalid_clause(
                Some(fill.span()),
                "ALTER TABLE ADD COLUMN with FILL USING is not supported yet",
            ));
        }
        let carries = |wanted: fn(&ast::ColumnAttribute) -> bool| {
            crate::analyzer::ddl::column_attributes(&add.definition.schema).any(wanted)
        };
        for (present, what) in [
            (
                carries(|a| matches!(a, ast::ColumnAttribute::PrimaryKey { .. })),
                "primary key",
            ),
            (
                carries(|a| matches!(a, ast::ColumnAttribute::ForeignKey { .. })),
                "foreign key",
            ),
        ] {
            if present {
                return Err(Error::invalid_clause(
                    Some(name.span),
                    format!(
                        "ALTER TABLE ADD COLUMN does not support {what} attribute (column: {})",
                        name.name
                    ),
                ));
            }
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
        if let Some(table) = alter.table_or_none()?
            && !add.is_if_not_exists
            && !alter.columns_to_drop.contains(&name.name)
            && table
                .columns()
                .iter()
                .any(|c| c.name.eq_ignore_ascii_case(&name.name))
        {
            return Err(Error::duplicate_name(
                Some(name.span),
                format!("Column already exists: {}", name.name),
            ));
        }

        let table_name = alter.table_name.clone();
        let default_scope = column_default::scope_refusing_every_column(
            alter
                .table_or_none()?
                .into_iter()
                .flat_map(|table| table.columns())
                .map(|c| c.name.as_ref())
                .chain(alter.new_columns_in_order.iter().copied())
                .filter(|name| !alter.columns_to_drop.contains(name)),
        );
        let column_definition = self.resolve_column_definition(
            &add.definition,
            &table_name,
            &default_scope,
            OptionSite::Column,
        )?;
        let kept_as_it_stands = add.is_if_not_exists
            && alter.table_or_none()?.is_some_and(|table| {
                table
                    .columns()
                    .iter()
                    .any(|c| c.name.eq_ignore_ascii_case(&name.name))
            });
        if !kept_as_it_stands {
            self.note_a_refused_altered_field_name(the_first_reserved_field_name(
                &column_definition.name,
                &column_definition.ty,
            ));
        }
        Ok(r::AlterAction::AddColumn(Box::new(r::AddColumnAction {
            is_if_not_exists: add.is_if_not_exists,
            column_definition,
        })))
    }

    pub(super) fn note_a_refused_altered_field_name(&mut self, refusal: Option<String>) {
        if let Some(sentence) = refusal {
            self.collected_rejections
                .note(RejectionPriority::AlteredFieldName, sentence);
        }
    }

    pub(super) fn resolve_alter_column<'a>(
        &mut self,
        action: &'a ast::AlterColumnAction,
        alter: &mut AlterObjectActions<'a>,
    ) -> Result<r::AlterAction> {
        alter.refuse_a_column_action_the_object_or_bigquery_lacks(action)?;
        alter.table_or_none()?;
        let is_if_exists = action.is_if_exists;
        let column = action.name.name.clone();
        match &action.kind {
            ast::AlterColumnKind::SetOptions(options) => {
                alter.refuse_a_missing_or_pseudo_column(action, |name| {
                    format!("ALTER COLUMN SET OPTIONS not supported for pseudo-column {name}")
                })?;
                let site = match alter.object {
                    r::AlterObject::View => OptionSite::ViewColumn,
                    _ => OptionSite::AlterTableSetOptions,
                };
                Ok(r::AlterAction::AlterColumnOptions {
                    is_if_exists,
                    column,
                    option_list: self.resolve_options_list(Some(options), Some(site))?,
                })
            }
            ast::AlterColumnKind::DropNotNull => {
                alter.refuse_a_missing_or_pseudo_column(action, |name| {
                    format!("ALTER COLUMN DROP NOT NULL not supported for pseudo-column {name}")
                })?;
                Ok(r::AlterAction::AlterColumnDropNotNull {
                    is_if_exists,
                    column,
                })
            }
            ast::AlterColumnKind::DropDefault => {
                alter.refuse_a_missing_or_pseudo_column(action, |name| {
                    format!("ALTER COLUMN DROP DEFAULT is not supported for pseudo-column {name}")
                })?;
                Ok(r::AlterAction::AlterColumnDropDefault {
                    is_if_exists,
                    column,
                })
            }
            ast::AlterColumnKind::SetDataType(schema) => {
                self.resolve_alter_column_set_data_type(action, schema, alter)
            }
            ast::AlterColumnKind::SetDefault(expr) => {
                self.resolve_alter_column_set_default(action, expr, alter)
            }
            ast::AlterColumnKind::DropGenerated => {
                alter.refuse_a_missing_or_pseudo_column(action, |name| {
                    format!("ALTER COLUMN DROP GENERATED is not supported for pseudo-column {name}")
                })?;
                Ok(r::AlterAction::AlterColumnDropGenerated {
                    is_if_exists,
                    column,
                })
            }
            ast::AlterColumnKind::SetGenerated(_) => {
                unreachable!(
                    "`refuse_a_table_column_action_bigquery_lacks` answered it outright above, \
                     citing the feature row that says BigQuery lacks it"
                )
            }
        }
    }

    fn resolve_alter_column_set_default(
        &mut self,
        action: &ast::AlterColumnAction,
        expr: &ast::Expr,
        alter: &AlterObjectActions<'_>,
    ) -> Result<r::AlterAction> {
        alter.refuse_a_missing_or_pseudo_column(action, |name| {
            format!("ALTER COLUMN SET DEFAULT is not supported for pseudo-column {name}")
        })?;
        let table = alter.table_or_none()?;
        let altered_type = table.and_then(|table| {
            table
                .columns()
                .iter()
                .find(|c| c.name.eq_ignore_ascii_case(&action.name.name))
                .map(|c| c.ty.clone())
        });
        let scope = column_default::scope_refusing_every_column(
            table
                .into_iter()
                .flat_map(|table| table.columns())
                .map(|c| c.name.as_ref()),
        );
        let default_value =
            self.resolve_column_default_value(expr, altered_type.as_ref(), &scope)?;
        Ok(r::AlterAction::AlterColumnSetDefault(Box::new(
            r::AlterColumnSetDefaultAction {
                is_if_exists: action.is_if_exists,
                column: action.name.name.clone(),
                default_value,
            },
        )))
    }

    fn resolve_alter_column_set_data_type(
        &mut self,
        action: &ast::AlterColumnAction,
        schema: &ast::ColumnSchema,
        alter: &AlterObjectActions<'_>,
    ) -> Result<r::AlterAction> {
        let Some(table) = alter.table_or_none()?.cloned() else {
            return Err(Error::unsupported(
                "`ALTER TABLE IF EXISTS <missing table> ALTER COLUMN ... SET DATA TYPE` (upstream \
                 leaves `updated_type` null where the table is absent, and a typeless action is \
                 not modelled)",
            ));
        };
        let existing = table
            .columns()
            .iter()
            .find(|c| c.name.eq_ignore_ascii_case(&action.name.name));
        alter.refuse_a_missing_or_pseudo_column_named(
            &action.name,
            action.is_if_exists,
            |name| column_not_found(action.span, name),
            |name| {
                format!(
                    "ALTER TABLE ALTER COLUMN SET DATA TYPE cannot change the type of \
                     pseudo-column {name}"
                )
            },
        )?;

        assert!(
            schema.info.is_none(),
            "SET DATA TYPE is parsed by `parse_field_schema`, which fills neither a DEFAULT value \
             nor a generated expression, so the type and annotations are the whole schema here",
        );
        let (mut updated_type, updated_annotations) =
            self.resolve_column_type_and_annotations(schema, OptionSite::Column)?;
        if let Some(annotations) = &updated_annotations {
            for (present, what) in [
                (
                    annotations_carry(annotations, |a| !a.option_list.is_empty()),
                    "OPTIONS",
                ),
                (annotations_carry(annotations, |a| a.not_null), "NOT NULL"),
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
        }
        let updated_type_parameter_tree =
            type_parameter_tree(&updated_type, updated_annotations.as_ref());
        let updated_type_parameters = updated_type_parameter_tree.parameters;

        if let Some(column) = existing
            && !types::type_is_assignable(&column.ty, &updated_type)
        {
            return Err(Error::type_mismatch(
                Some(action.span),
                format!(
                    "ALTER TABLE ALTER COLUMN SET DATA TYPE requires that the existing column \
                     type ({}) is assignable to the new type ({})",
                    column.ty.short_type_name(),
                    updated_type.short_type_name(),
                ),
            ));
        }
        if let Some(column) = existing {
            preserve_struct_field_spelling(&column.ty, &mut updated_type);
        }

        Ok(r::AlterAction::AlterColumnSetDataType(Box::new(
            r::AlterColumnSetDataTypeAction {
                is_if_exists: action.is_if_exists,
                column: action.name.name.clone(),
                existing_type: existing.map(|column| column.ty.clone()),
                existing_collation_names: existing
                    .map_or_default(|column| column.collation_names().clone()),
                existing_type_parameters: existing
                    .map_or_else(TypeParameterTree::default, |column| {
                        column.type_parameter_tree().clone()
                    }),
                updated_collation: crate::analyzer::ddl::column_annotations_collation(
                    updated_annotations.as_ref(),
                    &updated_type,
                ),
                updated_type,
                updated_type_parameters,
                updated_type_parameter_tree,
                updated_annotations,
            },
        )))
    }
}

fn preserve_struct_field_spelling(existing: &Type, updated: &mut Type) {
    match (existing, updated) {
        (Type::Struct(existing), Type::Struct(updated)) if existing.len() == updated.len() => {
            let updated = Arc::make_mut(updated);
            for (existing, updated) in existing.iter().zip(updated.iter_mut()) {
                if existing
                    .name
                    .as_deref()
                    .unwrap_or("")
                    .eq_ignore_ascii_case(updated.name.as_deref().unwrap_or(""))
                {
                    updated.name.clone_from(&existing.name);
                    preserve_struct_field_spelling(&existing.ty, &mut updated.ty);
                }
            }
        }
        (Type::Array(existing), Type::Array(updated)) => {
            preserve_struct_field_spelling(existing, Arc::make_mut(updated));
        }
        _ => {}
    }
}

impl<'a> AlterObjectActions<'a> {
    pub(super) fn resolve_drop_column(
        &mut self,
        is_if_exists: bool,
        name: &'a ast::Identifier,
    ) -> Result<r::AlterAction> {
        if !self.columns_to_drop.insert(&name.name) {
            return Err(Error::invalid_clause(
                Some(name.span),
                format!(
                    "ALTER TABLE DROP COLUMN cannot drop column {} multiple times",
                    name.name
                ),
            ));
        }
        if self.new_columns.contains(&name.name) {
            return Err(Error::invalid_clause(
                Some(name.span),
                format!(
                    "Column {} cannot be added and dropped by the same ALTER TABLE statement",
                    name.name
                ),
            ));
        }
        self.refuse_a_missing_or_pseudo_column_named(
            name,
            is_if_exists,
            |missing| column_not_found(name.span, missing),
            |pseudo| format!("ALTER TABLE DROP COLUMN cannot drop pseudo-column {pseudo}"),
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
        new_name: &ast::Identifier,
    ) -> Result<r::AlterAction> {
        if self.renamed_to(&new_name.name).is_some() {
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
            if !self.columns_to_rename.contains(&new_name.name)
                && table
                    .columns()
                    .iter()
                    .any(|c| c.name.eq_ignore_ascii_case(&new_name.name))
            {
                return Err(Error::duplicate_name(
                    Some(new_name.span),
                    format!("Column already exists: {}", new_name.name),
                ));
            }
            if let Some(index) = self.renamed_to(&name.name) {
                let catalog_name = self.columns_renamed_from[index].1.clone();
                self.columns_renamed_from[index] = (new_name.name.clone(), catalog_name);
            } else if self.columns_to_rename.contains(&name.name) {
                return Err(Error::invalid_clause(
                    Some(name.span),
                    format!(
                        "Column {} has been renamed in a previous alter action",
                        name.name
                    ),
                ));
            } else {
                self.refuse_a_missing_or_pseudo_column_named(
                    name,
                    is_if_exists,
                    |missing| {
                        Error::name_not_found(
                            Some(name.span),
                            format!("ALTER TABLE RENAME COLUMN not found: {missing}"),
                        )
                    },
                    |pseudo| {
                        format!("ALTER TABLE RENAME COLUMN cannot rename pseudo-column {pseudo}")
                    },
                )?;
                self.columns_renamed_from
                    .push((new_name.name.clone(), name.name.clone()));
                self.columns_to_rename.insert(&name.name);
            }
        }
        Ok(r::AlterAction::RenameColumn {
            is_if_exists,
            name: name.name.clone(),
            new_name: new_name.name.clone(),
        })
    }

    fn renamed_to(&self, name: &str) -> Option<usize> {
        self.columns_renamed_from
            .iter()
            .position(|(new_name, _)| new_name.eq_ignore_ascii_case(name))
    }
}

fn annotations_carry(
    annotations: &r::ColumnAnnotations,
    want: fn(&r::ColumnAnnotations) -> bool,
) -> bool {
    want(annotations)
        || annotations
            .child_list
            .iter()
            .any(|child| annotations_carry(child, want))
}

fn type_parameter_tree(ty: &Type, annotations: Option<&r::ColumnAnnotations>) -> TypeParameterTree {
    let child = |index| annotations.and_then(|annotations| annotations.child_list.get(index));
    let children = match ty {
        Type::Struct(fields) => fields
            .iter()
            .enumerate()
            .map(|(index, field)| type_parameter_tree(&field.ty, child(index)))
            .collect(),
        Type::Array(element) => vec![type_parameter_tree(element, child(0))],
        _ => Vec::new(),
    };
    TypeParameterTree {
        parameters: annotations.map_or_default(|annotations| annotations.type_parameters),
        children,
    }
}

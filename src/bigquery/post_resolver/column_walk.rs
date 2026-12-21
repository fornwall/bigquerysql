use super::collation::{
    specs_written_by_a_collate_call, unsupported_collation, written_spec_reaching_the_column,
};
use super::column_default::added_column_default;
use super::fields::first_rejected_field;
use super::option_constant_expression::{
    OptionValueChecker, ordered_option_values, rounding_mode_value,
};
use super::*;
use crate::bigquery::option_setting::OptionList;

pub(super) fn first_rejected_column(
    stmt: &r::Statement,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    if let r::Statement::CreateExternalTable(create) = stmt {
        let mut walk = ColumnWalk {
            values,
            field_site: |path| ListSite::ExternalTableField(path),
        };
        return walk.annotated_columns(&create.base.column_definition_list);
    }
    let table = TableCreation::of(stmt);
    let mut walk = ColumnWalk {
        values,
        field_site: match table {
            Some(TableCreation::Load(_)) => |path| ListSite::LoadDataField(path),
            Some(TableCreation::Schema(_) | TableCreation::Query(_)) | None => {
                |path| ListSite::Field(path)
            }
        },
    };
    if let Some(table) = table {
        walk.created_columns(stmt, table)?;
    }
    if let r::Statement::AlterObject(alter) = stmt {
        walk.altered_columns(alter)?;
    }
    if let r::Statement::CreateView(view) = stmt {
        walk.annotated_columns(&view.base.column_definition_list)?;
    }
    Ok(())
}

struct ColumnWalk<'w, 'c> {
    values: &'w mut OptionValueChecker<'c>,
    field_site: for<'p> fn(&'p str) -> ListSite<'p>,
}

fn rejected(message: Option<String>) -> Result<()> {
    message.map_or(Ok(()), reject)
}

impl ColumnWalk<'_, '_> {
    fn created_columns(&mut self, stmt: &r::Statement, table: TableCreation<'_>) -> Result<()> {
        let base = table.base();
        if !matches!(table, TableCreation::Load(_)) {
            rejected(
                base.collation_name
                    .unsupported_name()
                    .map(unsupported_collation),
            )?;
        }
        let written = specs_written_by_a_collate_call(stmt);
        for column in base.column_definition_list.iter().rev() {
            if let Some(annotations) = &column.annotations {
                self.annotated_field(&column.name, &column.ty, annotations)?;
            }
            rejected(
                written_spec_reaching_the_column(&column.column.collation, &written)
                    .map(unsupported_collation),
            )?;
        }
        Ok(())
    }

    fn annotated_columns(&mut self, columns: &[r::ColumnDefinition]) -> Result<()> {
        for column in columns.iter().rev() {
            if let Some(annotations) = &column.annotations {
                self.annotated_field(&column.name, &column.ty, annotations)?;
            }
        }
        Ok(())
    }

    fn altered_columns(&mut self, alter: &r::AlterObjectStmt) -> Result<()> {
        for action in &alter.alter_action_list {
            match action {
                r::AlterAction::AddColumn(add) => self.added_column(&add.column_definition)?,
                r::AlterAction::AlterColumnSetDataType(set) => {
                    if let Some(annotations) = &set.updated_annotations {
                        self.annotated_field(&set.column, &set.updated_type, annotations)?;
                    }
                }
                r::AlterAction::SetOptions { .. }
                | r::AlterAction::AddConstraint(_)
                | r::AlterAction::DropConstraint { .. }
                | r::AlterAction::DropPrimaryKey { .. }
                | r::AlterAction::DropColumn { .. }
                | r::AlterAction::RenameColumn { .. }
                | r::AlterAction::RenameTo { .. }
                | r::AlterAction::SetCollate { .. }
                | r::AlterAction::AlterColumnOptions { .. }
                | r::AlterAction::AlterColumnDropNotNull { .. }
                | r::AlterAction::AlterColumnDropGenerated { .. }
                | r::AlterAction::AlterColumnDropDefault { .. }
                | r::AlterAction::AlterColumnSetDefault(_)
                | r::AlterAction::Rebuild => {}
            }
        }
        Ok(())
    }

    fn added_column(&mut self, column: &r::ColumnDefinition) -> Result<()> {
        if let Some(annotations) = &column.annotations {
            self.annotated_field(&column.name, &column.ty, annotations)?;
        }
        rejected(first_rejected_field(&column.name, &column.ty))?;
        rejected(
            column
                .annotations
                .as_ref()
                .is_some_and(|annotations| annotations.not_null)
                .then(|| {
                    format!(
                        "Cannot add required fields to an existing schema. (field: {})",
                        column.name
                    )
                }),
        )?;
        rejected(added_column_default(column))
    }

    fn annotated_field(
        &mut self,
        path: &str,
        ty: &Type,
        annotations: &r::ColumnAnnotations,
    ) -> Result<()> {
        rejected(not_null_on_an_array(path, ty, annotations))?;
        rejected(max_type_parameter(path, annotations))?;
        rejected(options_on_an_array_element(path, ty, annotations))?;
        let deferred = self.field_options(path, &annotations.option_list)?;
        rejected(unsupported_column_collation(annotations))?;
        if let Some(error) = deferred {
            return Err(error);
        }
        for (path, ty, child) in fields_last_to_first(path, ty, annotations) {
            self.annotated_field(&path, ty, child)?;
        }
        Ok(())
    }

    fn field_options(
        &mut self,
        path: &str,
        options: &[r::ResolvedOption],
    ) -> Result<Option<Error>> {
        let site = (self.field_site)(path);
        let mut deferred = None;
        ordered_option_values(options, &site, |option| {
            let value = self.values.value(option, &site)?;
            if option.name.eq_ignore_case("rounding_mode")
                && let Some(value) = &value
            {
                rounding_mode_value(value, "rounding_mode", OptionList::Field(path))?;
            }
            let folded = crate::ascii::lower(&option.name);
            if let Some(rejection) = rejected_at_site(&site, folded.as_str(), &option.name)
                && deferred.is_none()
            {
                debug_assert_eq!(rejection.timing, OptionNameRejectionTiming::AfterValue);
                deferred = match value.as_deref() {
                    Some(r::Value::Null) => None,
                    Some(r::Value::Bool(true)) => {
                        Some(Error::product_restriction(None, rejection.message))
                    }
                    _ => Some(Error::unsupported(format!(
                        "a column's `{}` option set to anything but TRUE or NULL",
                        option.name
                    ))),
                };
            }
            Ok(())
        })?;
        Ok(deferred)
    }
}

fn not_null_on_an_array(
    path: &str,
    ty: &Type,
    annotations: &r::ColumnAnnotations,
) -> Option<String> {
    (annotations.not_null && matches!(ty, Type::Array(_))).then(|| {
        format!(
            "NOT NULL cannot be applied to ARRAY field '{path}'. NULL arrays are always stored \
             as an empty array."
        )
    })
}

fn max_type_parameter(path: &str, annotations: &r::ColumnAnnotations) -> Option<String> {
    annotations
        .type_parameters
        .holds_the_max_keyword()
        .then(|| format!("Field '{path}' has unsupported type parameter MAX"))
}

fn options_on_an_array_element(
    path: &str,
    ty: &Type,
    annotations: &r::ColumnAnnotations,
) -> Option<String> {
    (matches!(ty, Type::Array(_))
        && annotations
            .child_list
            .first()
            .is_some_and(|element| !element.option_list.is_empty()))
    .then(|| {
        format!(
            "OPTIONS cannot be applied to the ARRAY element in field '{path}'; please move it to \
             after ARRAY<>."
        )
    })
}

fn unsupported_column_collation(annotations: &r::ColumnAnnotations) -> Option<String> {
    annotations
        .collation_name
        .unsupported_name()
        .map(unsupported_collation)
}

fn fields_last_to_first<'a>(
    path: &'a str,
    ty: &'a Type,
    annotations: &'a r::ColumnAnnotations,
) -> impl Iterator<Item = (String, &'a Type, &'a r::ColumnAnnotations)> {
    annotations
        .child_list
        .iter()
        .enumerate()
        .rev()
        .filter_map(move |(index, child)| match ty {
            Type::Struct(fields) => {
                let field = fields.get(index)?;
                let name = field.name.as_deref().unwrap_or_default();
                Some((format!("{path}.{name}"), &field.ty, child))
            }
            Type::Array(element) => Some((path.to_string(), &**element, child)),
            _ => None,
        })
}

use super::collation::{
    unsupported_collate_specs, unsupported_collation, unsupported_spec_of_column,
};
use super::column_default::added_column_default;
use super::fields::declared_field_error;
use super::option_values::{OptionValueChecker, OptionsClause, check_options, rounding_mode_value};
use super::*;
use crate::bigquery::ddl_option::OptionTarget;

/// A `GENERATED ALWAYS` column that the query or the files of a new table would write.
pub(super) fn written_identity_column(table: &r::CreateTableBase) -> Result<()> {
    let is_always = |column: &&r::ColumnDefinition| {
        let mode = column
            .identity
            .as_ref()
            .map(|identity| identity.generated_mode);
        mode == Some(ast::GeneratedMode::Always)
    };
    let written = table.column_definition_list.iter().find(is_always);
    reject_if(written.map(|column| {
        let name = &column.name;
        format!("Cannot explicitly write to GENERATED ALWAYS identity column '{name}'")
    }))
}

/// The rules on the columns that a statement declares or alters, and on their fields.
pub(super) struct ColumnWalk<'w, 'c> {
    values: &'w mut OptionValueChecker<'c>,
    deferred: &'w DeferredErrors,
    target: OptionTarget,
}

impl<'w, 'c> ColumnWalk<'w, 'c> {
    pub(super) fn new(
        target: OptionTarget,
        values: &'w mut OptionValueChecker<'c>,
        deferred: &'w DeferredErrors,
    ) -> Self {
        ColumnWalk {
            values,
            deferred,
            target,
        }
    }

    pub(super) fn created_columns(
        &mut self,
        stmt: &r::Statement,
        base: &r::CreateTableBase,
    ) -> Result<()> {
        if self.target != OptionTarget::LoadDataColumn {
            collation::supported(&base.collation_name)?;
        }
        self.reject_hidden(&base.column_definition_list)?;
        let written = unsupported_collate_specs(stmt);
        for column in base.column_definition_list.iter().rev() {
            self.column(column)?;
            reject_if(
                unsupported_spec_of_column(&column.column.collation, &written)
                    .map(unsupported_collation),
            )?;
        }
        Ok(())
    }

    fn reject_hidden(&self, columns: &[r::ColumnDefinition]) -> Result<()> {
        let is_hidden = |column: &r::ColumnDefinition| self.deferred.is_hidden(column.column.id);
        if columns.iter().any(is_hidden) {
            return reject("HIDDEN columns are not supported");
        }
        Ok(())
    }

    pub(super) fn visible_columns(&mut self, columns: &[r::ColumnDefinition]) -> Result<()> {
        self.reject_hidden(columns)?;
        self.annotated_columns(columns)
    }

    pub(super) fn annotated_columns(&mut self, columns: &[r::ColumnDefinition]) -> Result<()> {
        columns
            .iter()
            .rev()
            .try_for_each(|column| self.column(column))
    }

    fn column(&mut self, column: &r::ColumnDefinition) -> Result<()> {
        let generated = self.deferred.generated_column(column.column.id);
        match &column.annotations {
            Some(annotations) => {
                self.annotated_field(&column.name, &column.ty, annotations, generated)
            }
            None => generated.map_or(Ok(()), Err),
        }
    }

    pub(super) fn altered_columns(&mut self, alter: &r::AlterObjectStmt) -> Result<()> {
        for action in &alter.alter_action_list {
            match action {
                r::AlterAction::AddColumn(add) => self.added_column(&add.column_definition)?,
                r::AlterAction::AlterColumnSetDataType(set) => {
                    if let Some(annotations) = &set.updated_annotations {
                        self.annotated_field(&set.column, &set.updated_type, annotations, None)?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn added_column(&mut self, column: &r::ColumnDefinition) -> Result<()> {
        self.reject_hidden(std::slice::from_ref(column))?;
        self.column(column)?;
        reject_if(declared_field_error(&column.name, &column.ty))?;
        if column
            .annotations
            .as_ref()
            .is_some_and(|annotations| annotations.not_null)
        {
            return reject(format!(
                "Cannot add required fields to an existing schema. (field: {})",
                column.name
            ));
        }
        reject_if(added_column_default(column))
    }

    fn annotated_field(
        &mut self,
        path: &str,
        ty: &Type,
        annotations: &r::ColumnAnnotations,
        generated: Option<Error>,
    ) -> Result<()> {
        reject_if(not_null_array(path, ty, annotations))?;
        reject_if(max_type_parameter(path, annotations))?;
        reject_if(array_element_options(path, ty, annotations))?;
        let asynchronous = self.field_options(path, &annotations.option_list)?;
        collation::supported(&annotations.collation_name)?;
        if let Some(error) = generated.or(asynchronous) {
            return Err(error);
        }
        for (path, ty, child) in fields_last_to_first(path, ty, annotations) {
            self.annotated_field(&path, ty, child, None)?;
        }
        Ok(())
    }

    fn field_options(
        &mut self,
        path: &str,
        options: &[r::ResolvedOption],
    ) -> Result<Option<Error>> {
        if options.is_empty() {
            return Ok(None);
        }
        let list = OptionsClause::of_field(self.target, path);
        let mut deferred = None;
        check_options(options, &list, |option| {
            let value = self.values.value(option, &list)?;
            if option.name.eq_ignore_case("rounding_mode")
                && let Some(value) = &value
            {
                rounding_mode_value(value, &option.name, &list)?;
            }
            if option.name.eq_ignore_case("asynchronous") {
                deferred = match value.as_deref() {
                    Some(r::Value::Null) => None,
                    Some(r::Value::Bool(true)) => Some(Error::bigquery_restriction(
                        None,
                        "asynchronous option is only supported for generated columns.",
                    )),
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

fn not_null_array(path: &str, ty: &Type, annotations: &r::ColumnAnnotations) -> Option<String> {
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
        .is_max()
        .then(|| format!("Field '{path}' has unsupported type parameter MAX"))
}

fn array_element_options(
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

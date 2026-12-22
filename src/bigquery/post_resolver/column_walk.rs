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
    target: OptionTarget,
}

impl<'w, 'c> ColumnWalk<'w, 'c> {
    pub(super) fn new(target: OptionTarget, values: &'w mut OptionValueChecker<'c>) -> Self {
        ColumnWalk { values, target }
    }

    pub(super) fn created_columns(
        &mut self,
        stmt: &r::Statement,
        base: &r::CreateTableBase,
    ) -> Result<()> {
        if self.target != OptionTarget::LoadDataColumn {
            collation::supported(&base.collation_name)?;
        }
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

    pub(super) fn annotated_columns(&mut self, columns: &[r::ColumnDefinition]) -> Result<()> {
        columns
            .iter()
            .rev()
            .try_for_each(|column| self.column(column))
    }

    fn column(&mut self, column: &r::ColumnDefinition) -> Result<()> {
        DeclaredField::of(column).map_or(Ok(()), |field| self.field(&field))
    }

    pub(super) fn altered_columns(&mut self, alter: &r::AlterObjectStmt) -> Result<()> {
        for action in &alter.alter_action_list {
            match action {
                r::AlterAction::AddColumn(add) => self.added_column(&add.column_definition)?,
                r::AlterAction::AlterColumnSetDataType(set) => {
                    if let Some(annotations) = &set.updated_annotations {
                        let (column, ty) = (&set.column, &set.updated_type);
                        self.field(&DeclaredField::new(column, ty, annotations))?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn added_column(&mut self, column: &r::ColumnDefinition) -> Result<()> {
        self.column(column)?;
        reject_if(declared_field_error(&column.name, &column.ty))?;
        if column
            .annotations
            .as_ref()
            .is_some_and(|annotations| annotations.not_null)
        {
            reject!(
                "Cannot add required fields to an existing schema. (field: {})",
                column.name
            );
        }
        reject_if(added_column_default(column))
    }

    fn field(&mut self, field: &DeclaredField<'_>) -> Result<()> {
        let (path, annotations) = (&*field.path, field.annotations);
        let is_array = matches!(field.ty, Type::Array(_));
        if is_array && annotations.not_null {
            reject!(
                "NOT NULL cannot be applied to ARRAY field '{path}'. NULL arrays are always \
                 stored as an empty array."
            );
        }
        if annotations.type_parameters.is_max() {
            reject!("Field '{path}' has unsupported type parameter MAX");
        }
        let mut children = annotations.child_list.iter();
        if is_array && children.any(|element| !element.option_list.is_empty()) {
            reject!(
                "OPTIONS cannot be applied to the ARRAY element in field '{path}'; please move it \
                 to after ARRAY<>."
            );
        }
        let asynchronous = self.field_options(path, &annotations.option_list)?;
        collation::supported(&annotations.collation_name)?;
        asynchronous.map_or(Ok(()), Err)?;
        let mut last_to_first = field.children().rev();
        last_to_first.try_for_each(|field| self.field(&field))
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
                    None => Some(Error::unsupported(
                        "a column's `asynchronous` option whose value the catalog did not evaluate",
                    )),
                    Some(r::Value::Bool(true)) => Some(invalid!(
                        "asynchronous option is only supported for generated columns."
                    )),
                    // `embedding_column` reads FALSE
                    _ => None,
                };
            }
            Ok(())
        })?;
        Ok(deferred)
    }
}

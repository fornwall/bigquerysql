use super::column_default::added_column_default;
use super::option_values::{OptionValueChecker, OptionsClause, check_options};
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

fn hidden_column(columns: &[r::ColumnDefinition]) -> Result<()> {
    if columns.iter().any(|column| column.is_hidden) {
        reject!("HIDDEN columns are not supported");
    }
    Ok(())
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

    pub(super) fn created_columns(&mut self, base: &r::CreateTableBase) -> Result<()> {
        hidden_column(&base.column_definition_list)?;
        for column in base.column_definition_list.iter().rev() {
            self.column(column)?;
            collation::of_column(&column.column)?;
        }
        Ok(())
    }

    pub(super) fn annotated_columns(&mut self, columns: &[r::ColumnDefinition]) -> Result<()> {
        hidden_column(columns)?;
        let mut last_to_first = columns.iter().rev();
        last_to_first.try_for_each(|column| self.column(column))
    }

    fn column(&mut self, column: &r::ColumnDefinition) -> Result<()> {
        self.field(&DeclaredField::of(column), column.generation_error)
    }

    pub(super) fn altered_columns(&mut self, alter: &r::AlterObjectStmt) -> Result<()> {
        for action in &alter.alter_action_list {
            match action {
                r::AlterAction::AddColumn(add) => self.added_column(&add.column_definition)?,
                r::AlterAction::AlterColumnSetDataType(set) => {
                    if let Some(annotations) = &set.updated_annotations {
                        let (column, ty) = (&set.column, &set.updated_type);
                        self.field(&DeclaredField::new(column, ty, annotations), None)?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn added_column(&mut self, column: &r::ColumnDefinition) -> Result<()> {
        hidden_column(std::slice::from_ref(column))?;
        self.column(column)?;
        fields::empty_struct(column)?;
        fields::illegal_field_name(column)?;
        if DeclaredField::of(column).annotations.not_null {
            reject!(
                "Cannot add required fields to an existing schema. (field: {})",
                column.name
            );
        }
        added_column_default(column)
    }

    /// `generation_error` is that of a column.
    fn field(
        &mut self,
        field: &DeclaredField<'_>,
        generation_error: Option<&'static str>,
    ) -> Result<()> {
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
        let is_asynchronous = self.field_options(path, &annotations.option_list)?;
        collation::supported(&annotations.collation_name)?;
        if is_asynchronous && generation_error.is_none() {
            reject!("asynchronous option is only supported for generated columns.");
        }
        reject_if(generation_error)?;
        let mut last_to_first = field.children().rev();
        last_to_first.try_for_each(|field| self.field(&field, None))
    }

    /// Checks the options of a field, and returns whether `asynchronous` is `TRUE` among them.
    fn field_options(&mut self, path: &str, options: &[r::ResolvedOption]) -> Result<bool> {
        let mut is_asynchronous = false;
        if options.is_empty() {
            return Ok(is_asynchronous);
        }
        let list = OptionsClause::of_field(self.target, path);
        check_options(options, &list, &mut |declared, option| {
            let value = self.values.valid_value(declared, option, &list)?;
            match (declared.name, value.as_deref()) {
                ("asynchronous", None) => Err(Error::unsupported(
                    "a column's `asynchronous` option whose value the catalog did not evaluate",
                )),
                // `embedding_column` checks FALSE.
                ("asynchronous", Some(value)) => {
                    is_asynchronous = *value == r::Value::Bool(true);
                    Ok(())
                }
                _ => Ok(()),
            }
        })?;
        Ok(is_asynchronous)
    }
}

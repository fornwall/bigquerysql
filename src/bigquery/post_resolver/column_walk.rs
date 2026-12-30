use super::column_default::added_column_default;
use super::embedding_column::{SEVERAL_EMBEDDINGS, generated_embedding};
use super::option_values::OptionsClause;
use super::*;

/// A `GENERATED ALWAYS` column that the query or the files of a new table would write.
pub(super) fn written_generated_column(table: &r::CreateTableBase) -> Result<()> {
    let written = table.column_definition_list.iter().find_map(|column| {
        let identity = column.identity.as_ref();
        let identity = identity.map(|identity| (identity.generated_mode, "identity"));
        let generated = column.generated.as_ref();
        let generated = generated.map(|generated| (generated.generated_mode, "generated"));
        let (mode, kind) = identity.or(generated)?;
        (mode == ast::GeneratedMode::Always).then_some((kind, &column.name))
    });
    reject_if(written.map(|(kind, name)| {
        format!("Cannot explicitly write to GENERATED ALWAYS {kind} column '{name}'")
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
    /// Whether a column of the new table that is checked already is a generated embedding column.
    has_embedding: bool,
}

impl<'w, 'c> ColumnWalk<'w, 'c> {
    pub(super) fn new(target: OptionTarget, values: &'w mut OptionValueChecker<'c>) -> Self {
        ColumnWalk {
            values,
            target,
            has_embedding: false,
        }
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
        self.field(&DeclaredField::of(column), Some(column))
    }

    pub(super) fn altered_columns(&mut self, alter: &r::AlterObjectStmt) -> Result<()> {
        let mut embeddings = 0;
        for action in &alter.alter_action_list {
            match action {
                r::AlterAction::AddColumn(add) => {
                    self.added_column(&add.column_definition)?;
                    embeddings += usize::from(std::mem::take(&mut self.has_embedding));
                }
                r::AlterAction::AlterColumn(altered) => {
                    if let r::ColumnChange::SetDataType { updated, .. } = &altered.change {
                        self.column(updated)?;
                    }
                }
                _ => {}
            }
        }
        if embeddings > 1 {
            reject!("{SEVERAL_EMBEDDINGS}");
        }
        Ok(())
    }

    fn added_column(&mut self, column: &r::ColumnDefinition) -> Result<()> {
        hidden_column(std::slice::from_ref(column))?;
        self.column(column)?;
        fields::illegal_field_name(column)?;
        if DeclaredField::of(column).annotations.not_null {
            reject!(
                "Cannot add required fields to an existing schema. (field: {})",
                column.name
            );
        }
        added_column_default(column)
    }

    /// Checks `field`, which is that of all of `column` if there is one.
    fn field(
        &mut self,
        field: &DeclaredField<'_>,
        column: Option<&r::ColumnDefinition>,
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
        let generation_error = column.and_then(|column| column.generation_error);
        let generated = column.and_then(|column| column.generated.as_ref());
        if is_asynchronous && generation_error.is_none() && generated.is_none() {
            reject!("asynchronous option is only supported for generated columns.");
        }
        if generated.is_some() && self.has_embedding {
            reject!("{SEVERAL_EMBEDDINGS}");
        }
        reject_if(generation_error)?;
        if let Some(generated) = generated {
            generated_embedding(generated, is_asynchronous)?;
            self.has_embedding = true;
        }
        if field.ty.struct_fields().is_some_and(<[_]>::is_empty) {
            reject!("Cannot store struct '{path}' with no fields");
        }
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
        self.values
            .check_options(options, &list, &mut |name, value| {
                match (name, value.as_deref()) {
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

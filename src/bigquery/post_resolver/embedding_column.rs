use super::option_values::{OptionValueChecker, OptionsClause};
use super::*;
use crate::types::StructField;

/// BigQuery takes a field with `asynchronous = FALSE` as a generated embedding column. An earlier
/// rule on the option reports TRUE and a value that fails to evaluate.
fn is_embedding(field: &DeclaredField<'_>, values: &mut OptionValueChecker<'_>) -> Result<bool> {
    let Some(option) = named_option(&field.annotations.option_list, "asynchronous") else {
        return Ok(false);
    };
    let list = OptionsClause::of_field(OptionTarget::Column, &field.path);
    Ok(values.value(option, &list)?.as_deref() == Some(&r::Value::Bool(false)))
}

/// Rejects a generated embedding column, for `field` is `column` or in it, and no expression
/// generates it.
pub(super) fn embedding_column(
    column: &r::ColumnDefinition,
    field: &DeclaredField<'_>,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    if is_embedding(field, values)? {
        return reject_value(embedding_column_error(column, field));
    }
    Ok(())
}

fn embedding_column_error(column: &r::ColumnDefinition, field: &DeclaredField<'_>) -> String {
    let name = field.name;
    if *field.path != *name {
        return format!(
            "Only columns (top level fields) can be generated columns, a sub field in a RECORD \
             cannot be a generated column. Field {name} is a sub-field"
        );
    }
    if column.default_value.is_some() {
        return format!("Field {name} cannot be a generated column and have a default value.");
    }
    let is_not = |field: &StructField, name: &str, ty: Type| {
        field.name.as_deref() != Some(name) || field.ty != ty
    };
    let subfields = match field.ty {
        Type::Struct(fields) => &fields[..],
        Type::Array(element) => match &**element {
            Type::Struct(fields) => &fields[..],
            _ => &[],
        },
        _ => &[],
    };
    match subfields {
        [] => format!(
            "Field {name} is specified as a generated embedding column, but only RECORD type is \
             allowed."
        ),
        [result, _] if is_not(result, "result", Type::Array(Type::Float64.into())) => {
            "The first subfield of a generated embedding column must be a repeated FLOAT and named \
             'result'."
                .into()
        }
        [_, status] if is_not(status, "status", Type::String) => {
            "The second subfield of a generated embedding column must be a STRING and named \
             'status'."
                .into()
        }
        [_, _] => {
            "Generated mode must be set to GENERATED_ALWAYS for generated embedding columns.".into()
        }
        _ => format!(
            "Field {name} is specified as a generated embedding column, but it must have exactly \
             two subfields."
        ),
    }
}

/// The rules on the generated embedding columns that an `ALTER TABLE` adds.
pub(super) fn added_embedding_columns(
    stmt: &r::Statement,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    let S::AlterObject(alter) = stmt else {
        return Ok(());
    };
    let added = || {
        let actions = alter.alter_action_list.iter();
        actions.filter_map(|action| match action {
            r::AlterAction::AddColumn(add) => Some(&add.column_definition),
            _ => None,
        })
    };
    let mut names = Vec::new();
    for field in added().filter_map(DeclaredField::of) {
        if is_embedding(&field, values)? {
            names.push(format!("`{}`", field.name));
        }
    }
    if names.len() > 1 {
        let table = alter.name_path.join(".");
        return reject_value(format!(
            "Table `{}` cannot add generated column {} because only one generated column is allowed \
             per table.",
            table.rsplit('.').next().unwrap_or_default(),
            names.join(", ")
        ));
    }
    for column in added() {
        for field in declared_fields(column) {
            embedding_column(column, &field, values)?;
        }
    }
    Ok(())
}

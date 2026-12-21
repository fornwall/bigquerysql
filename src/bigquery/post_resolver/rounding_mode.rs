use super::option_values::{OptionValueChecker, OptionsClause};
use super::*;
use crate::bigquery::ddl_option::OptionTarget;
use crate::bigquery::table_schema::schema_type_name;

/// Rejects the first column or field, in declaration order and each parent before its fields,
/// that sets `rounding_mode` to anything but `NULL` on a type other than NUMERIC or BIGNUMERIC;
/// an array answers for its element type. BigQuery answers the same schema on a table a query
/// or `LOAD DATA` creates with an internal error, in a dry run and on execution alike.
pub(super) fn rounding_mode_outside_numeric(
    stmt: &r::Statement,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    let Some(table) = created_table(stmt) else {
        return Ok(());
    };
    let target = match stmt {
        r::Statement::LoadData(_) => OptionTarget::LoadDataColumn,
        _ => OptionTarget::Column,
    };
    for column in &table.column_definition_list {
        let Some(annotations) = &column.annotations else {
            continue;
        };
        let Some(field) = first_rounded_field(
            target,
            &column.name,
            &column.name,
            &column.ty,
            annotations,
            values,
        )?
        else {
            continue;
        };
        return if matches!(stmt, r::Statement::CreateTable(_)) {
            reject(format!(
                "Field {} with type {} has rounding_mode, but rounding_mode is only allowed for \
                 types NUMERIC or BIGNUMERIC",
                field.name,
                schema_type_name(field.ty)
            ))
        } else {
            Err(Error::unsupported(
                "rounding_mode on a column whose type is not NUMERIC or BIGNUMERIC in a table a \
                 query or LOAD DATA creates, which BigQuery answers with an internal error",
            ))
        };
    }
    Ok(())
}

struct RoundedField<'a> {
    name: &'a str,
    ty: &'a Type,
}

fn first_rounded_field<'a>(
    target: OptionTarget,
    path: &str,
    name: &'a str,
    ty: &'a Type,
    annotations: &'a r::ColumnAnnotations,
    values: &mut OptionValueChecker<'_>,
) -> Result<Option<RoundedField<'a>>> {
    let mut element = ty;
    while let Type::Array(inner) = element {
        element = inner;
    }
    if !matches!(element, Type::Numeric | Type::BigNumeric)
        && sets_rounding_mode(target, path, &annotations.option_list, values)?
    {
        return Ok(Some(RoundedField { name, ty: element }));
    }
    for (index, child) in annotations.child_list.iter().enumerate() {
        let found = match ty {
            Type::Struct(fields) => {
                let Some(field) = fields.get(index) else {
                    continue;
                };
                let field_name = field.name.as_deref().unwrap_or_default();
                let field_path = format!("{path}.{field_name}");
                first_rounded_field(target, &field_path, field_name, &field.ty, child, values)?
            }
            Type::Array(element) => {
                first_rounded_field(target, path, name, element, child, values)?
            }
            _ => None,
        };
        if found.is_some() {
            return Ok(found);
        }
    }
    Ok(None)
}

fn sets_rounding_mode(
    target: OptionTarget,
    path: &str,
    options: &[r::ResolvedOption],
    values: &mut OptionValueChecker<'_>,
) -> Result<bool> {
    let Some(option) = named_option(options, "rounding_mode") else {
        return Ok(false);
    };
    let value = values.value(option, &OptionsClause::of_field(target, path))?;
    Ok(!matches!(value.as_deref(), Some(r::Value::Null)))
}

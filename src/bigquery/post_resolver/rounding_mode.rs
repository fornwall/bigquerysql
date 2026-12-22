use super::option_values::{OptionValueChecker, OptionsClause};
use super::*;
use crate::bigquery::ddl_option::OptionTarget;
use crate::bigquery::table_schema::schema_type_name;

/// Rejects the first column or field, in declaration order and each parent before its fields,
/// that sets `rounding_mode` to anything but `NULL` on a type other than NUMERIC or BIGNUMERIC;
/// for an array its element type counts. BigQuery answers the same schema on a table a query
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
    for field in table
        .column_definition_list
        .iter()
        .flat_map(declared_fields)
    {
        let mut element = field.ty;
        while let Type::Array(inner) = element {
            element = inner;
        }
        if matches!(element, Type::Numeric | Type::BigNumeric) {
            continue;
        }
        let Some(option) = named_option(&field.annotations.option_list, "rounding_mode") else {
            continue;
        };
        let value = values.value(option, &OptionsClause::of_field(target, &field.path))?;
        if matches!(value.as_deref(), Some(r::Value::Null)) {
            continue;
        }
        if !matches!(stmt, r::Statement::CreateTable(_)) {
            return Err(Error::unsupported(
                "rounding_mode on a column whose type is not NUMERIC or BIGNUMERIC in a table a \
                 query or LOAD DATA creates, which BigQuery answers with an internal error",
            ));
        }
        return reject_value(format!(
            "Field {} with type {} has rounding_mode, but rounding_mode is only allowed for \
             types NUMERIC or BIGNUMERIC",
            field.name,
            schema_type_name(element)
        ));
    }
    Ok(())
}

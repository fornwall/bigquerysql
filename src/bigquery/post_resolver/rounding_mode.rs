use super::option_values::OptionsClause;
use super::*;
use crate::bigquery::table_schema::schema_type_name;

/// Rejects a `rounding_mode` on another type than NUMERIC, BIGNUMERIC or an array of them. For a
/// table from a query or `LOAD DATA` BigQuery answers with an internal error.
pub(super) fn rounding_mode_outside_numeric(
    created: Created<'_>,
    field: &DeclaredField<'_>,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    let element = field.ty.array_element().unwrap_or(field.ty);
    if matches!(element, Type::Numeric | Type::BigNumeric) {
        return Ok(());
    }
    let Some(option) = named_option(&field.annotations.option_list, "rounding_mode") else {
        return Ok(());
    };
    let (_, target) = created.option_targets();
    let value = values.value(option, &OptionsClause::of_field(target, &field.path))?;
    if matches!(value.as_deref(), Some(r::Value::Null)) {
        return Ok(());
    }
    if created.writes_rows() {
        return Err(Error::unsupported(
            "rounding_mode on a column whose type is not NUMERIC or BIGNUMERIC in a table a query \
             or LOAD DATA creates, which BigQuery answers with an internal error",
        ));
    }
    reject_value(format!(
        "Field {} with type {} has rounding_mode, but rounding_mode is only allowed for types \
         NUMERIC or BIGNUMERIC",
        field.name,
        schema_type_name(element)
    ))
}

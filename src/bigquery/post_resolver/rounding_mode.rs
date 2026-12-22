use super::option_values::{OptionValueChecker, OptionsClause};
use super::*;
use crate::bigquery::table_schema::schema_type_name;

/// Rejects a `rounding_mode` other than `NULL` on a type that is not NUMERIC or BIGNUMERIC, nor an
/// array of it. BigQuery answers the same schema on a table a query or `LOAD DATA` creates with an
/// internal error, in a dry run and on execution alike.
pub(super) fn rounding_mode_outside_numeric(
    created: Created<'_>,
    field: &DeclaredField<'_>,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    let element = match field.ty {
        Type::Array(element) => element,
        ty => ty,
    };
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
    if !matches!(created.stmt, S::CreateTable(_)) {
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

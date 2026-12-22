//! The `CREATE EXTERNAL TABLE` rules beyond the checks every option list and created column
//! gets: its collation, the `format` and `uris` it needs, and the schema its format allows.
//!
//! BigQuery validates the source URIs between the column checks and the schema rules here;
//! that validation is not modeled, so a statement with a bad URI and a rejected schema reports
//! the schema.

use super::option_values::{OptionValueChecker, check_options};
use super::*;
use crate::bigquery::ddl_option::OptionTarget;
use crate::bigquery::field_name::reserved_column_name_error;
use crate::bigquery::file_options::file_format;
use crate::bigquery::option_setting::invalid_option_value;

/// The formats whose files carry their own schema, so a table in them declares no columns.
const SELF_DESCRIBING_FORMATS: [&str; 3] = ["DATASTORE_BACKUP", "DELTA_LAKE", "ICEBERG"];

/// An external table takes no `DEFAULT COLLATE`; BigQuery reports it before any option value.
pub(super) fn default_collation(create: &r::CreateExternalTableStmt) -> Result<()> {
    if create.base.collation_name.is_specified() {
        return reject("DEFAULT COLLATE is unsupported on external tables.");
    }
    Ok(())
}

/// The options whose value [`option_value`] checks.
fn is_checked_option(option: &str) -> bool {
    ["format", "null_markers", "projection_fields", "uris"]
        .into_iter()
        .any(|name| name.eq_ignore_case(option))
}

/// A `format` value that names no format, or a `NULL` element in a list of strings, checked
/// as BigQuery sets each option in order. `decimal_target_types`, the other list of
/// strings, takes a `NULL` element.
fn option_value(written_name: &str, value: &r::Value) -> Result<()> {
    if written_name.eq_ignore_case("format")
        && let r::Value::String(written) = value
        && file_format(written).is_none()
    {
        return reject(invalid_option_value(
            written,
            written_name,
            OptionTarget::ExternalTable.list_name(),
        ));
    }
    if let r::Value::Array(elements) = value
        && elements
            .iter()
            .any(|element| matches!(element, r::Value::Null))
    {
        return reject(format!(
            "NULL elements are not allowed; failed to set '{written_name}' in external table \
             OPTIONS"
        ));
    }
    Ok(())
}

pub(super) fn option_values(
    create: &r::CreateExternalTableStmt,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    let list = OptionTarget::ExternalTable.into();
    check_options(&create.base.option_list, &list, |option| {
        if is_checked_option(&option.name)
            && let Some(value) = values.value(option, &list)?
        {
            option_value(&option.name, &value)?;
        }
        Ok(())
    })
}

/// `uris`, then `format`, unset after every option value checked: missing, `NULL` or, for
/// `uris`, empty. An object table, which sets `object_metadata`, needs no format.
pub(super) fn required_options(
    create: &r::CreateExternalTableStmt,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    let options = &create.base.option_list;
    if is_unset(options, "uris", values)? {
        return reject("required option uris missing");
    }
    if is_unset(options, "object_metadata", values)? && is_unset(options, "format", values)? {
        return reject("required option format missing");
    }
    Ok(())
}

fn is_unset(
    options: &[r::ResolvedOption],
    name: &str,
    values: &mut OptionValueChecker<'_>,
) -> Result<bool> {
    let Some(option) = named_option(options, name) else {
        return Ok(true);
    };
    let value = values.value(option, &OptionTarget::ExternalTable.into())?;
    Ok(value.as_deref().is_some_and(|value| {
        matches!(value, r::Value::Null)
            || matches!(value, r::Value::Array(elements) if elements.is_empty())
    }))
}

/// Declared columns where the format reads its own schema, then the names of the columns, the
/// first identity column or collated field, a reserved name and a default value.
pub(super) fn declared_schema(
    create: &r::CreateExternalTableStmt,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    let columns = &create.base.column_definition_list;
    if !columns.is_empty()
        && let Some(option) = named_option(&create.base.option_list, "format")
        && let Some(value) = values.value(option, &OptionTarget::ExternalTable.into())?
        && let r::Value::String(written) = &*value
        && let Some(format) = file_format(written)
        && SELF_DESCRIBING_FORMATS.contains(&format)
    {
        return reject(format!(
            "Specifying a schema is disallowed for STORAGE_FORMAT_{format}"
        ));
    }
    fields::ddl_field_names(columns)?;
    fields::declared_field_repeated_in_another_case(columns)?;
    for column in columns {
        if column.identity.is_some() {
            return reject(format!(
                "Field {} is specified as an identity column, but identity columns are not \
                 enabled.",
                column.name
            ));
        }
        if let Some(annotations) = &column.annotations
            && let Some(field) = first_collated_field(&column.name, &column.ty, annotations)
        {
            return reject(format!(
                "Field {field} has collation, but it is not allowed to be specified."
            ));
        }
    }
    for column in columns {
        reserved_column_name_error(&column.name, &column.ty).map_or(Ok(()), reject_value)?;
    }
    let default = columns.iter().find(|column| column.default_value.is_some());
    reject_if(default.map(|column| {
        format!(
            "Field {} has default value expression, but it is not allowed in external table.",
            column.name
        )
    }))
}

/// The name of the first field, depth first, that writes a collation; an array element
/// reports its array's name.
fn first_collated_field<'a>(
    name: &'a str,
    ty: &'a Type,
    annotations: &'a r::ColumnAnnotations,
) -> Option<&'a str> {
    if annotations.collation_name.is_specified() {
        return Some(name);
    }
    annotations
        .child_list
        .iter()
        .enumerate()
        .find_map(|(index, child)| match ty {
            Type::Struct(fields) => {
                let field = fields.get(index)?;
                first_collated_field(field.name.as_deref().unwrap_or_default(), &field.ty, child)
            }
            Type::Array(element) => first_collated_field(name, element, child),
            _ => None,
        })
}

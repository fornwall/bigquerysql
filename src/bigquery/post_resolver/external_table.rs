//! The `CREATE EXTERNAL TABLE` rules beyond the checks every option list and created column
//! gets: its collation, its file options, and the schema its format allows.
//!
//! BigQuery validates the source URIs between the column checks and the schema rules here;
//! that validation is not modeled, so a statement with a bad URI and a rejected schema reports
//! the schema.

use super::option_values::{OptionValueChecker, check_options};
use super::*;
use crate::bigquery::ddl_option::OptionTarget;
use crate::bigquery::field_name::reserved_column_name_error;
use crate::bigquery::file_options::{FileOptions, OBJECT_TABLE_FORMAT};
use std::borrow::Cow;

/// The formats whose files carry their own schema, so a table in them declares no columns.
const SELF_DESCRIBING_FORMATS: [&str; 3] = ["DATASTORE_BACKUP", "DELTA_LAKE", "ICEBERG"];

/// The clauses an external table does not take, which BigQuery reports before any option value.
pub(super) fn unsupported_clause(create: &r::CreateExternalTableStmt) -> Result<()> {
    if create.base.primary_key.is_some() {
        return reject("PRIMARY KEY is unsupported for external tables.");
    }
    if create.base.collation_name.is_specified() {
        return reject("DEFAULT COLLATE is unsupported on external tables.");
    }
    Ok(())
}

/// The values of the options, then their rules against each other and the statement's clauses.
pub(super) fn options(
    create: &r::CreateExternalTableStmt,
    values: &mut OptionValueChecker<'_>,
    time_zones: Option<&dyn crate::TimeZoneOffsets>,
) -> Result<FileOptions> {
    let mut files = FileOptions::new(OptionTarget::ExternalTable);
    let list = OptionTarget::ExternalTable.into();
    check_options(&create.base.option_list, &list, |option| {
        let value = values.value(option, &list)?.map(Cow::into_owned);
        files.push(&option.name, value, None)
    })?;
    files.check(
        !create.base.column_definition_list.is_empty(),
        create.with_partition_columns.is_some(),
        time_zones,
    )?;
    Ok(files)
}

/// Declared columns where the format reads its own schema, then the names of the columns, the
/// first identity column or collated field, a reserved name and a default value.
pub(super) fn declared_schema(
    create: &r::CreateExternalTableStmt,
    files: &FileOptions,
) -> Result<()> {
    let columns = &create.base.column_definition_list;
    let format = match files.format() {
        Some(OBJECT_TABLE_FORMAT) => Some("OBJECT"),
        format => format.filter(|format| SELF_DESCRIBING_FORMATS.contains(format)),
    };
    if !columns.is_empty()
        && let Some(format) = format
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
        let mut fields = declared_fields(column);
        let collated = fields.find(|field| field.annotations.collation_name.is_specified());
        reject_if(collated.map(|DeclaredField { name, .. }| {
            format!("Field {name} has collation, but it is not allowed to be specified.")
        }))?;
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

//! The `CREATE EXTERNAL TABLE` rules beyond the checks every option list and created column
//! gets: its collation, its file options, and the schema its format allows.

use super::option_values::{OptionValueChecker, check_options};
use super::*;
use crate::bigquery::ddl_option::OptionTarget;
use crate::bigquery::field_name::reserved_column_name_error;
use crate::bigquery::file_options::{FileOptions, OBJECT_TABLE_FORMAT};
use crate::bigquery::file_uri::external_table_error;
use std::borrow::Cow;

/// The formats whose files carry their own schema, so a table in them declares no columns.
const SELF_DESCRIBING_FORMATS: [&str; 3] = ["DATASTORE_BACKUP", "DELTA_LAKE", "ICEBERG"];

/// The clauses an external table does not take, which BigQuery reports before any option value.
pub(super) fn unsupported_clause(create: &r::CreateExternalTableStmt) -> Result<()> {
    if create.base.primary_key.is_some() {
        reject!("PRIMARY KEY is unsupported for external tables.");
    }
    if create.base.collation_name.is_specified() {
        reject!("DEFAULT COLLATE is unsupported on external tables.");
    }
    Ok(())
}

/// The values of the options, then their rules against each other and the statement's clauses.
pub(super) fn options(
    create: &r::CreateExternalTableStmt,
    values: &mut OptionValueChecker<'_>,
    context: &Context<'_>,
) -> Result<FileOptions> {
    let mut files = FileOptions::new(OptionTarget::ExternalTable);
    let list = OptionTarget::ExternalTable.into();
    check_options(&create.base.option_list, &list, &mut |declared, option| {
        let value = values.valid_value(declared, option, &list)?;
        files.push(declared.name, value.map(Cow::into_owned));
        Ok(())
    })?;
    files.check(
        !create.base.column_definition_list.is_empty(),
        create.with_partition_columns.is_some(),
        context.options.time_zone_offsets.as_deref(),
        context.catalog,
    )?;
    Ok(files)
}

/// The files, which BigQuery reads once the annotations of the columns are valid.
pub(super) fn source_uris(create: &r::CreateExternalTableStmt, files: &FileOptions) -> Result<()> {
    let format = files.format().unwrap_or_default();
    let has_connection = create.base.connection.is_some();
    reject_if(external_table_error(&files.uris(), format, has_connection))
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
        reject!("Specifying a schema is disallowed for STORAGE_FORMAT_{format}");
    }
    fields::ddl_field_names(columns)?;
    fields::declared_field_repeated_in_another_case(columns)?;
    for column in columns {
        if column.identity.is_some() {
            reject!(
                "Field {} is specified as an identity column, but identity columns are not \
                 enabled.",
                column.name
            );
        }
        let mut fields = declared_fields(column);
        let collated = fields.find(|field| field.annotations.collation_name.is_specified());
        reject_if(collated.map(|DeclaredField { name, .. }| {
            format!("Field {name} has collation, but it is not allowed to be specified.")
        }))?;
    }
    for column in columns {
        reject_value_if(reserved_column_name_error(&column.name, &column.ty))?;
    }
    let default = columns.iter().find(|column| column.default_value.is_some());
    reject_if(default.map(|column| {
        format!(
            "Field {} has default value expression, but it is not allowed in external table.",
            column.name
        )
    }))
}

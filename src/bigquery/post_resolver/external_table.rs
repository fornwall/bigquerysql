//! The rules of `CREATE EXTERNAL TABLE`: its collation, its options, and the schema of its format.

use super::*;
use crate::bigquery::field_name::reserved_column_name_error;
use crate::bigquery::file_options::{FileOptions, OBJECT_TABLE_FORMAT};
use crate::bigquery::file_uri::external_table_error;
/// The formats whose files carry their own schema, so a table in them declares no columns.
const SELF_DESCRIBING_FORMATS: [&str; 3] = ["DATASTORE_BACKUP", "DELTA_LAKE", "ICEBERG"];

/// The clauses an external table does not take, which BigQuery reports before any option value.
pub(super) fn unsupported_clause(create: &r::CreateExternalTableStmt) -> Result<()> {
    if create.base.primary_key.is_some() {
        reject!("PRIMARY KEY is unsupported for external tables.");
    }
    if create.base.collation_name.is_some() {
        reject!("DEFAULT COLLATE is unsupported on external tables.");
    }
    Ok(())
}

/// The values of the options, then their rules against each other and the statement's clauses.
pub(super) fn options<'a>(
    create: &'a r::CreateExternalTableStmt,
    values: &mut OptionValueChecker<'_>,
    context: &Context<'_>,
) -> Result<FileOptions<'a>> {
    let target = OptionTarget::ExternalTable;
    let files = FileOptions {
        options: values.check_options(&create.base.option_list, &target.into())?,
        is_loaded: false,
    };
    files.check(
        !create.base.column_definition_list.is_empty(),
        create.with_partition_columns.is_some(),
        context.options.time_zone_offsets.as_deref(),
        context.catalog,
    )?;
    Ok(files)
}

/// The files, which BigQuery reads once the annotations and names of the columns are valid.
pub(super) fn source_uris(
    create: &r::CreateExternalTableStmt,
    files: &FileOptions<'_>,
) -> Result<()> {
    let format = files.format().unwrap_or_default();
    let has_connection = create.base.connection.is_some();
    external_table_error(&files.uris(), format, has_connection).map_or(Ok(()), Err)
}

/// Refuses a schema where the format has its own, and columns that an external table cannot have.
pub(super) fn declared_schema(
    create: &r::CreateExternalTableStmt,
    files: &FileOptions<'_>,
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
        let collated = fields.find(|field| field.annotations.collation_name.is_some());
        reject_if(collated.map(|DeclaredField { name, .. }| {
            format!("Field {name} has collation, but it is not allowed to be specified.")
        }))?;
    }
    for column in columns {
        reject_value_if(reserved_column_name_error(&column.name, &column.ty))?;
    }
    for column in columns {
        for field in declared_fields(column) {
            let clause = if field.annotations.type_parameters.is_specified() {
                "type parameters"
            } else if column.default_value.is_some() {
                "default value expression"
            } else {
                continue;
            };
            let name = field.name;
            reject!("Field {name} has {clause}, but it is not allowed in external table.");
        }
    }
    Ok(())
}

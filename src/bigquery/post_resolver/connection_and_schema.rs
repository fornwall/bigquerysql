//! The rules of the statements about connections, external schemas and `UNDROP SCHEMA`.

use super::option_values::constant_options;
use super::*;
use crate::bigquery::dataset_name::connection_name_error;
use crate::bigquery::ddl_option::OptionTarget;
use crate::bigquery::time_travel::{
    UnsupportedSnapshotExpression, unsupported_snapshot_expression, unsupported_snapshot_function,
};

pub(super) fn created_connection(create: &r::CreateConnectionStmt) -> Result<()> {
    if create.create_mode == r::CreateMode::CreateOrReplace {
        return reject("CREATE OR REPLACE CONNECTION is not supported");
    }
    constant_options(&create.option_list, OptionTarget::Connection)?;
    connection_name(&create.name_path)?;
    if !has_option(&create.option_list, "connection_type") {
        return reject("CREATE CONNECTION must specify a type");
    }
    Ok(())
}

pub(super) fn connection_name(name_path: &[String]) -> Result<()> {
    reject_if(connection_name_error(name_path))
}

pub(super) fn created_external_schema(create: &r::CreateExternalSchemaStmt) -> Result<()> {
    if create.is_temp {
        return reject("CREATE TEMP EXTERNAL SCHEMA is unsupported");
    }
    constant_options(&create.option_list, OptionTarget::ExternalSchema)?;
    if !has_option(&create.option_list, "external_source") {
        return reject("CREATE EXTERNAL SCHEMA requires the option: external_source");
    }
    Ok(())
}

pub(super) fn undropped_schema(undrop: &r::UndropStmt) -> Result<()> {
    constant_options(&undrop.option_list, OptionTarget::UndropSchema)?;
    let expression = undrop.for_system_time_expr.as_ref();
    match expression.and_then(unsupported_snapshot_expression) {
        Some(UnsupportedSnapshotExpression::Rejected(message)) => reject(message),
        Some(UnsupportedSnapshotExpression::UnknownFunction(name)) => {
            Err(unsupported_snapshot_function(&name))
        }
        None => Ok(()),
    }
}

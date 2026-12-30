//! The rules of the statements about connections, external schemas and `UNDROP SCHEMA`.

use super::option_values::{OptionValueChecker, plain_options};
use super::*;
use crate::bigquery::ddl_option::OptionTarget;
use crate::bigquery::time_travel::check_snapshot_expression;

pub(super) fn created_connection(
    create: &r::CreateConnectionStmt,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    if create.create_mode == r::CreateMode::CreateOrReplace {
        reject!("CREATE OR REPLACE CONNECTION is not supported");
    }
    plain_options(&create.option_list, OptionTarget::Connection, values)?;
    connection_name(&create.name_path)?;
    if !has_option(&create.option_list, "connection_type") {
        reject!("CREATE CONNECTION must specify a type");
    }
    Ok(())
}

pub(super) fn connection_name(name_path: &[String]) -> Result<()> {
    let name = name_path.join(".");
    if !name.contains('.') {
        reject!(
            "connection name \"{name}\" cannot be resolved: cannot determine project name or \
             location."
        );
    }
    Ok(())
}

pub(super) fn created_external_schema(
    create: &r::CreateExternalSchemaStmt,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    if create.is_temp {
        reject!("CREATE TEMP EXTERNAL SCHEMA is unsupported");
    }
    plain_options(&create.option_list, OptionTarget::ExternalSchema, values)?;
    if !has_option(&create.option_list, "external_source") {
        reject!("CREATE EXTERNAL SCHEMA requires the option: external_source");
    }
    Ok(())
}

pub(super) fn undropped_schema(
    undrop: &r::UndropStmt,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    plain_options(&undrop.option_list, OptionTarget::UndropSchema, values)?;
    let expression = undrop.for_system_time_expr.as_ref();
    expression.map_or(Ok(()), |expression| {
        check_snapshot_expression(expression, str::to_owned)
    })
}

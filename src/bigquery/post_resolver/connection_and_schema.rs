//! The rules of the statements about connections and what is granted to them, external schemas and
//! `UNDROP SCHEMA`.

use super::*;
use crate::ascii::AsciiCase as _;
use crate::bigquery::time_travel::check_snapshot_expression;

pub(super) fn created_connection(
    create: &r::CreateConnectionStmt,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    if create.create_mode == r::CreateMode::CreateOrReplace {
        reject!("CREATE OR REPLACE CONNECTION is not supported");
    }
    let options = values.check_options(&create.option_list, &OptionTarget::Connection.into())?;
    connection_name(&create.name_path)?;
    if !has_option(&create.option_list, "connection_type") {
        reject!("CREATE CONNECTION must specify a type");
    }
    let connection_type = options.string("connection_type").unwrap_or_default();
    if !connection_type.eq_ignore_case("CLOUD_RESOURCE") {
        reject!("Unsupported connection type: {connection_type}");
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
    values.check_plain_options(&create.option_list, OptionTarget::ExternalSchema)?;
    if !has_option(&create.option_list, "external_source") {
        reject!("CREATE EXTERNAL SCHEMA requires the option: external_source");
    }
    Ok(())
}

pub(super) fn undropped_schema(
    undrop: &r::UndropStmt,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    values.check_plain_options(&undrop.option_list, OptionTarget::UndropSchema)?;
    let expression = undrop.for_system_time_expr.as_ref();
    expression.map_or(Ok(()), |expression| {
        check_snapshot_expression(expression, str::to_owned)
    })
}

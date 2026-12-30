//! The rules of the statements about connections and what is granted to them, external schemas and
//! `UNDROP SCHEMA`.

use super::*;
use crate::bigquery::time_travel::check_snapshot_expression;

pub(super) fn created_connection(
    create: &r::CreateConnectionStmt,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    if create.create_mode == r::CreateMode::CreateOrReplace {
        reject!("CREATE OR REPLACE CONNECTION is not supported");
    }
    values.check_plain_options(&create.option_list, OptionTarget::Connection)?;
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

/// A `connection:` among the principals names a connection, which can only have a role on a project.
pub(super) fn granted_to_connection(grant: &r::GrantOrRevokeStmt) -> Result<()> {
    let is_project = grant.object_type_list[0].eq_ignore_case("PROJECT");
    for grantee in &grant.grantee_expr_list {
        let Some(r::Value::String(principal)) = grantee.as_literal() else {
            continue;
        };
        let Some(path) = principal.strip_prefix("connection:") else {
            continue;
        };
        if !is_project {
            reject!("GRANT/REVOKE on connections is only supported for PROJECT object type.");
        }
        if !matches!(path.split('.').count(), 2 | 3) {
            reject!(
                "Invalid connection path {path}. Expected format: \
                 [PROJECT_ID.]LOCATION_ID.CONNECTION_ID"
            );
        }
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

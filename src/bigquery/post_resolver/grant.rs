use super::*;
use crate::ascii::AsciiCase as _;
use crate::system_variable::canonical_location;

/// The rules of `GRANT` and `REVOKE`.
pub(super) fn granted(grant: &r::GrantOrRevokeStmt) -> Result<()> {
    let is_on = |object: &str| grant.object_type_list[0].eq_ignore_case(object);
    granted_to_connection(grant, is_on("PROJECT"))?;
    if is_on("DATA_POLICY") {
        return data_policy_name(&grant.name_path.join("."));
    }
    let mut privileges = grant.privilege_list.iter();
    if privileges.any(|privilege| privilege.action_type == "FINE_GRAINED_READ") {
        reject!("Fine-grained ACLs are only supported for data policy statements.");
    }
    Ok(())
}

/// A `connection:` among the principals names a connection, which can only have a role on a project.
fn granted_to_connection(grant: &r::GrantOrRevokeStmt, is_project: bool) -> Result<()> {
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

/// The name of a data policy ends in `region-<location>.<data_policy_id>`.
fn data_policy_name(name: &str) -> Result<()> {
    let Some(location) = name.rsplit('.').nth(1) else {
        reject!(
            "data policy name \"{name}\" cannot be resolved: cannot parse location id and data \
             policy id."
        );
    };
    match location.strip_prefix("region-") {
        None => reject!("Unqualified region name: {location}"),
        Some(region) if canonical_location(region).is_none() => {
            reject!("Unrecognized region: {region}")
        }
        Some(_) => Ok(()),
    }
}

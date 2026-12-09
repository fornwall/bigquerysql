use super::*;
use crate::product::namespace::{
    CREATE_OR_REPLACE_CONNECTION_IS_NOT_SUPPORTED, EXTERNAL_SCHEMA_REJECTS_TEMP, Namespace,
    connection_name_rejection,
};

pub(super) fn namespace_of(stmt: &r::Statement) -> Option<(Namespace, &[r::ResolvedOption])> {
    match stmt {
        r::Statement::CreateConnection(create) => {
            Some((Namespace::CreateConnection, &create.option_list))
        }
        r::Statement::CreateExternalSchema(create) => {
            Some((Namespace::CreateExternalSchema, &create.option_list))
        }
        r::Statement::Undrop(undrop) => Some((Namespace::UndropSchema, &undrop.option_list)),
        _ => None,
    }
}

fn connection_name_path(stmt: &r::Statement) -> Option<&[String]> {
    match stmt {
        r::Statement::CreateConnection(create) => Some(&create.name_path),
        r::Statement::AlterObject(alter) if alter.object == r::AlterObject::Connection => {
            Some(&alter.name_path)
        }
        r::Statement::Drop(drop) if drop.object_type == "CONNECTION" => Some(&drop.name_path),
        _ => None,
    }
}

pub(super) fn rejected_statement(stmt: &r::Statement) -> Result<()> {
    match stmt {
        r::Statement::CreateConnection(create)
            if create.create_mode == r::CreateMode::CreateOrReplace =>
        {
            reject(CREATE_OR_REPLACE_CONNECTION_IS_NOT_SUPPORTED)
        }
        r::Statement::CreateExternalSchema(create)
            if create.create_scope == r::CreateScope::CreateTemp =>
        {
            reject(EXTERNAL_SCHEMA_REJECTS_TEMP)
        }
        _ => Ok(()),
    }
}

pub(super) fn undrop_snapshot(stmt: &r::Statement) -> Result<()> {
    let r::Statement::Undrop(undrop) = stmt else {
        return Ok(());
    };
    let Some(expression) = &undrop.for_system_time_expr else {
        return Ok(());
    };
    match crate::product::time_travel::unsupported_snapshot_expression(expression) {
        Some(crate::product::time_travel::UnsupportedSnapshotExpression::Rejected(message)) => {
            reject(message)
        }
        Some(crate::product::time_travel::UnsupportedSnapshotExpression::UnknownFunction(name)) => {
            Err(crate::product::time_travel::unsupported_snapshot_function(
                &name,
            ))
        }
        None => Ok(()),
    }
}

pub(super) fn unplaceable_connection_name(stmt: &r::Statement) -> Result<()> {
    let Some(name_path) = connection_name_path(stmt) else {
        return Ok(());
    };
    connection_name_rejection(name_path).map_or(Ok(()), reject)
}

pub(super) fn required_option(stmt: &r::Statement) -> Result<()> {
    let Some((namespace, options)) = namespace_of(stmt) else {
        return Ok(());
    };
    let Some(required) = namespace.required_option() else {
        return Ok(());
    };
    if has_option(options, required.name) {
        return Ok(());
    }
    reject(required.missing)
}

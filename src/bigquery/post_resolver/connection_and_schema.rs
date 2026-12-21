use super::*;
use crate::bigquery::dataset_name::connection_name_error;
use crate::bigquery::time_travel::{
    UnsupportedSnapshotExpression, unsupported_snapshot_expression, unsupported_snapshot_function,
};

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

pub(super) fn unsupported_modifier(stmt: &r::Statement) -> Result<()> {
    match stmt {
        r::Statement::CreateConnection(create)
            if create.create_mode == r::CreateMode::CreateOrReplace =>
        {
            reject("CREATE OR REPLACE CONNECTION is not supported")
        }
        r::Statement::CreateExternalSchema(create) if create.is_temp => {
            reject("CREATE TEMP EXTERNAL SCHEMA is unsupported")
        }
        r::Statement::CreatePropertyGraph(create) if create.is_temp => {
            reject("CREATE TEMP PROPERTY GRAPH is unsupported")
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
    match unsupported_snapshot_expression(expression) {
        Some(UnsupportedSnapshotExpression::Rejected(message)) => reject(message),
        Some(UnsupportedSnapshotExpression::UnknownFunction(name)) => {
            Err(unsupported_snapshot_function(&name))
        }
        None => Ok(()),
    }
}

pub(super) fn connection_name(stmt: &r::Statement) -> Result<()> {
    reject_if(connection_name_path(stmt).and_then(connection_name_error))
}

pub(super) fn required_option(stmt: &r::Statement) -> Result<()> {
    match stmt {
        r::Statement::CreateConnection(create)
            if !has_option(&create.option_list, "connection_type") =>
        {
            reject("CREATE CONNECTION must specify a type")
        }
        r::Statement::CreateExternalSchema(create)
            if !has_option(&create.option_list, "external_source") =>
        {
            reject("CREATE EXTERNAL SCHEMA requires the option: external_source")
        }
        _ => Ok(()),
    }
}

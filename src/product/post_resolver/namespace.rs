use super::*;
use crate::product::namespace::{
    CREATE_OR_REPLACE_CONNECTION_IS_NOT_SUPPORTED, EXTERNAL_SCHEMA_REFUSES_TEMP, Namespace,
    connection_name_refusal,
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

pub(super) fn a_namespace_statement_the_service_refuses(stmt: &r::Statement) -> Result<()> {
    match stmt {
        r::Statement::CreateConnection(create)
            if create.create_mode == r::CreateMode::CreateOrReplace =>
        {
            refuse(CREATE_OR_REPLACE_CONNECTION_IS_NOT_SUPPORTED)
        }
        r::Statement::CreateExternalSchema(create)
            if create.create_scope == r::CreateScope::CreateTemp =>
        {
            refuse(EXTERNAL_SCHEMA_REFUSES_TEMP)
        }
        _ => Ok(()),
    }
}

pub(super) fn an_undrop_snapshot_the_service_cannot_evaluate(stmt: &r::Statement) -> Result<()> {
    let r::Statement::Undrop(undrop) = stmt else {
        return Ok(());
    };
    let Some(expression) = &undrop.for_system_time_expr else {
        return Ok(());
    };
    match crate::product::time_travel::snapshot_expression_offence(expression) {
        Some(crate::product::time_travel::SnapshotOffence::Refused(message)) => refuse(message),
        Some(crate::product::time_travel::SnapshotOffence::Unmeasured(name)) => {
            Err(crate::product::time_travel::unmeasured_snapshot_call(&name))
        }
        None => Ok(()),
    }
}

pub(super) fn a_connection_name_the_service_cannot_place(stmt: &r::Statement) -> Result<()> {
    let Some(name_path) = connection_name_path(stmt) else {
        return Ok(());
    };
    connection_name_refusal(name_path).map_or(Ok(()), refuse)
}

pub(super) fn a_namespace_option_the_service_requires(stmt: &r::Statement) -> Result<()> {
    let Some((namespace, options)) = namespace_of(stmt) else {
        return Ok(());
    };
    let Some(required) = namespace.required_option() else {
        return Ok(());
    };
    if names_it(options, required.name) {
        return Ok(());
    }
    refuse(required.missing)
}

#[cfg(test)]
mod tests {
    use crate::catalog::SimpleCatalog;

    fn refusal(sql: &str) -> String {
        crate::analyze(sql, &SimpleCatalog::new())
            .expect_err("should be refused")
            .bigquery_string()
    }

    #[test]
    fn a_replaced_connection_is_refused_before_its_option_list_is_read_for_repeats() {
        assert_eq!(
            refusal(
                "CREATE OR REPLACE CONNECTION zz_bare_conn OPTIONS(connection_type = \
                 'CLOUD_RESOURCE', connection_type = 'CLOUD_SQL')"
            ),
            "CREATE OR REPLACE CONNECTION is not supported"
        );
        assert_eq!(
            refusal("CREATE OR REPLACE CONNECTION zz_bare_conn OPTIONS(connection_type = 'X')"),
            "CREATE OR REPLACE CONNECTION is not supported"
        );
    }

    #[test]
    fn a_one_part_connection_name_is_refused_after_the_option_list_and_before_the_type() {
        assert_eq!(
            refusal("CREATE CONNECTION zz_bare_conn OPTIONS(connection_type = 'CLOUD_RESOURCE')"),
            "connection name \"zz_bare_conn\" cannot be resolved: cannot determine project name \
             or location."
        );
        assert_eq!(
            refusal("DROP CONNECTION admin_conn_bare"),
            "connection name \"admin_conn_bare\" cannot be resolved: cannot determine project \
             name or location."
        );
        assert_eq!(
            refusal("ALTER CONNECTION no_such_conn SET OPTIONS(description = 'x')"),
            "connection name \"no_such_conn\" cannot be resolved: cannot determine project name \
             or location."
        );
    }

    #[test]
    fn an_option_value_that_is_not_constant_answers_before_the_connection_name() {
        assert_eq!(
            refusal("CREATE CONNECTION zz_bare_conn OPTIONS(connection_type = (SELECT 'X'))"),
            "Expected constant expression but found unsupported statement or clause; failed to \
             evaluate 'connection_type' in Create Connection OPTIONS"
        );
    }

    #[test]
    fn the_required_option_is_read_last_and_named_per_statement() {
        assert_eq!(
            refusal("CREATE CONNECTION `us.c` OPTIONS(description = 'x')"),
            "CREATE CONNECTION must specify a type"
        );
        assert_eq!(
            refusal("CREATE EXTERNAL SCHEMA zz_ext_probe OPTIONS(description = 'x')"),
            "CREATE EXTERNAL SCHEMA requires the option: external_source"
        );
    }
}

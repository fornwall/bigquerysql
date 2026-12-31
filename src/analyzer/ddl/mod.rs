mod clone_or_copy;
mod columns;
mod create_table;
mod drop;
pub(super) mod entity;
pub(super) mod function;
mod index;
mod keys;
mod model;
mod partitioning;
pub(crate) mod procedure;
pub(super) mod property_graph;
mod query_output;
pub(super) mod row_access_policy;
pub(super) mod schema;
mod view;

pub(super) use columns::{column_attributes, resolve_column_collation, resolve_default_collation};
pub(crate) use create_table::reject_malformed_created_name;
pub(super) use create_table::{CreateTableClauses, reject_replacing_a_snapshot};
pub(super) use keys::ColumnIndex;
pub(super) use model::reject_malformed_model;
pub(crate) use partitioning::is_constant_expression;
pub(super) use query_output::{AssignedColumn, CREATE_AS_PRODUCER, QueryProducer};

use super::*;

/// The create mode of `statement`, such as `CREATE TABLE`.
fn create_mode(span: Span, head: ast::CreateHead, statement: &str) -> Result<r::CreateMode> {
    match (head.is_or_replace, head.is_if_not_exists) {
        (true, true) => Err(invalid!(
            span,
            "{statement} cannot have both OR REPLACE and IF NOT EXISTS"
        )),
        (true, false) => Ok(r::CreateMode::CreateOrReplace),
        (false, true) => Ok(r::CreateMode::CreateIfNotExists),
        (false, false) => Ok(r::CreateMode::CreateDefault),
    }
}

/// Whether `statement`, such as `CREATE TABLE`, has the `TEMP` modifier.
pub(super) fn is_temp(span: Span, head: ast::CreateHead, statement: &str) -> Result<bool> {
    match head.scope {
        ast::CreateScope::Default => Ok(false),
        ast::CreateScope::Temporary => Ok(true),
        ast::CreateScope::Public | ast::CreateScope::Private => Err(invalid!(
            span,
            "{statement} with PUBLIC or PRIVATE modifiers is not supported"
        )),
    }
}

pub(super) fn identifier_vector(path: &ast::PathExpression) -> Vec<String> {
    path.names
        .iter()
        .map(|name| name.name.to_string())
        .collect()
}

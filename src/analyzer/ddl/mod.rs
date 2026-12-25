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
pub(super) mod property_graph;
mod query_output;
mod row_access_policy;
pub(super) mod schema;
mod view;

pub(super) use columns::{
    column_annotations_collation, column_attributes, resolve_column_collation,
    resolve_default_collation,
};
pub(super) use create_table::{
    CreateTableClauses, CreateTableParts, reject_malformed_created_name,
    reject_replacing_a_snapshot,
};
pub(super) use keys::ColumnIndex;
pub(super) use model::reject_malformed_model;
pub(crate) use partitioning::is_constant_expression;
pub(super) use query_output::{AssignedColumn, CREATE_AS_PRODUCER, QueryOutput, QueryProducer};

use crate::ast;
use crate::error::{Result, Span};
use crate::resolved as r;

/// The create mode of a statement node, called for example `CREATE TABLE` in errors.
macro_rules! create_mode_of {
    ($stmt:expr, $name:expr) => {
        $crate::analyzer::ddl::create_mode(
            $stmt.span,
            $stmt.is_or_replace,
            $stmt.is_if_not_exists,
            $name,
        )
    };
}
use create_mode_of;

pub(super) fn create_mode(
    span: Span,
    is_or_replace: bool,
    is_if_not_exists: bool,
    statement: &str,
) -> Result<r::CreateMode> {
    match (is_or_replace, is_if_not_exists) {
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
pub(super) fn is_temp(span: Span, scope: ast::CreateScope, statement: &str) -> Result<bool> {
    match scope {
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

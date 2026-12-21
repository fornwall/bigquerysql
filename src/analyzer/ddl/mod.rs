mod clone_or_copy;
mod columns;
mod create_table;
mod drop;
pub(super) mod entity;
pub(super) mod function;
mod index;
mod keys;
mod model;
pub(super) mod namespace;
mod partitioning;
pub(super) mod property_graph;
mod query_output;
mod row_access_policy;
mod view;

pub(super) use columns::{
    column_annotations_collation, column_attributes, resolve_column_collation,
    resolve_default_collation,
};
pub(super) use create_table::{
    CreateTableClauses, CreateTableParts, reject_malformed_created_name,
};
pub(super) use keys::ColumnIndex;
pub(crate) use partitioning::is_constant_expression;
pub(super) use query_output::{AssignedColumn, CREATE_AS_PRODUCER, QueryOutput, QueryProducer};

use crate::ast;
use crate::error::{Error, Result, Span};
use crate::resolved as r;

/// The create mode of `statement`, such as `CREATE TABLE`.
pub(super) fn create_mode(
    span: Span,
    is_or_replace: bool,
    is_if_not_exists: bool,
    statement: &str,
) -> Result<r::CreateMode> {
    match (is_or_replace, is_if_not_exists) {
        (true, true) => Err(Error::invalid_clause(
            Some(span),
            format!("{statement} cannot have both OR REPLACE and IF NOT EXISTS"),
        )),
        (true, false) => Ok(r::CreateMode::CreateOrReplace),
        (false, true) => Ok(r::CreateMode::CreateIfNotExists),
        (false, false) => Ok(r::CreateMode::CreateDefault),
    }
}

/// The create scope of `statement`, such as `CREATE TABLE`.
pub(super) fn create_scope(
    span: Span,
    scope: ast::CreateScope,
    statement: &str,
) -> Result<r::CreateScope> {
    match scope {
        ast::CreateScope::Default => Ok(r::CreateScope::CreateDefaultScope),
        ast::CreateScope::Temporary => Ok(r::CreateScope::CreateTemp),
        ast::CreateScope::Public | ast::CreateScope::Private => Err(Error::feature_not_enabled(
            Some(span),
            format!("{statement} with PUBLIC or PRIVATE modifiers is not supported"),
        )),
    }
}

/// Maps a parse enum to the resolved enum whose variants have the same names.
macro_rules! resolved_enum {
    ($value:expr, $from:ident => $to:ident { $($variant:ident),+ }) => {
        match $value {
            $($crate::ast::$from::$variant => $crate::resolved::$to::$variant,)+
        }
    };
}
pub(super) use resolved_enum;

pub(super) fn identifier_vector(path: &ast::PathExpression) -> Vec<String> {
    path.names.iter().map(|name| name.name.clone()).collect()
}

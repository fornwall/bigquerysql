mod columns;
mod create_table;
mod derived_source;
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
    resolve_default_collation, written_columns,
};
pub(super) use create_table::{
    CreateTableAst, CreateTableParts, reject_malformed_created_table_name,
};
pub(super) use keys::ColumnIndex;
pub(crate) use partitioning::is_constant_expression;
pub(super) use query_output::{
    AssignedColumn, CREATE_AS_PRODUCER, ColumnDefinitionList, QueryOutput, QueryProducer,
};

use crate::ast;
use crate::error::{Error, Result, Span};
use crate::resolved as r;

macro_rules! create_modifiers {
    ($stmt:expr) => {
        $crate::analyzer::ddl::create_modifiers!($stmt, $stmt.scope)
    };
    ($stmt:expr, $scope:expr) => {
        $crate::analyzer::ddl::CreateModifiers {
            span: $stmt.span,
            scope: $scope,
            is_or_replace: $stmt.is_or_replace,
            is_if_not_exists: $stmt.is_if_not_exists,
        }
    };
}

pub(super) use create_modifiers;

#[derive(Clone, Copy)]
pub(super) struct CreateModifiers {
    pub(super) span: Span,
    pub(super) scope: ast::CreateScope,
    pub(super) is_or_replace: bool,
    pub(super) is_if_not_exists: bool,
}

/// The create mode the written modifiers ask for, rejecting `OR REPLACE` beside
/// `IF NOT EXISTS` with the message `both` builds.
pub(super) fn exclusive_create_mode<M: Into<String>>(
    span: Span,
    is_or_replace: bool,
    is_if_not_exists: bool,
    both: impl FnOnce() -> M,
) -> Result<r::CreateMode> {
    Ok(match (is_or_replace, is_if_not_exists) {
        (true, true) => return Err(Error::invalid_clause(Some(span), both())),
        (true, false) => r::CreateMode::CreateOrReplace,
        (false, true) => r::CreateMode::CreateIfNotExists,
        (false, false) => r::CreateMode::CreateDefault,
    })
}

pub(super) fn create_statement_options(
    ast: CreateModifiers,
    written: &str,
) -> Result<(r::CreateScope, r::CreateMode)> {
    let mode = exclusive_create_mode(ast.span, ast.is_or_replace, ast.is_if_not_exists, || {
        format!("{written} cannot have both OR REPLACE and IF NOT EXISTS")
    })?;
    let scope = match ast.scope {
        ast::CreateScope::Default => r::CreateScope::CreateDefaultScope,
        ast::CreateScope::Temporary => r::CreateScope::CreateTemp,
        ast::CreateScope::Public | ast::CreateScope::Private => {
            return Err(Error::feature_not_enabled(
                Some(ast.span),
                format!("{written} with PUBLIC or PRIVATE modifiers is not supported"),
            ));
        }
    };
    Ok((scope, mode))
}

pub(super) fn identifier_vector(path: &ast::PathExpression) -> Vec<String> {
    path.names.iter().map(|name| name.name.clone()).collect()
}

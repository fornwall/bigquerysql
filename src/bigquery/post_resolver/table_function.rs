use super::*;
use crate::ascii::NameSet;
use crate::catalog::{Column, TableValuedFunctionArgumentKind, TableValuedFunctionResult};

pub(super) fn duplicate_output_column(stmt: &r::Statement) -> Result<()> {
    let r::Statement::CreateTableFunction(function) = stmt else {
        return Ok(());
    };
    let TableValuedFunctionResult::RelationWithSchema(columns) = &function.signature.result else {
        return Ok(());
    };
    if function.is_temp || function.query.is_none() {
        return Ok(());
    }
    let mut seen = NameSet::default();
    if let Some(column) = columns.iter().find(|column| !seen.insert(column.name())) {
        return reject(format!(
            "Table valued function has a duplicate column: {}",
            column.name()
        ));
    }
    Ok(())
}

/// A `TABLE<...>` that the signature declares needs a name for each of its columns, and distinct
/// ones when compared with case.
pub(super) fn declared_table_columns(stmt: &r::Statement) -> Result<()> {
    let r::Statement::CreateTableFunction(function) = stmt else {
        return Ok(());
    };
    if function.is_temp {
        return Ok(());
    }
    for argument in &function.signature.arguments {
        if let TableValuedFunctionArgumentKind::RelationWithSchema { columns, .. } = &argument.kind
        {
            unnamed_or_repeated_column(columns)?;
        }
    }
    match &function.signature.result {
        TableValuedFunctionResult::RelationWithSchema(columns)
            if function.has_explicit_return_schema =>
        {
            unnamed_or_repeated_column(columns)
        }
        _ => Ok(()),
    }
}

fn unnamed_or_repeated_column(columns: &[Column]) -> Result<()> {
    let mut seen = crate::hash::FastSet::default();
    match columns
        .iter()
        .find(|column| column.name().is_empty() || !seen.insert(column.name()))
    {
        None => Ok(()),
        Some(column) if column.name().is_empty() => reject("TABLE column name cannot be empty"),
        Some(column) => reject(format!(
            "TABLE has multiple columns named \"{}\"",
            column.name()
        )),
    }
}

use super::*;
use crate::bigquery::resource::validate_constraint_name;
use crate::bigquery::table_schema::{
    foreign_key_column_count_mismatch, foreign_key_references_a_non_key_column, lacks_a_primary_key,
};
use crate::types::TypeParameterTree;
use std::borrow::Cow;
use std::sync::Arc;

pub(super) fn key_constraints<'a>(
    keys: impl Iterator<Item = Key<'a>>,
    deferred: &DeferredErrors,
) -> Result<()> {
    for (key, error) in keys.zip(deferred.key_constraints()) {
        if let Some(error) = error {
            return reject(*error);
        }
        if let Key::Foreign(key) = key {
            foreign_key_matches_the_primary_key(key)?;
        }
    }
    Ok(())
}

pub(super) fn empty_primary_key(stmt: &r::Statement) -> Result<()> {
    let is_empty =
        |key: &Key<'_>| matches!(key, Key::Primary(key) if key.column_offset_list.is_empty());
    if keys(stmt).iter().any(is_empty) {
        return reject_value("Primary key constraints must at least have one column.");
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub(super) enum Key<'a> {
    Primary(&'a r::PrimaryKey),
    Foreign(&'a r::ForeignKey),
}

fn keys(stmt: &r::Statement) -> Vec<Key<'_>> {
    match (created_table(stmt), stmt) {
        (Some(table), _) => declared_keys(table).collect(),
        (None, S::AlterObject(alter)) => added_keys(alter).collect(),
        (None, _) => Vec::new(),
    }
}

pub(super) fn declared_keys(table: &r::CreateTableBase) -> impl Iterator<Item = Key<'_>> {
    let foreign = table.foreign_key_list.iter().map(Key::Foreign);
    table.primary_key.iter().map(Key::Primary).chain(foreign)
}

pub(super) fn added_keys(alter: &r::AlterObjectStmt) -> impl Iterator<Item = Key<'_>> {
    alter
        .alter_action_list
        .iter()
        .filter_map(|action| match action {
            r::AlterAction::AddConstraint(add) => Some(match &add.constraint {
                r::Constraint::PrimaryKey(key) => Key::Primary(key),
                r::Constraint::ForeignKey(key) => Key::Foreign(key),
            }),
            _ => None,
        })
}

fn foreign_key_matches_the_primary_key(key: &r::ForeignKey) -> Result<()> {
    let table = &key.referenced_path;
    let Some(primary) = key.referenced_table.primary_key() else {
        return reject(lacks_a_primary_key(table));
    };
    let referenced = &key.referenced_column_offset_list;
    let declared_name = Some(key.constraint_name.as_str()).filter(|name| !name.is_empty());
    if referenced.len() != primary.len() {
        return reject(foreign_key_column_count_mismatch(
            declared_name,
            referenced.len(),
            table,
            primary.len(),
        ));
    }
    match referenced.iter().find(|offset| !primary.contains(offset)) {
        Some(&offset) => reject(foreign_key_references_a_non_key_column(
            declared_name,
            key.referenced_table.columns()[offset].name(),
            table,
        )),
        None => Ok(()),
    }
}

/// The rules on a foreign key's own columns, which BigQuery checks after those on the table's
/// columns: each has the type of the column it references, in a table other than its own.
pub(super) fn foreign_key_columns(stmt: &r::Statement) -> Result<()> {
    if let Some(table) = created_table(stmt) {
        for key in &table.foreign_key_list {
            foreign_key_types(key, |at| {
                let column = &table.column_definition_list[at];
                (&column.ty, Cow::Owned(column.type_parameter_tree()))
            })?;
        }
    }
    let r::Statement::AlterObject(alter) = stmt else {
        return Ok(());
    };
    for action in &alter.alter_action_list {
        if let r::AlterAction::AddConstraint(add) = action
            && let (Some(target), r::Constraint::ForeignKey(key)) = (&add.table, &add.constraint)
        {
            if Arc::ptr_eq(target, &key.referenced_table) {
                if !key.constraint_name.is_empty() {
                    validate_constraint_name(&key.constraint_name).or_else(reject_value)?;
                }
                return reject_value("Foreign key constraints cannot reference the table itself.");
            }
            foreign_key_types(key, |at| {
                let column = &target.columns()[at];
                (column.ty(), Cow::Borrowed(column.type_parameter_tree()))
            })?;
        }
    }
    Ok(())
}

fn foreign_key_types<'a>(
    key: &r::ForeignKey,
    referencing: impl Fn(usize) -> (&'a Type, Cow<'a, TypeParameterTree>),
) -> Result<()> {
    let offsets = &key.referencing_column_offset_list;
    let names = &key.referencing_column_list;
    for ((at, name), referenced) in
        (offsets.iter().zip(names)).zip(&key.referenced_column_offset_list)
    {
        let referenced = &key.referenced_table.columns()[*referenced];
        let (ty, parameters) = referencing(*at);
        if !ty.equals(referenced.ty()) || *parameters != *referenced.type_parameter_tree() {
            return reject_value(format!(
                "Referenced column {} from {} does not have the same type as the referencing \
                 column {name}",
                referenced.name(),
                key.referenced_path
            ));
        }
    }
    Ok(())
}

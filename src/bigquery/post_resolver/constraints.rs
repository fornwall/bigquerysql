use super::cluster_by::definition_has_collation;
use super::*;
use crate::bigquery::resource::validate_constraint_name;
use crate::bigquery::table_schema;
use crate::catalog::Column;
use crate::error::plural;
use crate::types::Collation;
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

pub(super) enum Key<'a> {
    Primary(&'a r::PrimaryKey),
    Foreign(&'a r::ForeignKey),
}

pub(super) fn declared_keys(table: &r::CreateTableBase) -> impl Iterator<Item = Key<'_>> {
    let foreign = table.foreign_key_list.iter().map(Key::Foreign);
    table.primary_key.iter().map(Key::Primary).chain(foreign)
}

pub(super) fn added_keys(alter: &r::AlterObjectStmt) -> impl Iterator<Item = Key<'_>> {
    added_constraints(alter).map(|add| match &add.constraint {
        r::Constraint::PrimaryKey(key) => Key::Primary(key),
        r::Constraint::ForeignKey(key) => Key::Foreign(key),
    })
}

fn added_constraints(alter: &r::AlterObjectStmt) -> impl Iterator<Item = &r::AddConstraintAction> {
    let actions = alter.alter_action_list.iter();
    actions.filter_map(|action| match action {
        r::AlterAction::AddConstraint(add) => Some(add),
        _ => None,
    })
}

fn foreign_key_matches_the_primary_key(key: &r::ForeignKey) -> Result<()> {
    let (columns, table) = (&key.referenced_table.columns, &key.referenced_path);
    let primary = &key.referenced_table.primary_key;
    let referenced = &key.referenced_column_offset_list;
    let name = match &*key.constraint_name {
        "" => "Foreign Key constraint".to_owned(),
        name => format!("Foreign Key constraint {name}"),
    };
    if primary.is_empty() {
        return reject(format!(
            "Table {table} does not have Primary Key constraints"
        ));
    }
    if referenced.len() != primary.len() {
        return reject(format!(
            "{name} references {} column{}, but the referenced table {table} has {} primary key{}",
            referenced.len(),
            plural(referenced.len()),
            primary.len(),
            plural(primary.len()),
        ));
    }
    let other = referenced.iter().find(|offset| !primary.contains(offset));
    reject_if(other.map(|&offset| {
        format!(
            "{name} references the column {} but it is not a Primary Key column in the table \
             {table}",
            columns[offset].name
        )
    }))
}

/// The rules on the columns of a table's keys, which BigQuery checks last.
pub(super) fn columns_of_keys(stmt: &r::Statement) -> Result<()> {
    let created;
    let (keys, columns): (Vec<_>, _) = match (stmt, created_table(stmt)) {
        (S::AlterObject(alter), _) => {
            let table = added_constraints(alter).find_map(|add| add.table.as_ref());
            let columns = table.map_or(&[][..], |table| &table.columns);
            (added_keys(alter).collect(), columns)
        }
        (_, Some(table)) => {
            created = created_columns(table);
            (declared_keys(table).collect(), &created[..])
        }
        _ => return Ok(()),
    };
    let (mut primary, mut foreign) = (None, Vec::new());
    for key in keys {
        match key {
            Key::Primary(key) => {
                let offsets = key.column_offset_list.iter();
                primary = Some(offsets.map(|&at| &columns[at]).collect::<Vec<_>>());
            }
            Key::Foreign(key) => {
                let referenced = key.referenced_column_offset_list.iter();
                let offsets = key.referencing_column_offset_list.iter().zip(referenced);
                foreign.extend(offsets.map(|(&from, &to)| {
                    let referenced = &key.referenced_table.columns[to];
                    (&*key.referenced_path, &columns[from], referenced)
                }));
            }
        }
    }
    table_schema::foreign_key_types(&foreign).or_else(reject_value)?;
    if let S::AlterObject(alter) = stmt
        && !adds_every_key(alter)?
    {
        return Ok(());
    }
    let referencing = foreign.iter().map(|key| key.1);
    table_schema::key_columns(primary.as_deref(), referencing).or_else(reject_value)?;
    if let S::AlterObject(alter) = stmt
        && added_constraints(alter).any(references_its_own_table)
    {
        return reject_value("Foreign key constraints cannot reference the table itself.");
    }
    Ok(())
}

fn references_its_own_table(add: &r::AddConstraintAction) -> bool {
    matches!((&add.table, &add.constraint), (Some(table), r::Constraint::ForeignKey(key))
        if Arc::ptr_eq(table, &key.referenced_table))
}

/// Checks that `ALTER TABLE` can add its keys. Returns whether its actions succeed, `false`
/// also if that depends on the foreign keys of the table, which the catalog does not name.
fn adds_every_key(alter: &r::AlterObjectStmt) -> Result<bool> {
    for action in &alter.alter_action_list {
        let add = match action {
            r::AlterAction::AddConstraint(add) => add,
            r::AlterAction::DropConstraint { is_if_exists, .. } if *is_if_exists => continue,
            _ => return Ok(false),
        };
        match &add.constraint {
            r::Constraint::PrimaryKey(_) => {
                let Some(table) = &add.table else {
                    return Ok(false);
                };
                if !table.primary_key.is_empty() {
                    let message = "Already Exists: Constraint primary key";
                    return Err(Error::already_exists(None, message));
                }
            }
            r::Constraint::ForeignKey(key) if key.constraint_name.is_empty() => {}
            r::Constraint::ForeignKey(key) => {
                validate_constraint_name(&key.constraint_name).or_else(reject_value)?;
            }
        }
    }
    Ok(true)
}

/// The columns of a created table, a string's collation reduced to whether it has one.
fn created_columns(table: &r::CreateTableBase) -> Vec<Column> {
    let columns = table.column_definition_list.iter().map(|definition| {
        let is_collated = definition.ty == Type::String
            && definition_has_collation(definition, Some(&table.collation_name));
        Column {
            type_parameters: definition.type_parameter_tree(),
            collation: if is_collated {
                Collation::UndCi
            } else {
                Collation::Unspecified
            },
            ..Column::new(&*definition.name, definition.ty.clone())
        }
    });
    columns.collect()
}

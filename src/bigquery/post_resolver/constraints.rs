use super::cluster_by::definition_has_collation;
use super::*;
use crate::bigquery::resource::validate_constraint_name;
use crate::bigquery::table_schema;
use crate::catalog::Column;
use crate::types::Collation;
use std::sync::Arc;

enum Key<'a> {
    Primary(&'a r::PrimaryKey),
    Foreign(&'a r::ForeignKey),
}

fn declared_keys(table: &r::CreateTableBase) -> impl Iterator<Item = Key<'_>> {
    let foreign = table.foreign_key_list.iter().map(Key::Foreign);
    table.primary_key.iter().map(Key::Primary).chain(foreign)
}

fn added_keys(alter: &r::AlterObjectStmt) -> impl Iterator<Item = Key<'_>> {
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

/// The rules on the columns of a table's keys, which BigQuery checks last.
pub(super) fn columns_of_keys(stmt: &r::Statement) -> Result<()> {
    let created;
    let (keys, columns): (Vec<_>, _) = match (stmt, created_table(stmt)) {
        (S::AlterObject(alter), _) => {
            let table = added_constraints(alter).find_map(|add| add.table.as_ref());
            let columns = table.map_or(&[][..], |table| &table.columns);
            (added_keys(alter).collect(), columns)
        }
        (_, Some(table)) if table.primary_key.is_some() || !table.foreign_key_list.is_empty() => {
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
                    return Err(Error::analysis(AnalysisKind::AlreadyExists, message));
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

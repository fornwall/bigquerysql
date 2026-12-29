use super::cluster_by::definition_has_collation;
use super::*;
use crate::bigquery::resource::validate_constraint_name;
use crate::bigquery::table_schema;
use crate::catalog::Column;
use crate::types::Collation;
use std::sync::Arc;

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
    let (mut primary, mut foreign) = (None, Vec::new());
    let mut columns = &[][..];
    if let S::AlterObject(alter) = stmt {
        for add in added_constraints(alter) {
            match &add.constraint {
                r::Constraint::PrimaryKey(key) => primary = Some(key),
                r::Constraint::ForeignKey(key) => foreign.push(key),
            }
            columns = add.table.as_ref().map_or(columns, |table| &table.columns);
        }
    } else if let Some(table) = created_table(stmt) {
        primary = table.primary_key.as_ref();
        foreign.extend(&table.foreign_key_list);
    }
    if primary.is_none() && foreign.is_empty() {
        return Ok(());
    }
    if let Some(table) = created_table(stmt) {
        created = created_columns(table);
        columns = &created;
    }
    let primary = primary.map(|key| {
        let offsets = key.column_offset_list.iter();
        Vec::from_iter(offsets.map(|&at| &columns[at]))
    });
    let mut foreign_columns: Vec<table_schema::ForeignKeyColumn<'_>> = Vec::new();
    for key in foreign {
        let referenced = key.referenced_column_offset_list.iter();
        for (&from, &to) in key.referencing_column_offset_list.iter().zip(referenced) {
            let referenced = &key.referenced_table.columns[to];
            foreign_columns.push((&key.referenced_path, &columns[from], referenced));
        }
    }
    table_schema::foreign_key_types(&foreign_columns).or_else(reject_value)?;
    if let S::AlterObject(alter) = stmt
        && !adds_every_key(alter)?
    {
        return Ok(());
    }
    let referencing = foreign_columns.iter().map(|key| key.1);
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

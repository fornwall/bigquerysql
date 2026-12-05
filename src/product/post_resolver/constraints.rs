use super::*;
use crate::product::table_schema::{
    foreign_key_column_count_mismatch, foreign_key_references_a_non_key_column,
};
use std::sync::Arc;

pub(super) fn key_constraints(stmt: &r::Statement) -> Result<()> {
    for key in keys(stmt) {
        match key {
            Key::Primary(key) => {
                if !key.unenforced {
                    return refuse("Enforcement of primary keys is not supported");
                }
                if !key.option_list.is_empty() {
                    return refuse("Primary key options are not supported");
                }
            }
            Key::Foreign(key) => {
                if key.enforced {
                    return refuse("Enforcement of foreign keys is not supported yet");
                }
                foreign_key_referential(key)?;
                if !key.option_list.is_empty() {
                    return refuse("Options are not supported for FOREIGN KEY");
                }
                foreign_key_matches_the_primary_key(key)?;
            }
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub(super) enum Key<'a> {
    Primary(&'a r::PrimaryKey),
    Foreign(&'a r::ForeignKey),
}

pub(super) fn keys(stmt: &r::Statement) -> Vec<Key<'_>> {
    let mut keys: Vec<Key<'_>> = match (TableCreation::of(stmt), stmt) {
        (Some(table), _) => {
            let base = table.base();
            let foreign = base.foreign_key_list.iter().map(Key::Foreign);
            base.primary_key
                .iter()
                .map(Key::Primary)
                .chain(foreign)
                .collect()
        }
        (None, r::Statement::AlterObject(alter)) => added_constraints(alter).collect(),
        (None, _) => Vec::new(),
    };
    if let Some(at) = keys.iter().position(|key| key.closes_the_scan()) {
        keys.truncate(at + 1);
    }
    keys
}

impl Key<'_> {
    pub(super) fn closes_the_scan(self) -> bool {
        matches!(self, Key::Foreign(key) if is_unanswered(key))
    }
}

fn added_constraints(alter: &r::AlterObjectStmt) -> impl Iterator<Item = Key<'_>> {
    alter
        .alter_action_list
        .iter()
        .filter_map(|action| match action {
            r::AlterAction::AddConstraint(add) => Some(match &add.constraint {
                r::Constraint::PrimaryKey(key) => Key::Primary(key),
                r::Constraint::ForeignKey(key) => Key::Foreign(key),
            }),
            r::AlterAction::SetOptions { .. }
            | r::AlterAction::DropConstraint { .. }
            | r::AlterAction::DropPrimaryKey { .. }
            | r::AlterAction::AddColumn(_)
            | r::AlterAction::DropColumn { .. }
            | r::AlterAction::RenameColumn { .. }
            | r::AlterAction::RenameTo { .. }
            | r::AlterAction::SetCollate { .. }
            | r::AlterAction::AlterColumnOptions { .. }
            | r::AlterAction::AlterColumnDropNotNull { .. }
            | r::AlterAction::AlterColumnDropGenerated { .. }
            | r::AlterAction::AlterColumnDropDefault { .. }
            | r::AlterAction::AlterColumnSetDefault(_)
            | r::AlterAction::AlterColumnSetDataType(_)
            | r::AlterAction::Rebuild => None,
        })
}

pub(super) fn view_option_list(stmt: &r::Statement) -> Result<()> {
    let r::Statement::CreateView(view) = stmt else {
        return Ok(());
    };
    let mut seen = crate::ascii::NameSet::default();
    for option in &view.base.option_list {
        if !seen.insert(&option.name) {
            return refuse(crate::product::option_setting::specified_more_than_once(
                &option.name,
                &ListSite::View.describe(),
            ));
        }
        let folded = crate::ascii::lower(&option.name);
        if let Some(refusal) = refused_at_site(&ListSite::View, folded.as_str(), &option.name) {
            return refuse(refusal.message);
        }
    }
    Ok(())
}

fn foreign_key_referential(key: &r::ForeignKey) -> Result<()> {
    match key.match_mode {
        r::ForeignKeyMatchMode::Full | r::ForeignKeyMatchMode::NotDistinct => {
            return refuse("MATCH is not supported for FOREIGN KEY");
        }
        r::ForeignKeyMatchMode::Simple => {}
    }
    for (clause, action) in [
        ("ON UPDATE", key.update_action),
        ("ON DELETE", key.delete_action),
    ] {
        if takes_an_action(action) {
            return refuse(format!("{clause} is not supported for FOREIGN KEY"));
        }
    }
    Ok(())
}

fn takes_an_action(action: r::ForeignKeyActionOperation) -> bool {
    match action {
        r::ForeignKeyActionOperation::Restrict
        | r::ForeignKeyActionOperation::Cascade
        | r::ForeignKeyActionOperation::SetNull => true,
        r::ForeignKeyActionOperation::NoAction => false,
    }
}

fn foreign_key_matches_the_primary_key(key: &r::ForeignKey) -> Result<()> {
    let Some(primary) = stated_primary_key(key) else {
        return Ok(());
    };
    let referenced = &key.referenced_column_offset_list;
    let declared_name = Some(key.constraint_name.as_str()).filter(|name| !name.is_empty());
    let table = &key.referenced_written_path;
    if referenced.len() != primary.len() {
        return refuse(foreign_key_column_count_mismatch(
            declared_name,
            referenced.len(),
            table,
            primary.len(),
        ));
    }
    let Some(&offset) = referenced.iter().find(|o| !primary.contains(o)) else {
        return Ok(());
    };
    let Some(column) = key.referenced_table.columns().get(offset) else {
        return Ok(());
    };
    refuse(foreign_key_references_a_non_key_column(
        declared_name,
        column.name(),
        table,
    ))
}

fn stated_primary_key(key: &r::ForeignKey) -> Option<&[usize]> {
    let table = &key.referenced_table;
    let primary = table.primary_key()?;
    let readable = !primary.is_empty()
        && primary
            .iter()
            .enumerate()
            .all(|(i, at)| *at < table.columns().len() && !primary[..i].contains(at));
    readable.then_some(primary)
}

pub(super) fn is_unanswered(key: &r::ForeignKey) -> bool {
    !key.enforced && !answered_at_a_foreign_key(key)
}

fn answered_at_a_foreign_key(key: &r::ForeignKey) -> bool {
    let Some(primary) = stated_primary_key(key) else {
        return false;
    };
    let referenced = &key.referenced_column_offset_list;
    referenced.len() == primary.len() && referenced.iter().all(|o| primary.contains(o))
}
pub(super) fn alter_foreign_key_references_self(stmt: &r::Statement) -> Result<()> {
    let r::Statement::AlterObject(alter) = stmt else {
        return Ok(());
    };
    if alter.alter_action_list.iter().any(|action| {
        matches!(
            action,
            r::AlterAction::AddConstraint(r::AddConstraintAction {
                constraint: r::Constraint::ForeignKey(key),
                ..
            }) if is_unanswered(key)
        )
    }) {
        return Ok(());
    }
    for action in &alter.alter_action_list {
        let r::AlterAction::AddConstraint(add) = action else {
            continue;
        };
        let (Some(target), r::Constraint::ForeignKey(key)) = (&add.table, &add.constraint) else {
            continue;
        };
        if answered_at_a_foreign_key(key) && Arc::ptr_eq(target, &key.referenced_table) {
            return refuse("Foreign key constraints cannot reference the table itself.");
        }
    }
    Ok(())
}

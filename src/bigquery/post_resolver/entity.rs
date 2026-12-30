use super::*;
use crate::bigquery::entity::{AlterActions, Entity};

/// The rules of the generic `CREATE`, `ALTER` and `DROP` statements, such as `CREATE
/// RESERVATION`.
pub(super) fn generic_statement(
    stmt: &r::Statement,
    context: Context<'_>,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    let (entity_type, name_path) = match stmt {
        S::CreateEntity(create) => (&create.entity_type, &create.name_path),
        S::AlterEntity(alter) => (&alter.entity_type, &alter.name_path),
        S::DropEntity(drop) => (&drop.entity_type, &drop.name_path),
        _ => return Ok(()),
    };
    let Some(entity) = Entity::of(entity_type) else {
        return Ok(());
    };
    match stmt {
        S::CreateEntity(create) => {
            reject_if(entity.create_mode_error(create.create_mode))?;
            if matches!(create.body, Some(r::Value::Json(_))) {
                if !create.option_list.is_empty() {
                    reject!("Exactly one of 'OPTIONS' or 'AS JSON' should be specified.");
                }
                if entity.sql == "RESERVATION_GROUP" {
                    reject!("CREATE RESERVATION_GROUP with JSON is not supported yet.");
                }
            }
            if entity.is_named_first() {
                reject_if(entity.name_error(name_path))?;
            }
            values.check_plain_options(&create.option_list, entity.create_options)?;
        }
        S::AlterEntity(alter) => {
            if alter.is_if_exists {
                reject_if(entity.alter_if_exists_error())?;
            }
            if entity.alter_actions == AlterActions::ExactlyOneSetOptions {
                let time_zones = context.options.time_zone_offsets.as_deref();
                for options in alter.alter_action_list.iter().filter_map(set_options_list) {
                    region_defaults::altered_defaults(entity, options, values, time_zones)?;
                }
            } else {
                altered_entity(entity, alter, values)?;
            }
        }
        _ => {}
    }
    reject_if(entity.name_error(name_path))
}

fn altered_entity(
    entity: &Entity,
    alter: &r::AlterEntityStmt,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    let actions = &alter.alter_action_list;
    if entity.alter_actions != AlterActions::DataPolicy && actions.len() > 1 {
        reject!(
            "ALTER {} supports only one SET OPTIONS() clause, which can contain multiple option \
             assignments",
            entity.sql
        );
    }
    if entity.is_named_first() {
        reject_if(entity.name_error(&alter.name_path))?;
    }
    let (mut sets_options, mut sets_condition) = (false, false);
    for action in actions {
        let (seen, name) = match action {
            r::AlterAction::SetCondition { .. } => (&mut sets_condition, "SET CONDITION"),
            _ => (&mut sets_options, "SET OPTIONS"),
        };
        if std::mem::replace(seen, true) {
            reject!(
                "ALTER {} statements accept at most one {name} action.",
                entity.sql
            );
        }
        match action {
            r::AlterAction::SetOptions { option_list } => {
                values.check_plain_options(option_list, entity.alter_options)?;
            }
            r::AlterAction::SetAs {
                body: r::Value::String(_),
            } => reject!("Loading JSON failed with error: unexpected EOF"),
            _ => {}
        }
    }
    Ok(())
}

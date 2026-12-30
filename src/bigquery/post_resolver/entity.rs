use super::option_values::{OptionValueChecker, plain_options};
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
        r::Statement::CreateEntity(create) => (&create.entity_type, &create.name_path),
        r::Statement::AlterEntity(alter) => (&alter.entity_type, &alter.name_path),
        r::Statement::DropEntity(drop) => (&drop.entity_type, &drop.name_path),
        _ => return Ok(()),
    };
    let Some(entity) = Entity::of(entity_type) else {
        return Ok(());
    };
    match stmt {
        r::Statement::CreateEntity(create) => {
            reject_if(entity.create_mode_error(create.create_mode))?;
            if entity.has_own_grammar() {
                reject_if(entity.name_error(name_path))?;
            }
            plain_options(&create.option_list, entity.create_options, values)?;
        }
        r::Statement::AlterEntity(alter) => {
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
    let options = || actions.iter().filter_map(set_options_list);
    if entity.alter_actions != AlterActions::DataPolicy {
        if options().count() > 1 {
            reject!(
                "ALTER {} supports only one SET OPTIONS() clause, which can contain multiple \
                 option assignments",
                entity.sql
            );
        }
        return options().try_for_each(|list| plain_options(list, entity.alter_options, values));
    }
    reject_if(entity.name_error(&alter.name_path))?;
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
        if let Some(list) = set_options_list(action) {
            plain_options(list, entity.alter_options, values)?;
        }
    }
    Ok(())
}

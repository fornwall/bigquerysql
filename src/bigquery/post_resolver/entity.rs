use super::*;
use crate::bigquery::DdlVerb;
use crate::bigquery::entity::{AlterActions, Entity};
use crate::bigquery::option_setting::{not_constant, option_evaluation_failed};
use crate::catalog::ConstantEvaluator;

/// The rules of the generic `CREATE`, `ALTER` and `DROP` statements, such as `CREATE
/// RESERVATION`.
pub(super) fn generic_statement(stmt: &r::Statement) -> Result<()> {
    let (entity_type, verb, name_path) = match stmt {
        r::Statement::CreateEntity(create) => {
            (&create.entity_type, DdlVerb::Create, &create.name_path)
        }
        r::Statement::AlterEntity(alter) => (&alter.entity_type, DdlVerb::Alter, &alter.name_path),
        r::Statement::Drop(drop) => (&drop.object_type, DdlVerb::Drop, &drop.name_path),
        _ => return Ok(()),
    };
    let Some(entity) = Entity::of(entity_type) else {
        return Ok(());
    };
    reject_if(entity.error_once_resolved(verb))?;
    match stmt {
        r::Statement::CreateEntity(create) => {
            reject_if(entity.create_mode_error(create.create_mode))?;
            constant_options(entity, verb, &create.option_list)?;
        }
        r::Statement::AlterEntity(alter) => {
            if alter.is_if_exists {
                reject_if(entity.alter_if_exists_error())?;
            }
            for options in alter.alter_action_list.iter().filter_map(set_options_list) {
                constant_options(entity, verb, options)?;
            }
            if entity.alter_actions == AlterActions::DataPolicy
                && alter.alter_action_list.len() != 1
            {
                reject!(
                    "ALTER {} statements accept and require exactly one action which must be SET \
                     OPTIONS.",
                    entity.sql
                );
            }
        }
        _ => {}
    }
    reject_if(entity.name_error(name_path))
}

fn constant_options(entity: &Entity, verb: DdlVerb, options: &[r::ResolvedOption]) -> Result<()> {
    let Some(noun) = entity
        .constant_options
        .and_then(|(checked, noun)| (checked == verb).then_some(noun))
    else {
        return Ok(());
    };
    for option in options {
        if let Some(problem) = not_constant(&option.value, ConstantEvaluator::Statement) {
            let list = format!("{noun} OPTIONS");
            reject!(
                "{}",
                option_evaluation_failed(&problem, &option.name, &list)
            );
        }
    }
    Ok(())
}

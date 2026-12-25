use super::option_values::constant_options;
use super::*;
use crate::bigquery::DdlVerb;
use crate::bigquery::entity::{AlterActions, Entity, EntityOptions};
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
    match stmt {
        r::Statement::CreateEntity(create) => {
            reject_if(entity.create_mode_error(create.create_mode))?;
            if entity.has_own_grammar() {
                reject_if(entity.name_error(name_path))?;
            }
            entity_options(entity, verb, &create.option_list)?;
        }
        r::Statement::AlterEntity(alter) => {
            if alter.is_if_exists {
                reject_if(entity.alter_if_exists_error())?;
            }
            altered_entity(entity, alter)?;
        }
        _ => {}
    }
    reject_if(entity.name_error(name_path))
}

fn altered_entity(entity: &Entity, alter: &r::AlterEntityStmt) -> Result<()> {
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
        return options().try_for_each(|list| entity_options(entity, DdlVerb::Alter, list));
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
            entity_options(entity, DdlVerb::Alter, list)?;
        }
    }
    Ok(())
}

fn entity_options(entity: &Entity, verb: DdlVerb, options: &[r::ResolvedOption]) -> Result<()> {
    if let Some(target) = entity.option_target(verb) {
        return constant_options(options, target);
    }
    let EntityOptions::OfRegion(list) = entity.options else {
        return Ok(());
    };
    for option in options {
        if let Some(problem) = not_constant(&option.value, ConstantEvaluator::Statement) {
            reject!("{}", option_evaluation_failed(&problem, &option.name, list));
        }
    }
    Ok(())
}

use super::*;
use crate::product::DdlVerb;
use crate::product::entity::{
    AlterActions, Entity, Modifier, VerbRejection, modifier_rejection, name_rejection,
};

struct Written<'a> {
    entity: Entity,
    verb: DdlVerb,
    name_path: &'a [String],
    modifier: Option<Modifier>,
}

fn written(stmt: &r::Statement) -> Option<Written<'_>> {
    match stmt {
        r::Statement::CreateEntity(create) => {
            let entity = Entity::of(&create.entity_type)?;
            let modifier = match create.create_mode {
                r::CreateMode::CreateDefault => None,
                r::CreateMode::CreateIfNotExists => Some(Modifier::CreateIfNotExists),
                r::CreateMode::CreateOrReplace => Some(Modifier::CreateOrReplace),
            };
            Some(Written {
                entity,
                verb: DdlVerb::Create,
                name_path: &create.name_path,
                modifier,
            })
        }
        r::Statement::AlterEntity(alter) => {
            let entity = Entity::of(&alter.entity_type)?;
            Some(Written {
                entity,
                verb: DdlVerb::Alter,
                name_path: &alter.name_path,
                modifier: alter.is_if_exists.then_some(Modifier::AlterIfExists),
            })
        }
        r::Statement::Drop(drop) => {
            let entity = Entity::of(&drop.object_type)?;
            Some(Written {
                entity,
                verb: DdlVerb::Drop,
                name_path: &drop.name_path,
                modifier: None,
            })
        }
        _ => None,
    }
}

pub(super) fn rejected_verb(stmt: &r::Statement) -> Result<()> {
    let Some(written) = written(stmt) else {
        return Ok(());
    };
    if written.entity.verb_rejection(written.verb) == Some(VerbRejection::Unpositioned) {
        return reject(format!(
            "{} {} is not supported",
            written.verb.written(),
            written.entity.written()
        ));
    }
    Ok(())
}

pub(super) fn rejected_modifier(stmt: &r::Statement) -> Result<()> {
    let Some(written) = written(stmt) else {
        return Ok(());
    };
    let Some(modifier) = written.modifier else {
        return Ok(());
    };
    modifier_rejection(written.entity, modifier).map_or(Ok(()), reject)
}

pub(super) fn single_action_alter(stmt: &r::Statement) -> Result<()> {
    let r::Statement::AlterEntity(alter) = stmt else {
        return Ok(());
    };
    let Some(entity) = Entity::of(&alter.entity_type) else {
        return Ok(());
    };
    if entity.alter_actions() != AlterActions::OwnGrammar || alter.alter_action_list.len() == 1 {
        return Ok(());
    }
    reject(format!(
        "ALTER {} statements accept and require exactly one action which must be SET OPTIONS.",
        entity.written()
    ))
}

pub(super) fn rejected_name(stmt: &r::Statement) -> Result<()> {
    let Some(written) = written(stmt) else {
        return Ok(());
    };
    name_rejection(written.entity, written.name_path).map_or(Ok(()), reject)
}

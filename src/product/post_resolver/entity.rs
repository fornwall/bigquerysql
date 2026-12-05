use super::*;
use crate::product::DdlVerb;
use crate::product::entity::{
    AlterActions, Entity, Modifier, VerbRefusal, modifier_refusal, name_refusal,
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

pub(super) fn a_generic_entity_verb_the_service_refuses(stmt: &r::Statement) -> Result<()> {
    let Some(written) = written(stmt) else {
        return Ok(());
    };
    if written.entity.verb_refusal(written.verb) == Some(VerbRefusal::Unpositioned) {
        return refuse(format!(
            "{} {} is not supported",
            written.verb.written(),
            written.entity.written()
        ));
    }
    Ok(())
}

pub(super) fn a_generic_entity_modifier_the_service_refuses(stmt: &r::Statement) -> Result<()> {
    let Some(written) = written(stmt) else {
        return Ok(());
    };
    let Some(modifier) = written.modifier else {
        return Ok(());
    };
    modifier_refusal(written.entity, modifier).map_or(Ok(()), refuse)
}

pub(super) fn an_alter_the_entity_grammar_takes_only_one_action_for(
    stmt: &r::Statement,
) -> Result<()> {
    let r::Statement::AlterEntity(alter) = stmt else {
        return Ok(());
    };
    let Some(entity) = Entity::of(&alter.entity_type) else {
        return Ok(());
    };
    if entity.alter_actions() != AlterActions::OwnGrammar || alter.alter_action_list.len() == 1 {
        return Ok(());
    }
    refuse(format!(
        "ALTER {} statements accept and require exactly one action which must be SET OPTIONS.",
        entity.written()
    ))
}

pub(super) fn a_generic_entity_name_the_service_refuses(stmt: &r::Statement) -> Result<()> {
    let Some(written) = written(stmt) else {
        return Ok(());
    };
    name_refusal(written.entity, written.name_path).map_or(Ok(()), refuse)
}

#[cfg(test)]
mod tests {
    use crate::catalog::SimpleCatalog;

    fn refusal(sql: &str) -> String {
        crate::analyze(sql, &SimpleCatalog::new())
            .expect_err("should be refused")
            .bigquery_string()
    }

    #[test]
    fn a_modifier_the_entity_lacks_answers_before_its_name_shape_is_read() {
        assert_eq!(
            refusal("CREATE OR REPLACE RESERVATION admin_res_bare OPTIONS (slot_capacity = 100)"),
            "CREATE OR REPLACE RESERVATION is not supported"
        );
        assert_eq!(
            refusal("CREATE CAPACITY IF NOT EXISTS admin_cap_bare OPTIONS (slot_count = 100)"),
            "CREATE CAPACITY IF NOT EXISTS is not supported"
        );
    }

    #[test]
    fn a_verb_the_entity_lacks_answers_before_its_modifier_is_read() {
        assert_eq!(
            refusal("ALTER ASSIGNMENT IF EXISTS admin_assign_bare SET OPTIONS (a = 'b')"),
            "ALTER ASSIGNMENT is not supported"
        );
    }

    #[test]
    fn an_option_value_that_is_not_constant_answers_before_the_name_shape() {
        assert_eq!(
            refusal("CREATE RESERVATION admin_res_bare OPTIONS (slot_capacity = (SELECT 100))"),
            "Expected constant expression but found unsupported statement or clause; failed to \
             evaluate 'slot_capacity' in Create Reservation OPTIONS"
        );
    }

    #[test]
    fn a_positioned_refusal_answers_before_every_unpositioned_one() {
        assert_eq!(
            refusal("ALTER RESERVATION IF EXISTS `p.region-us.r` RENAME TO x"),
            "ALTER RESERVATION only supports SET OPTIONS operation at [1:45]"
        );
        assert_eq!(
            refusal("CREATE BI_CAPACITY admin_bi_bare OPTIONS (size_gb = 250)"),
            "CREATE BI_CAPACITY is not supported at [1:1]"
        );
    }

    #[test]
    fn a_drop_reads_the_same_name_shape_a_create_does() {
        assert_eq!(
            refusal("DROP RESERVATION admin_res_bare"),
            "Reservation name must be in the format: [<project_id>.]region-<location>.\
             <reservation_id>"
        );
    }
}

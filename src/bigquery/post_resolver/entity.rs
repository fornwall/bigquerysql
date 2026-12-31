use super::*;
use crate::ascii::AsciiCase as _;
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
    let entity = Entity::of(entity_type).expect("the parser accepts only known entities");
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
            entity_options(&create.option_list, entity.create_options, values)?;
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
                entity_options(option_list, entity.alter_options, values)?;
            }
            r::AlterAction::SetAs {
                body: r::Value::String(_),
            } => reject!("Loading JSON failed with error: unexpected EOF"),
            _ => {}
        }
    }
    Ok(())
}

/// Checks each option of `CREATE` or `ALTER`, and those that the entity takes only together.
fn entity_options(
    options: &[r::ResolvedOption],
    target: OptionTarget,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    if matches!(
        target,
        OptionTarget::CreateDataPolicy | OptionTarget::AlterDataPolicy
    ) {
        return data_policy_options(options, target, values);
    }
    if target != OptionTarget::AlterReservation {
        return values.check_plain_options(options, target);
    }
    let options = values.check_options(options, &target.into())?;
    if options.is_given("failover_mode") && !options.is_given("is_primary") {
        reject!(
            "To fail over a reservation, is_primary should be set to true when specifying the \
             failover_mode."
        );
    }
    Ok(())
}

fn data_policy_options(
    options: &[r::ResolvedOption],
    target: OptionTarget,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    const UNSPECIFIED: &str = "DATA_POLICY_TYPE_UNSPECIFIED";
    let set = values.check_options(options, &target.into())?;
    let names_type = has_option(options, "data_policy_type");
    let policy_type = match set.string("data_policy_type") {
        Some(policy_type) => &*policy_type.to_upper(),
        None if names_type || target == OptionTarget::AlterDataPolicy => UNSPECIFIED,
        None => "RAW_DATA_ACCESS_POLICY",
    };
    if names_type && ["COLUMN_LEVEL_SECURITY_POLICY", UNSPECIFIED].contains(&policy_type) {
        reject!("Data policy type '{policy_type}' is not supported.");
    }
    if policy_type == "DATA_MASKING_POLICY" {
        if set.string("masking_expression").is_none_or(str::is_empty) {
            reject!("'masking_expression' must be specified with a non empty value.");
        }
    } else if has_option(options, "masking_expression") {
        reject!("Data policy of type {policy_type} does not allow 'masking_expression'.");
    }
    Ok(())
}

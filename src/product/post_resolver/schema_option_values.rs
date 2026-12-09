use super::option_constant_expression::literal_of;
use super::*;
use crate::product::option_setting::{
    OptionList, invalid_option_value, names_a_storage_billing_model,
};

const MILLISECONDS_PER_DAY: f64 = 86_400_000.0;
const SHORTEST_TABLE_EXPIRATION_MILLISECONDS: f64 = 3_600_000.0;
const TIME_TRAVEL_HOURS: std::ops::RangeInclusive<i64> = 48..=168;
const TIME_TRAVEL_HOURS_STEP: i64 = 24;
const OPTIONS_CREATE_SCHEMA_REJECTS: [&str; 3] =
    ["primary_replica", "replica_kms_key", "failover_reservation"];
const EXPIRATIONS: [&str; 2] = [
    "default_table_expiration_days",
    "default_partition_expiration_days",
];

pub(super) fn rejected_setting(option: &r::ResolvedOption) -> Result<()> {
    let names_a_value: fn(&str) -> bool = match crate::ascii::lower(&option.name).as_str() {
        "default_rounding_mode" => {
            |written| crate::column_schema::RoundingMode::from_name(written).is_some()
        }
        "storage_billing_model" => names_a_storage_billing_model,
        _ => return Ok(()),
    };
    match literal_of(&option.value) {
        Some(r::Value::Null) => Ok(()),
        Some(r::Value::String(written)) if names_a_value(written) => Ok(()),
        Some(r::Value::String(written)) => reject(invalid_option_value(
            written,
            &option.name,
            OptionList::Schema,
        )),
        _ => Err(unevaluated(&option.name)),
    }
}

pub(super) fn rejected_create_schema_option(options: &[r::ResolvedOption]) -> Result<()> {
    match OPTIONS_CREATE_SCHEMA_REJECTS
        .iter()
        .find(|name| has_option(options, name))
    {
        Some(name) => reject(format!("CREATE SCHEMA does not support the option: {name}")),
        None => Ok(()),
    }
}

pub(super) fn schema_expirations_are_positive(
    stmt: &mut r::Statement,
    values: &mut option_constant_expression::OptionValueChecker<'_>,
) -> Result<()> {
    let (site, lists): (_, Vec<_>) = match stmt {
        r::Statement::CreateSchema(schema) => (ListSite::Schema, vec![&mut schema.option_list]),
        r::Statement::AlterObject(alter) if alter.object == r::AlterObject::Schema => (
            ListSite::AlterSchema,
            alter
                .alter_action_list
                .iter_mut()
                .filter_map(|action| match action {
                    r::AlterAction::SetOptions { option_list } => Some(option_list),
                    _ => None,
                })
                .collect(),
        ),
        _ => return Ok(()),
    };
    let mut unevaluated_option = None;
    for option in lists.into_iter().flatten() {
        if !EXPIRATIONS
            .iter()
            .any(|name| option.name.eq_ignore_ascii_case(name))
        {
            continue;
        }
        if option.name.eq_ignore_ascii_case(EXPIRATIONS[0])
            && literal_of(&option.value).is_none()
            && let Some(value) = values
                .value(option, &site)?
                .map(std::borrow::Cow::into_owned)
        {
            option.set_evaluated_value(value);
        }
        match literal_of(&option.value) {
            Some(r::Value::Null) => {}
            Some(r::Value::Float64(days)) if *days > 0.0 => {}
            Some(r::Value::Float64(_)) => {
                return reject(
                    "default_partition_expiration_days value in OPTIONS must be positive",
                );
            }
            _ => unevaluated_option = unevaluated_option.or(Some(option.name.as_str())),
        }
    }
    unevaluated_option.map_or(Ok(()), |name| Err(unevaluated(name)))
}

/// A created schema's too short table expiration is rejected before its labels, an altered
/// schema's after them; both before the time travel window.
pub(super) fn schema_table_expiration_labels_then_time_travel(
    stmt: &r::Statement,
    values: &mut option_constant_expression::OptionValueChecker<'_>,
) -> Result<()> {
    let Some((site, options)) = schema_options(stmt) else {
        return Ok(());
    };
    let labels = |values: &mut option_constant_expression::OptionValueChecker<'_>| {
        super::labels::label_values(options.iter().copied(), &site, values)
    };
    if matches!(site, ListSite::AlterSchema) {
        labels(values)?;
    }
    if let Some(days) = option_named(&options, EXPIRATIONS[0])
        && let Some(r::Value::Float64(days)) = literal_of(&days.value)
        && days * MILLISECONDS_PER_DAY < SHORTEST_TABLE_EXPIRATION_MILLISECONDS
    {
        return reject("Table expiration is less than 3600000ms");
    }
    if matches!(site, ListSite::Schema) {
        labels(values)?;
    }
    let Some(hours) = option_named(&options, "max_time_travel_hours") else {
        return Ok(());
    };
    match literal_of(&hours.value) {
        Some(r::Value::Null) => Ok(()),
        Some(r::Value::Int64(hours)) if !TIME_TRAVEL_HOURS.contains(hours) => reject(format!(
            "Invalid max_time_travel_hours: The provided value \"{hours}\" is outside the \
             allowed range. Please use a value between \"{}\" and \"{}\", in multiples of \
             {TIME_TRAVEL_HOURS_STEP}.",
            TIME_TRAVEL_HOURS.start(),
            TIME_TRAVEL_HOURS.end(),
        )),
        Some(r::Value::Int64(hours)) if hours % TIME_TRAVEL_HOURS_STEP != 0 => reject(format!(
            "Invalid max_time_travel_hours: \"{hours}\" has to be multiple of \
             {TIME_TRAVEL_HOURS_STEP}."
        )),
        Some(r::Value::Int64(_)) => Ok(()),
        _ => Err(unevaluated(&hours.name)),
    }
}

fn unevaluated(name: &str) -> Error {
    Error::unsupported(format!(
        "a computed `{name}` in schema OPTIONS, whose value decides a refusal this analysis \
         cannot evaluate"
    ))
}

fn schema_options(stmt: &r::Statement) -> Option<(ListSite<'static>, Vec<&r::ResolvedOption>)> {
    match stmt {
        r::Statement::CreateSchema(schema) => {
            Some((ListSite::Schema, schema.option_list.iter().collect()))
        }
        r::Statement::AlterObject(alter) if alter.object == r::AlterObject::Schema => Some((
            ListSite::AlterSchema,
            alter
                .alter_action_list
                .iter()
                .filter_map(set_options_list)
                .flatten()
                .collect(),
        )),
        _ => None,
    }
}

fn option_named<'a>(
    options: &[&'a r::ResolvedOption],
    name: &str,
) -> Option<&'a r::ResolvedOption> {
    options
        .iter()
        .find(|option| option.name.eq_ignore_ascii_case(name))
        .copied()
}

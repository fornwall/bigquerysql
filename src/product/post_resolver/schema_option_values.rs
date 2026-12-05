use super::option_constant_expression::literal_of;
use super::*;
use crate::product::option_setting::{
    OptionList, invalid_option_value, names_a_storage_billing_model,
};

const MILLISECONDS_PER_DAY: f64 = 86_400_000.0;
const SHORTEST_TABLE_EXPIRATION_MILLISECONDS: f64 = 3_600_000.0;
const TIME_TRAVEL_HOURS: std::ops::RangeInclusive<i64> = 48..=168;
const TIME_TRAVEL_HOURS_STEP: i64 = 24;
const OPTIONS_CREATE_SCHEMA_REFUSES: [&str; 3] =
    ["primary_replica", "replica_kms_key", "failover_reservation"];
const EXPIRATIONS: [&str; 2] = [
    "default_table_expiration_days",
    "default_partition_expiration_days",
];

pub(super) fn refused_setting(option: &r::ResolvedOption) -> Result<()> {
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
        Some(r::Value::String(written)) => refuse(invalid_option_value(
            written,
            &option.name,
            OptionList::Schema,
        )),
        _ => Err(unevaluated(&option.name)),
    }
}

pub(super) fn refused_create_schema_option(options: &[r::ResolvedOption]) -> Result<()> {
    match OPTIONS_CREATE_SCHEMA_REFUSES
        .iter()
        .find(|name| names_it(options, name))
    {
        Some(name) => refuse(format!("CREATE SCHEMA does not support the option: {name}")),
        None => Ok(()),
    }
}

pub(super) fn schema_expirations_are_positive(
    stmt: &mut r::Statement,
    values: &mut option_constant_expression::OptionValueJudge<'_>,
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
                return refuse(
                    "default_partition_expiration_days value in OPTIONS must be positive",
                );
            }
            _ => unevaluated_option = unevaluated_option.or(Some(option.name.as_str())),
        }
    }
    unevaluated_option.map_or(Ok(()), |name| Err(unevaluated(name)))
}

pub(super) fn schema_table_expiration_then_time_travel(stmt: &r::Statement) -> Result<()> {
    let Some(options) = schema_options(stmt) else {
        return Ok(());
    };
    if let Some(days) = option_named(&options, EXPIRATIONS[0])
        && let Some(r::Value::Float64(days)) = literal_of(&days.value)
        && days * MILLISECONDS_PER_DAY < SHORTEST_TABLE_EXPIRATION_MILLISECONDS
    {
        return refuse("Table expiration is less than 3600000ms");
    }
    let Some(hours) = option_named(&options, "max_time_travel_hours") else {
        return Ok(());
    };
    labels(&options)?;
    match literal_of(&hours.value) {
        Some(r::Value::Null) => Ok(()),
        Some(r::Value::Int64(hours)) if !TIME_TRAVEL_HOURS.contains(hours) => refuse(format!(
            "Invalid max_time_travel_hours: The provided value \"{hours}\" is outside the \
             allowed range. Please use a value between \"{}\" and \"{}\", in multiples of \
             {TIME_TRAVEL_HOURS_STEP}.",
            TIME_TRAVEL_HOURS.start(),
            TIME_TRAVEL_HOURS.end(),
        )),
        Some(r::Value::Int64(hours)) if hours % TIME_TRAVEL_HOURS_STEP != 0 => refuse(format!(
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

fn schema_options(stmt: &r::Statement) -> Option<Vec<&r::ResolvedOption>> {
    match stmt {
        r::Statement::CreateSchema(schema) => Some(schema.option_list.iter().collect()),
        r::Statement::AlterObject(alter) if alter.object == r::AlterObject::Schema => Some(
            alter
                .alter_action_list
                .iter()
                .filter_map(set_options_list)
                .flatten()
                .collect(),
        ),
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

fn labels(options: &[&r::ResolvedOption]) -> Result<()> {
    let Some(labels) = option_named(options, "labels") else {
        return Ok(());
    };
    let pairs = match literal_of(&labels.value) {
        Some(r::Value::Null) => return Ok(()),
        Some(r::Value::Array(pairs)) => pairs
            .iter()
            .map(|pair| match pair {
                r::Value::Struct(fields) => match &fields[..] {
                    [r::Value::String(key), r::Value::String(value)] => {
                        Some((key.as_str(), value.as_str()))
                    }
                    _ => None,
                },
                _ => None,
            })
            .collect::<Option<Vec<_>>>(),
        _ => None,
    };
    match pairs.map(crate::service::resource::validate_labels) {
        Some(Ok(())) => Ok(()),
        Some(Err(message)) => refuse(message),
        None => Err(unevaluated(&labels.name)),
    }
}

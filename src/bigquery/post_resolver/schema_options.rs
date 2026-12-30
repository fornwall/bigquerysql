use super::option_values::{OptionValueChecker, check_options};
use super::*;
use crate::bigquery::ddl_option::OptionTarget;
use crate::bigquery::option_setting::unevaluated_option;

const MILLISECONDS_PER_DAY: f64 = 86_400_000.0;
const SHORTEST_TABLE_EXPIRATION_MILLISECONDS: f64 = 3_600_000.0;
pub(super) const TIME_TRAVEL_HOURS: std::ops::RangeInclusive<i64> = 48..=168;
pub(super) const TIME_TRAVEL_HOURS_STEP: i64 = 24;
const UNSUPPORTED_CREATE_OPTIONS: [&str; 3] =
    ["primary_replica", "replica_kms_key", "failover_reservation"];
/// The options whose value decides whether BigQuery accepts the statement.
const VALUES_WITH_RULES: [&str; 4] = [
    "default_table_expiration_days",
    "default_partition_expiration_days",
    "max_time_travel_hours",
    "storage_billing_model",
];
const EXPIRATIONS: [&str; 2] = [
    "default_table_expiration_days",
    "default_partition_expiration_days",
];

/// Evaluates and judges the options of a dataset one after the other, and puts the values in the
/// place of their expressions for the rules that follow.
pub(super) fn evaluate_options(
    options: &mut [r::ResolvedOption],
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    let list = OptionTarget::Schema.into();
    let mut evaluated = Vec::new();
    check_options(options, &list, &mut |declared, option| {
        match values.valid_value(declared, option, &list)? {
            Some(Cow::Owned(value)) => evaluated.push((declared.name, value)),
            None if VALUES_WITH_RULES.contains(&declared.name) => return Err(unevaluated_option()),
            Some(Cow::Borrowed(_)) | None => {}
        }
        Ok(())
    })?;
    for (name, value) in evaluated {
        let mut options = options.iter_mut();
        if let Some(option) = options.find(|option| option.name.eq_ignore_case(name)) {
            option.set_evaluated_value(value);
        }
    }
    Ok(())
}

pub(super) fn not_for_a_new_schema(options: &[r::ResolvedOption]) -> Result<()> {
    let mut unsupported = UNSUPPORTED_CREATE_OPTIONS.iter();
    let unsupported = unsupported.find(|name| has_option(options, name));
    reject_if(unsupported.map(|name| format!("CREATE SCHEMA does not support the option: {name}")))
}

pub(super) fn expirations_are_positive(options: &[r::ResolvedOption]) -> Result<()> {
    for name in EXPIRATIONS {
        match named_option(options, name).and_then(|option| option.value.as_literal()) {
            Some(r::Value::Float64(days)) if *days > 0.0 => {}
            Some(r::Value::Float64(_)) => {
                reject!("default_partition_expiration_days value in OPTIONS must be positive");
            }
            _ => {}
        }
    }
    Ok(())
}

pub(super) fn altered_schema(
    actions: &[r::AlterAction],
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    for action in actions {
        if let r::AlterAction::SetCollate { collation_name } = action {
            super::collation::supported(collation_name)?;
        }
    }
    // `alter::action_after_set_options` allows one SET OPTIONS action at most.
    if let Some(options) = actions.iter().find_map(set_options_list) {
        expiration_labels_then_time_travel(options, values)?;
    }
    for action in actions {
        if let r::AlterAction::AddReplica { option_list, .. } = action {
            added_replica(option_list, values)?;
        }
    }
    Ok(())
}

fn added_replica(options: &[r::ResolvedOption], values: &mut OptionValueChecker<'_>) -> Result<()> {
    if options.is_empty() {
        reject!("Invalid REPLICA location ''");
    }
    let target = OptionTarget::Replica;
    option_values::constant_options(options, target)?;
    let is_empty = match named_option(options, "location") {
        Some(location) => values
            .value(location, &target.into())?
            .is_some_and(|location| {
                matches!(&*location, r::Value::Null)
                    || matches!(&*location, r::Value::String(location) if location.is_empty())
            }),
        None => true,
    };
    if is_empty {
        reject!("REPLICA OPTION 'location' cannot be set to NULL or empty.");
    }
    Ok(())
}

pub(super) fn expiration_labels_then_time_travel(
    options: &[r::ResolvedOption],
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    if let Some(days) = named_option(options, EXPIRATIONS[0])
        && let Some(r::Value::Float64(days)) = days.value.as_literal()
        && days * MILLISECONDS_PER_DAY < SHORTEST_TABLE_EXPIRATION_MILLISECONDS
    {
        reject!("Table expiration is less than 3600000ms");
    }
    super::labels::label_values(options, OptionTarget::Schema, values)?;
    let Some(hours) = named_option(options, "max_time_travel_hours") else {
        return Ok(());
    };
    match hours.value.as_literal() {
        Some(r::Value::Int64(hours)) if !TIME_TRAVEL_HOURS.contains(hours) => Err(invalid!(
            "Invalid max_time_travel_hours: The provided value \"{hours}\" is outside the allowed \
             range. Please use a value between \"{}\" and \"{}\", in multiples of \
             {TIME_TRAVEL_HOURS_STEP}.",
            TIME_TRAVEL_HOURS.start(),
            TIME_TRAVEL_HOURS.end()
        )),
        Some(r::Value::Int64(hours)) if hours % TIME_TRAVEL_HOURS_STEP != 0 => Err(invalid!(
            "Invalid max_time_travel_hours: \"{hours}\" has to be multiple of \
             {TIME_TRAVEL_HOURS_STEP}."
        )),
        _ => Ok(()),
    }
}

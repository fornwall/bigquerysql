use super::*;
use crate::bigquery::option_setting::OptionValues;

const MILLISECONDS_PER_DAY: f64 = 86_400_000.0;
const SHORTEST_TABLE_EXPIRATION_MILLISECONDS: f64 = 3_600_000.0;
pub(super) const TIME_TRAVEL_HOURS: std::ops::RangeInclusive<i64> = 48..=168;
pub(super) const TIME_TRAVEL_HOURS_STEP: i64 = 24;

pub(super) fn created_schema(
    schema: &r::CreateSchemaStmt,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    let options = values.check_options(&schema.option_list, &OptionTarget::Schema.into())?;
    let refused = ["primary_replica", "replica_kms_key", "failover_reservation"];
    if let Some(name) = refused.into_iter().find(|name| options.is_given(name)) {
        reject!("CREATE SCHEMA does not support the option: {name}");
    }
    expirations_are_positive(&options)?;
    collation::supported(schema.collation_name.as_deref())?;
    shortest_table_expiration(&options)?;
    labels::valid_labels(options.value("labels"))?;
    time_travel(&options)
}

pub(super) fn expirations_are_positive(options: &OptionValues<'_>) -> Result<()> {
    for name in [
        "default_table_expiration_days",
        "default_partition_expiration_days",
    ] {
        if option_values::is_no_positive_float(options.value(name)) {
            reject!("default_partition_expiration_days value in OPTIONS must be positive");
        }
    }
    Ok(())
}

pub(super) fn altered_schema(
    actions: &[r::AlterAction],
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    // `alter::action_after_set_options` allows one SET OPTIONS action at most.
    if let Some(list) = actions.iter().find_map(set_options_list) {
        let options = values.check_options(list, &OptionTarget::Schema.into())?;
        if has_option(list, "primary_replica")
            && options.string("primary_replica").is_none_or(str::is_empty)
        {
            reject!("ALTER SCHEMA OPTION 'primary_replica' cannot be set to NULL or empty.");
        }
        labels::valid_labels(options.value("labels"))?;
        time_travel(&options)?;
        shortest_table_expiration(&options)?;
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
        return reject_value("Invalid REPLICA location ''");
    }
    let target = OptionTarget::Replica;
    let options = values.check_options(options, &target.into())?;
    if !options.is_given("location") || options.string("location") == Some("") {
        reject!("REPLICA OPTION 'location' cannot be set to NULL or empty.");
    }
    Ok(())
}

fn shortest_table_expiration(options: &OptionValues<'_>) -> Result<()> {
    if let Some(r::Value::Float64(days)) = options.value("default_table_expiration_days")
        && days * MILLISECONDS_PER_DAY < SHORTEST_TABLE_EXPIRATION_MILLISECONDS
    {
        return reject_value("Table expiration is less than 3600000ms");
    }
    Ok(())
}

fn time_travel(options: &OptionValues<'_>) -> Result<()> {
    let Some(r::Value::Int64(hours)) = options.value("max_time_travel_hours") else {
        return Ok(());
    };
    if !TIME_TRAVEL_HOURS.contains(hours) {
        return reject_value(format!(
            "Invalid max_time_travel_hours: The provided value \"{hours}\" is outside the allowed \
             range. Please use a value between \"{}\" and \"{}\", in multiples of \
             {TIME_TRAVEL_HOURS_STEP}.",
            TIME_TRAVEL_HOURS.start(),
            TIME_TRAVEL_HOURS.end()
        ));
    }
    if hours % TIME_TRAVEL_HOURS_STEP != 0 {
        return reject_value(format!(
            "Invalid max_time_travel_hours: \"{hours}\" has to be multiple of \
             {TIME_TRAVEL_HOURS_STEP}."
        ));
    }
    Ok(())
}

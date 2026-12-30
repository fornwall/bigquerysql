//! The options of `ALTER PROJECT` and `ALTER ORGANIZATION`: the defaults of one region, such as
//! `region-us.default_time_zone`, or of all regions.

use super::option_values::OptionsClause;
use super::schema_options::{TIME_TRAVEL_HOURS, TIME_TRAVEL_HOURS_STEP};
use super::*;
use crate::analyzer::is_untyped_null;
use crate::bigquery::ddl_option::is_one_of;
use crate::bigquery::entity::Entity;
use crate::bigquery::file_options::is_time_zone_name;
use crate::bigquery::resource::crypto_key_location;
use crate::resolved::Value;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Takes {
    Bool,
    Int32,
    Int64,
    String,
    Strings,
    /// A string literal that is one of these names, in any case, for the type that errors name.
    Name(&'static str, &'static str),
}

use Takes as T;

/// The one option for all regions.
const DEFAULT_LOCATION: &str = "default_location";

/// The option that a statement sets alone.
const RESERVATION_FAIRNESS: &str = "enable_reservation_based_fairness";

/// The options in the order in which BigQuery validates their values.
const OPTIONS: [(&str, Takes); 25] = [
    ("default_kms_key_name", T::String),
    ("default_time_zone", T::String),
    ("default_query_job_timeout_ms", T::Int64),
    ("default_max_time_travel_hours", T::Int32),
    ("default_interactive_query_queue_timeout_ms", T::Int64),
    ("default_batch_query_queue_timeout_ms", T::Int64),
    ("default_query_optimizer_options", T::String),
    ("default_cloud_resource_connection_id", T::String),
    (
        "default_column_name_character_map",
        T::Name("ColumnNameCharacterMap", "STRICT V1 V2"),
    ),
    (
        "default_sql_dialect_option",
        T::Name(
            "SQLDialectOption",
            "default_legacy_sql default_google_sql only_google_sql",
        ),
    ),
    (
        "default_storage_billing_model",
        T::Name("StorageBillingModel", "LOGICAL PHYSICAL"),
    ),
    ("query_runtime", T::Name("QueryRuntime", "ADVANCED")),
    (
        "reservation_attribution_mode",
        T::Name(
            "ReservationAttributionMode",
            "RESERVATION_ATTRIBUTION_MODE_PROJECT_LEVEL \
             RESERVATION_ATTRIBUTION_MODE_NO_ATTRIBUTION",
        ),
    ),
    (
        "reservation_override_mode",
        T::Name(
            "BigQueryConfig.ReservationOverrideMode",
            "ALLOW_ANY_OVERRIDE DENY_OVERRIDE_TO_NONE DENY_ANY_OVERRIDE",
        ),
    ),
    (
        "reusable_column_aliases_mode",
        T::Name("BigQueryConfig.ReusableColumnAliasesMode", "ON OFF"),
    ),
    ("default_data_policy_projects", T::Strings),
    ("preflight_fluid_autoscaling_reservations", T::Strings),
    ("disable_on_demand_billing", T::Bool),
    ("enable_fine_grained_dataset_acls_option", T::Bool),
    ("enable_global_queries_data_access", T::Bool),
    ("enable_global_queries_execution", T::Bool),
    ("enable_info_schema_storage", T::Bool),
    ("exclude_biglake_in_datasets_list", T::Bool),
    (RESERVATION_FAIRNESS, T::Bool),
    (DEFAULT_LOCATION, T::String),
];

impl Takes {
    fn takes(self, expr: &r::Expr) -> bool {
        match (self, expr.ty()) {
            (T::Bool, Type::Bool) | (T::Int32 | T::Int64, Type::Int64) => true,
            (T::String, Type::String) => true,
            (T::Strings, Type::Array(element)) => matches!(**element, Type::String),
            (T::Name(..), Type::String) => expr.as_literal().is_some(),
            _ => is_untyped_null(expr),
        }
    }

    fn type_name(self) -> String {
        match self {
            T::Bool => "BOOL".into(),
            T::Int32 => "INT32".into(),
            T::Int64 => "INT64".into(),
            T::String => "STRING".into(),
            T::Strings => "ARRAY<STRING>".into(),
            T::Name(name, _) => format!("google.cloud.bigquery.projectconfig.v1alpha1.{name}"),
        }
    }
}

struct Setting<'a> {
    /// The region without its prefix, or `None` for a default of all regions.
    region: Option<&'a str>,
    name: &'static str,
    takes: Takes,
}

/// Checks the options that a statement sets on `entity`: one after another, then their regions, and
/// last the values that have the form of theirs. A region or a location that does not exist is not
/// refused, which takes the names of all.
pub(super) fn altered_defaults(
    entity: &Entity,
    options: &[r::ResolvedOption],
    values: &mut OptionValueChecker<'_>,
    time_zones: Option<&dyn crate::TimeZoneOffsets>,
) -> Result<()> {
    let list = OptionsClause::from(entity.alter_options);
    let mut settings: Vec<(Setting<'_>, _)> = Vec::new();
    for option in options {
        list.constant_value(option)?;
        let value = values.value(option, &list)?;
        let unqualified = option.name.rsplit('.').next();
        if options.len() > 1 && unqualified.is_some_and(|n| n.eq_ignore_case(RESERVATION_FAIRNESS))
        {
            reject!(
                "You cannot set {RESERVATION_FAIRNESS} with other options. Please use a separate \
                 query to set the other options."
            );
        }
        let setting = named(entity, &option.name)?;
        let (name, takes) = (setting.name, setting.takes);
        if !takes.takes(&option.value) {
            reject!(
                "Option {name} value has type {} which cannot be coerced to expected type {}",
                option.value.ty(),
                takes.type_name()
            );
        }
        if let Some(value) = &value {
            settable(entity, &setting, value)?;
        }
        if settings.iter().any(|(earlier, _)| earlier.name == name) {
            reject!("Duplicate option '{name}'");
        }
        settings.push((setting, value));
    }
    one_region(entity, &settings)?;
    let evaluated = || {
        let settings = settings.iter();
        settings.filter_map(|(setting, value)| Some((setting, value.as_deref()?)))
    };
    for (Setting { name, takes, .. }, value) in evaluated() {
        let list = entity.alter_options.list_name();
        match (takes, value) {
            (T::Name(_, names), Value::String(value)) if !is_one_of(names, value) => {
                reject!("'{value}' is not a valid value; failed to set '{name}' in {list}");
            }
            (T::Strings, Value::Array(values)) if values.contains(&Value::Null) => {
                reject!("NULL elements are not allowed; failed to set '{name}' in {list}");
            }
            _ => {}
        }
    }
    for (name, _) in OPTIONS {
        if let Some((setting, value)) = evaluated().find(|(setting, _)| setting.name == name)
            && let Some(error) = invalid_value(setting, value, time_zones)
        {
            reject!("Expression specified for '{name}' failed validation: {error}");
        }
    }
    Ok(())
}

fn named<'a>(entity: &Entity, written: &'a str) -> Result<Setting<'a>> {
    let noun = entity.sql.to_lower();
    let (qualifier, name) = match written.split_once('.') {
        Some((_, name)) if name.contains('.') => reject!(
            "{written} contains too many periods. Valid {noun} option names contain zero or one \
             periods."
        ),
        Some((qualifier, name)) => (Some(qualifier), name.to_lower()),
        None => (None, written.to_lower()),
    };
    let Some(&(name, takes)) = OPTIONS.iter().find(|(known, _)| **known == *name) else {
        reject!("{name} is not a valid option for ALTER {}", entity.sql);
    };
    let region = qualifier.and_then(|qualifier| {
        let (prefix, region) = qualifier.split_at_checked("region-".len())?;
        prefix.eq_ignore_case("region-").then_some(region)
    });
    let is_global = name == DEFAULT_LOCATION;
    match (qualifier, region) {
        (Some(_), Some(_)) if is_global => {
            reject!("{name} is a global {noun} option and cannot be set on an individual region")
        }
        (Some(_), None) if is_global => {
            reject!("{name} is a global {noun} option and cannot be qualified")
        }
        (None, _) if !is_global => reject!(
            "{name} is a regional {noun} option and must be backtick-enclosed and preceded by a \
             region qualifier (i.e. `region-<region_name>.{name}`)"
        ),
        (Some(_), None) => reject!("Location must be in the format: region-<region_name>."),
        _ => Ok(Setting {
            region,
            name,
            takes,
        }),
    }
}

/// Checks that `value` is one that the option may be set to at all, which precedes the other
/// options.
fn settable(entity: &Entity, setting: &Setting<'_>, value: &Value) -> Result<()> {
    let name = setting.name;
    let refused = match (setting.takes, value) {
        (T::Int32, Value::Int64(value)) if i32::try_from(*value).is_err() => {
            reject!("Option {name} value of type INT32 is out of range.")
        }
        (_, Value::Int64(0)) => Some("0"),
        (_, Value::String(text)) if text.is_empty() => Some("the empty string"),
        (T::Name(_, names), Value::String(text))
            if name.starts_with("default_") && !is_one_of(names, text) =>
        {
            Some(&**text)
        }
        _ => None,
    };
    if let Some(refused) = refused {
        let mut noun = entity.sql.to_ascii_lowercase();
        noun[..1].make_ascii_uppercase();
        reject!(
            "Error parsing value of {name}. {noun} options may not be set to {refused}. To clear \
             {name} (restore default behavior) set it to NULL."
        );
    }
    let is_of_an_id = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-');
    if name == "default_cloud_resource_connection_id"
        && matches!(value, Value::String(id) if !id.chars().all(is_of_an_id))
    {
        reject!(
            "Error parsing value of {name}. {name} option can only be set to a string containing \
             alphanumeric characters, underscores, or dashes."
        );
    }
    Ok(())
}

fn one_region<V>(entity: &Entity, settings: &[(Setting<'_>, V)]) -> Result<()> {
    let region = settings.first().and_then(|(first, _)| first.region);
    for (setting, _) in settings {
        match (region, setting.region) {
            (Some(first), Some(other)) if !first.eq_ignore_case(other) => reject!(
                "Only one region is supported per ALTER {} statement",
                entity.sql
            ),
            (Some(_), None) | (None, Some(_)) => reject!(
                "Global and regional options may not both be present in a single ALTER {} statement",
                entity.sql
            ),
            _ => {}
        }
    }
    Ok(())
}

/// Why BigQuery does not take `value`, whose type and form are those of the option.
fn invalid_value(
    setting: &Setting<'_>,
    value: &Value,
    time_zones: Option<&dyn crate::TimeZoneOffsets>,
) -> Option<String> {
    const MINUTE: i64 = 60 * 1000;
    const TWO_DAYS: i64 = 48 * 60 * MINUTE;
    match (setting.name, value) {
        ("default_kms_key_name", Value::String(key)) => {
            let region = setting.region?.to_lower();
            match crypto_key_location(key) {
                Some(location) if location == region => None,
                Some(location) => Some(format!(
                    "Incompatible CryptoKey location. Resource location: {region}, Key location: \
                     {location}"
                )),
                None => Some(format!(
                    "KMS Key should be in the following format: projects/{{project_id}}/locations/\
                     {{location}}/keyRings/{{key_ring_name}}/cryptoKeys/{{key_name}}\nProvided: \
                     {key}"
                )),
            }
        }
        ("default_time_zone", Value::String(zone)) => time_zones
            .is_some_and(|zones| !is_time_zone_name(zone, zones))
            .then(|| format!("Invalid time zone: {zone}")),
        ("default_query_job_timeout_ms", Value::Int64(timeout)) => {
            (!(5 * MINUTE..=TWO_DAYS).contains(timeout)).then(|| {
                format!(
                    "timeout should be between 5 minutes and 48 hours. Invalid timeout: {timeout} \
                     ms"
                )
            })
        }
        ("default_max_time_travel_hours", Value::Int64(hours)) => {
            let problem = if !TIME_TRAVEL_HOURS.contains(hours) {
                "between 48 and 168 hours"
            } else if hours % TIME_TRAVEL_HOURS_STEP != 0 {
                "a multiple of 24"
            } else {
                return None;
            };
            Some(format!(
                "time travel window should be {problem}. Invalid time travel window: {hours} hours"
            ))
        }
        (
            "default_interactive_query_queue_timeout_ms" | "default_batch_query_queue_timeout_ms",
            Value::Int64(timeout),
        ) => (*timeout > TWO_DAYS)
            .then(|| format!("timeout should be less than 48hr. Invalid timeout: {timeout} ms")),
        ("default_query_optimizer_options", Value::String(options)) => {
            options.split(',').find_map(invalid_optimizer_option)
        }
        _ => None,
    }
}

fn invalid_optimizer_option(option: &str) -> Option<String> {
    let named = option.split_once('=');
    Some(match named.filter(|(_, value)| !value.contains('=')) {
        Some(("adaptive", "on" | "off")) => return None,
        Some(("adaptive", value)) => format!(
            "Invalid value for query optimizer option 'adaptive': expected one of {{on, off}}, \
             actual value is '{value}'"
        ),
        Some((name, _)) => {
            format!("Unknown query optimizer option '{name}': must be one or more of {{adaptive}}")
        }
        None => {
            format!("Invalid query optimizer option '{option}': must be of the form name=value")
        }
    })
}

use super::option_values::{OptionValueChecker, incompatible_value};
use super::*;
use crate::bigquery::ddl_option::OptionTarget;

/// The labels a created or altered table, view, materialized view, model or external schema
/// sets. They are checked after the statement's option values, field names and query, and before
/// its clustering, keys and partition count. A clone or copy keeps its source's rules, and a
/// schema's labels are checked at their own place among its option values.
pub(super) fn labels(stmt: &r::Statement, values: &mut OptionValueChecker<'_>) -> Result<()> {
    match labelled_options(stmt) {
        Some((target, options)) => label_values(options, target, values),
        None => Ok(()),
    }
}

/// Checks each `labels` option among `options` as BigQuery checks a resource's labels, after
/// evaluating it. A `NULL` array or element sets no label, and a `NULL` key or value is empty.
/// A computed value the catalog does not evaluate passes, as `values` records. BigQuery
/// reports a rejected label as an invalid value, as it does for labels its API sets.
pub(super) fn label_values(
    options: &[r::ResolvedOption],
    target: OptionTarget,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    for option in options {
        if !option.name.eq_ignore_case("labels") {
            continue;
        }
        if let Some(value) = values.value(option, &target.into())? {
            crate::bigquery::resource::validate_labels(label_pairs(&value)?)
                .map_err(|error| Error::invalid_option_value(None, error))?;
        }
    }
    Ok(())
}

fn label_pairs(labels: &r::Value) -> Result<Vec<(&str, &str)>> {
    let elements = match labels {
        r::Value::Null => return Ok(Vec::new()),
        r::Value::Array(elements) => elements,
        _ => return Err(incompatible_value()),
    };
    elements
        .iter()
        .filter(|element| **element != r::Value::Null)
        .map(|element| match element {
            r::Value::Struct(fields) => match &fields[..] {
                [key, value] => Ok((label_text(key)?, label_text(value)?)),
                _ => Err(incompatible_value()),
            },
            _ => Err(incompatible_value()),
        })
        .collect()
}

fn label_text(text: &r::Value) -> Result<&str> {
    match text {
        r::Value::String(text) => Ok(text),
        r::Value::Null => Ok(""),
        _ => Err(incompatible_value()),
    }
}

fn labelled_options(stmt: &r::Statement) -> Option<(OptionTarget, &[r::ResolvedOption])> {
    match stmt {
        r::Statement::CreateTable(create)
            if create.clone_from.is_some() || create.copy_from.is_some() =>
        {
            None
        }
        r::Statement::CreateTable(create) => Some((OptionTarget::Table, &create.base.option_list)),
        r::Statement::CreateTableAsSelect(create) => {
            Some((OptionTarget::Table, &create.base.option_list))
        }
        r::Statement::LoadData(load) => Some((OptionTarget::LoadDataTable, &load.base.option_list)),
        r::Statement::CreateView(view) => Some((OptionTarget::View, &view.base.option_list)),
        r::Statement::CreateMaterializedView(view) => {
            Some((OptionTarget::MaterializedView, &view.base.option_list))
        }
        r::Statement::CreateExternalSchema(create) => {
            Some((OptionTarget::ExternalSchema, &create.option_list))
        }
        r::Statement::AlterTableSetOptions(alter) => {
            Some((OptionTarget::AlterTableSetOptions, &alter.option_list))
        }
        r::Statement::AlterObject(alter) => {
            let target = match alter.object {
                r::AlterObject::Table | r::AlterObject::Model => OptionTarget::AlterTableSetOptions,
                r::AlterObject::View => OptionTarget::View,
                r::AlterObject::MaterializedView => OptionTarget::AlterMaterializedView,
                r::AlterObject::ExternalSchema => OptionTarget::AlterExternalSchema,
                r::AlterObject::Schema | r::AlterObject::Connection => return None,
            };
            // `alter_object_set_options_order` allows one SET OPTIONS action at most.
            let options = alter.alter_action_list.iter().find_map(set_options_list)?;
            Some((target, options))
        }
        _ => None,
    }
}

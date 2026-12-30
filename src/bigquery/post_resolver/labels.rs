use super::*;
use crate::bigquery::resource::validate_labels;

/// The labels a created or altered table, view, materialized view, model or external schema
/// sets. They are checked after the statement's option values, field names and query, and before
/// its clustering, keys and partition count. A clone or copy keeps its source's rules, and a
/// schema's labels are checked at their own place among its option values.
pub(super) fn labels(stmt: &r::Statement, values: &mut OptionValueChecker<'_>) -> Result<()> {
    let (target, options) = match stmt {
        S::CreateTable(create) if is_clone_or_copy(create) => return Ok(()),
        S::CreateView(view) => (OptionTarget::View, &view.base.option_list[..]),
        S::CreateMaterializedView(view) => {
            (OptionTarget::MaterializedView, &view.base.option_list[..])
        }
        S::CreateExternalSchema(create) => (OptionTarget::ExternalSchema, &create.option_list[..]),
        S::AlterObject(alter) if alter.object == ast::AlterObject::Schema => return Ok(()),
        S::AlterObject(alter) => {
            // `alter::action_after_set_options` allows one SET OPTIONS action at most.
            let options = alter.alter_action_list.iter().find_map(set_options_list);
            let target = OptionTarget::altered(alter.object);
            (target, options.unwrap_or_default())
        }
        _ => match Created::of(stmt) {
            Some(created) if let Some(table) = created.table => {
                (created.option_targets().0, &table.option_list[..])
            }
            _ => return Ok(()),
        },
    };
    label_values(options, target, values)
}

/// Checks the `labels` option among `options` as BigQuery checks a resource's labels, after
/// evaluating it. A `NULL` array or element sets no label, and a `NULL` key or value is empty.
/// A computed value the catalog does not evaluate passes, as `values` records. BigQuery
/// reports a rejected label as an invalid value, as it does for labels its API sets.
pub(super) fn label_values(
    options: &[r::ResolvedOption],
    target: OptionTarget,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    let Some(option) = named_option(options, "labels") else {
        return Ok(());
    };
    match values.value(option, &target.into())? {
        Some(value) => validate_labels(string_pairs(&value)).or_else(reject_value),
        None => Ok(()),
    }
}

/// The pairs in the value of an option such as `labels`.
pub(super) fn string_pairs(labels: &r::Value) -> Vec<(&str, &str)> {
    let labels = match labels {
        r::Value::Array(labels) => &labels[..],
        _ => &[],
    };
    let pairs = labels.iter().filter_map(|label| match label {
        r::Value::Struct(fields) => match &fields[..] {
            [key, value] => Some((text_of(key), text_of(value))),
            _ => None,
        },
        _ => None,
    });
    pairs.collect()
}

fn text_of(text: &r::Value) -> &str {
    match text {
        r::Value::String(text) => text,
        _ => "",
    }
}

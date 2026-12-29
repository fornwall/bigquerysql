use super::option_values::OptionValueChecker;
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
            crate::bigquery::resource::validate_labels(label_pairs(&value))
                .map_err(|error| Error::analysis(AnalysisKind::InvalidValue, error))?;
        }
    }
    Ok(())
}

fn label_pairs(labels: &r::Value) -> Vec<(&str, &str)> {
    let labels = match labels {
        r::Value::Array(labels) => &labels[..],
        _ => &[],
    };
    let pairs = labels.iter().filter_map(|label| match label {
        r::Value::Struct(fields) => match &fields[..] {
            [key, value] => Some((label_text(key), label_text(value))),
            _ => None,
        },
        _ => None,
    });
    pairs.collect()
}

fn label_text(text: &r::Value) -> &str {
    match text {
        r::Value::String(text) => text,
        _ => "",
    }
}

fn labelled_options(stmt: &r::Statement) -> Option<(OptionTarget, &[r::ResolvedOption])> {
    match stmt {
        r::Statement::CreateTable(create)
            if create.clone_from.is_some() || create.copy_from.is_some() =>
        {
            None
        }
        r::Statement::CreateView(view) => Some((OptionTarget::View, &view.base.option_list)),
        r::Statement::CreateMaterializedView(view) => {
            Some((OptionTarget::MaterializedView, &view.base.option_list))
        }
        r::Statement::CreateExternalSchema(create) => {
            Some((OptionTarget::ExternalSchema, &create.option_list))
        }
        r::Statement::AlterObject(alter) => {
            if alter.object == ast::AlterObject::Schema {
                return None;
            }
            // `alter::action_after_set_options` allows one SET OPTIONS action at most.
            let options = alter.alter_action_list.iter().find_map(set_options_list)?;
            Some((OptionTarget::altered(alter.object), options))
        }
        _ => {
            let created = Created::of(stmt)?;
            Some((created.option_targets().0, &created.table?.option_list))
        }
    }
}

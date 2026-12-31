use super::*;
use crate::bigquery::option_setting::string_pairs;
use crate::bigquery::resource::validate_labels;

/// Checks the labels that a created or altered object sets, but not of a clone, a copy or a schema.
pub(super) fn labels(stmt: &r::Statement, values: &mut OptionValueChecker<'_>) -> Result<()> {
    let (target, options) = match stmt {
        S::CreateTable(create) if create.copied_table().is_some() => return Ok(()),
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
    match named_option(options, "labels") {
        Some(option) => valid_labels(values.value(option, &target.into())?.as_deref()),
        None => Ok(()),
    }
}

/// Checks the value of a `labels` option: a `NULL` array or element sets none, a `NULL` part is
/// empty.
pub(super) fn valid_labels(labels: Option<&r::Value>) -> Result<()> {
    let labels = labels.map_or_default(string_pairs);
    validate_labels(labels).or_else(reject_value)
}

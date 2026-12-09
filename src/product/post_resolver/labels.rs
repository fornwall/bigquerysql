use super::option_constant_expression::{OptionValueChecker, incompatible_value};
use super::*;
use crate::product::namespace::Namespace;

/// The labels a created or altered table, view, materialized view, model or external schema
/// sets. They are checked after the statement's option values, field names and query, and before
/// its clustering, keys and partition count. A clone or copy keeps its source's rules, and a
/// schema's labels are checked at their own place among its option values.
pub(super) fn labels(stmt: &r::Statement, values: &mut OptionValueChecker<'_>) -> Result<()> {
    match labelled_options(stmt) {
        Some((site, options)) => label_values(options, &site, values),
        None => Ok(()),
    }
}

/// Checks each `labels` option among `options` as BigQuery checks a resource's labels, after
/// evaluating it. A `NULL` array or element sets no label, and a `NULL` key or value is empty.
/// A computed value the catalog does not evaluate passes, as `values` records. BigQuery
/// reports a rejected label as an invalid value, as it does for labels its API sets.
pub(super) fn label_values<'o>(
    options: impl IntoIterator<Item = &'o r::ResolvedOption>,
    site: &ListSite<'_>,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    for option in options {
        if !option.name.eq_ignore_ascii_case("labels") {
            continue;
        }
        if let Some(value) = values.value(option, site)? {
            crate::product::resource::validate_labels(label_pairs(&value)?)
                .map_err(|rejection| Error::invalid_option_value(None, rejection))?;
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
                [key, value] => Ok((written(key)?, written(value)?)),
                _ => Err(incompatible_value()),
            },
            _ => Err(incompatible_value()),
        })
        .collect()
}

fn written(text: &r::Value) -> Result<&str> {
    match text {
        r::Value::String(text) => Ok(text),
        r::Value::Null => Ok(""),
        _ => Err(incompatible_value()),
    }
}

fn labelled_options(stmt: &r::Statement) -> Option<(ListSite<'static>, &[r::ResolvedOption])> {
    match stmt {
        r::Statement::CreateTable(create)
            if create.clone_from.is_some() || create.copy_from.is_some() =>
        {
            None
        }
        r::Statement::CreateTable(create) => Some((ListSite::Table, &create.base.option_list)),
        r::Statement::CreateTableAsSelect(create) => {
            Some((ListSite::Table, &create.base.option_list))
        }
        r::Statement::LoadData(load) => Some((ListSite::LoadDataTable, &load.base.option_list)),
        r::Statement::CreateView(view) => Some((ListSite::View, &view.base.option_list)),
        r::Statement::CreateMaterializedView(view) => {
            Some((ListSite::MaterializedView, &view.base.option_list))
        }
        r::Statement::CreateExternalSchema(create) => Some((
            ListSite::Namespace(Namespace::CreateExternalSchema),
            &create.option_list,
        )),
        r::Statement::AlterTableSetOptions(alter) => {
            Some((ListSite::AlterTable, &alter.option_list))
        }
        r::Statement::AlterObject(alter) => {
            let site = match alter.object {
                r::AlterObject::Table | r::AlterObject::Model => ListSite::AlterTable,
                r::AlterObject::View => ListSite::View,
                r::AlterObject::MaterializedView => ListSite::AlterMaterializedView,
                r::AlterObject::ExternalSchema => {
                    ListSite::Namespace(Namespace::AlterExternalSchema)
                }
                r::AlterObject::Schema | r::AlterObject::Connection => return None,
            };
            // `alter_object_set_options_order` admits one SET OPTIONS action at most.
            let options = alter.alter_action_list.iter().find_map(set_options_list)?;
            Some((site, options))
        }
        r::Statement::Query(_)
        | r::Statement::Insert(_)
        | r::Statement::Delete(_)
        | r::Statement::Update(_)
        | r::Statement::Merge(_)
        | r::Statement::Truncate(_)
        | r::Statement::CreateExternalTable(_)
        | r::Statement::CreateModel(_)
        | r::Statement::CreateSchema(_)
        | r::Statement::CreateFunction(_)
        | r::Statement::CreateTableFunction(_)
        | r::Statement::CreateProcedure(_)
        | r::Statement::CreateRowAccessPolicy(_)
        | r::Statement::Drop(_)
        | r::Statement::DropFunction(_)
        | r::Statement::DropTableFunction(_)
        | r::Statement::DropMaterializedView(_)
        | r::Statement::CreateSnapshotTable(_)
        | r::Statement::DropSnapshotTable(_)
        | r::Statement::DropRowAccessPolicy(_)
        | r::Statement::CreateEntity(_)
        | r::Statement::AlterEntity(_)
        | r::Statement::CreateIndex(_)
        | r::Statement::AlterIndex(_)
        | r::Statement::DropIndex(_)
        | r::Statement::ExportData(_)
        | r::Statement::ExportModel(_)
        | r::Statement::CreateConnection(_)
        | r::Statement::Undrop(_)
        | r::Statement::CreatePropertyGraph(_)
        | r::Statement::Grant(_)
        | r::Statement::Revoke(_)
        | r::Statement::Assert(_)
        | r::Statement::Call(_)
        | r::Statement::Begin(_)
        | r::Statement::Commit(_)
        | r::Statement::Rollback(_) => None,
    }
}

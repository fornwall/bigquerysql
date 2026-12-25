use super::*;
use crate::bigquery::table_schema::{repeated_clustering_field, too_many_clustering_fields};
use crate::types::CollationName;

pub(super) fn cluster_by_entries(created: Created<'_>) -> Result<()> {
    for entry in created.cluster_by_list {
        let Some(column) = column_entry(entry) else {
            reject!("Entries in the CLUSTER BY clause must be column names");
        };
        let name = &column.name;
        let ty = &column.ty;
        if created.pseudo_column(column).is_some() {
            reject!(
                "In the CLUSTER BY list, {name} is not a regular column. Clustering by \
                 pseudo-columns is not supported"
            );
        }
        if *ty == Type::Interval {
            reject!("Use of INTERVAL type as a CLUSTER BY column is not supported");
        }
        if ty.is_composite() {
            reject!(
                "CLUSTER BY columns may only have simple types, but column {name} has type {}",
                ty.short_type_name()
            );
        }
    }
    Ok(())
}

/// A query or load job checks for duplicate names while planning the write.
/// The table's field count and type limits still apply later.
pub(super) fn repeated_write_column(created: Created<'_>) -> Result<()> {
    let mut seen = std::collections::HashSet::new();
    for column in clustering_columns(created) {
        let name = &column.name;
        if !seen.insert(name) {
            reject!("Same column cannot be used multiple times as clustering column: '{name}'");
        }
    }
    Ok(())
}

pub(super) fn clustering_field_count_and_names(created: Created<'_>) -> Result<()> {
    let names = Vec::from_iter(clustering_columns(created).map(|column| &column.name));
    reject_value_if(too_many_clustering_fields(names.len()))?;
    reject_value_if(repeated_clustering_field(&names))
}

/// The first column that a table cannot cluster by.
pub(super) fn unsupported_clustering_column(created: Created<'_>) -> Result<()> {
    let table_default = created.table.map(|table| &table.collation_name);
    for column in clustering_columns(created) {
        let name = &column.name;
        if let Some(definition) = created.definition_of(column) {
            if definition.identity.is_some() {
                return reject_value(format!(
                    "Clustering on identity columns is not supported. Column: {name}."
                ));
            }
            if definition_has_collation(definition, table_default) {
                return reject_value(format!(
                    "Fields specified for clustering cannot have collation. Invalid field: {name}."
                ));
            }
        }
        let ty = match column.ty {
            _ if matches!(created.stmt, S::LoadData(_)) => continue,
            Type::Bytes => "BYTES",
            Type::Time => "TIME",
            _ => continue,
        };
        return reject_value(format!(
            "Field {name} has type {ty}, which is not supported for clustering."
        ));
    }
    Ok(())
}

pub(super) fn definition_has_collation(
    definition: &r::ColumnDefinition,
    table_default: Option<&CollationName>,
) -> bool {
    if definition.ty == Type::String {
        let written = definition
            .annotations
            .as_ref()
            .map(|annotations| &annotations.collation_name)
            .filter(|collation| collation.is_specified())
            .or_else(|| table_default.filter(|collation| collation.is_specified()));
        if let Some(collation) = written {
            return !matches!(collation, CollationName::Empty);
        }
    }
    declared_fields(definition).any(|field| {
        let collation = &field.annotations.collation_name;
        !matches!(collation, CollationName::Unspecified | CollationName::Empty)
    }) || definition.column.collation.is_specified()
}

fn clustering_columns(created: Created<'_>) -> impl Iterator<Item = &r::ResolvedColumn> {
    created.cluster_by_list.iter().filter_map(column_entry)
}

/// The column a CLUSTER BY or PARTITION BY entry names directly, if any.
pub(super) fn column_entry(entry: &r::Expr) -> Option<&r::ResolvedColumn> {
    match entry {
        r::Expr::ColumnRef { column, .. } => Some(column),
        _ => None,
    }
}

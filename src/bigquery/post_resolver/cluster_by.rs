use super::*;
use crate::bigquery::table_schema::{repeated_clustering_field, too_many_clustering_columns};
use crate::types::CollationName;

pub(super) fn cluster_by_entries(created: Created<'_>) -> Result<()> {
    for entry in created.cluster_by_list {
        let Some(column) = column_entry(entry) else {
            return reject("Entries in the CLUSTER BY clause must be column names");
        };
        let name = &column.name;
        let ty = &column.ty;
        if created.pseudo_column(column).is_some() {
            return reject(format!(
                "In the CLUSTER BY list, {name} is not a regular column. Clustering by \
                 pseudo-columns is not supported"
            ));
        }
        if *ty == Type::Interval {
            return reject("Use of INTERVAL type as a CLUSTER BY column is not supported");
        }
        if ty.is_composite() {
            return reject(format!(
                "CLUSTER BY columns may only have simple types, but column {name} has type {}",
                ty.short_type_name()
            ));
        }
    }
    Ok(())
}

/// A column clustered twice by a table that a query defines, which its query job rejects before
/// any other clustering rule.
pub(super) fn repeated_column_of_a_query(created: Created<'_>) -> Result<()> {
    let mut seen = std::collections::HashSet::new();
    let repeated = clustering_columns(created).find(|column| !seen.insert(&column.name));
    reject_if(repeated.map(|column| {
        let name = &column.name;
        format!("Same column cannot be used multiple times as clustering column: '{name}'")
    }))
}

pub(super) fn clustering_field_count_and_names(created: Created<'_>) -> Result<()> {
    let names = clustering_columns(created).map(|column| column.name.to_string());
    let names = Vec::from_iter(names);
    reject_value_if(too_many_clustering_columns(names.len()))?;
    // `repeated_column_of_a_query` has checked the others.
    if !matches!(
        created.stmt,
        S::CreateTable(_) | S::CreateMaterializedView(_)
    ) {
        return Ok(());
    }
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

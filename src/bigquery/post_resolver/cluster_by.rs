use super::*;
use crate::types::CollationName;

pub(super) fn cluster_by_entries(stmt: &r::Statement) -> Result<()> {
    let Some(created) = Created::of(stmt) else {
        return Ok(());
    };
    let pseudo = created.pseudo_column_list();
    for entry in created.cluster_by_list {
        let Some(column) = column_entry(entry) else {
            return reject("Entries in the CLUSTER BY clause must be column names");
        };
        let name = &column.name;
        let ty = &column.ty;
        if pseudo.iter().any(|p| p.id == column.id) {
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

pub(super) fn cluster_by_field_count(stmt: &r::Statement) -> Result<()> {
    crate::bigquery::table_schema::too_many_clustering_columns(cluster_by_columns(stmt).count())
        .map_or(Ok(()), reject_value)
}

/// A column clustered twice by a query-defined table, which its query job rejects
/// before any other clustering rule.
pub(super) fn repeated_column_of_a_query(stmt: &r::Statement) -> Result<()> {
    if !matches!(
        stmt,
        r::Statement::CreateTableAsSelect(_) | r::Statement::LoadData(_)
    ) {
        return Ok(());
    }
    let mut seen = std::collections::HashSet::new();
    for column in cluster_by_columns(stmt) {
        if !seen.insert(&column.name) {
            return reject(format!(
                "Same column cannot be used multiple times as clustering column: '{}'",
                column.name
            ));
        }
    }
    Ok(())
}

/// A column clustered twice by a table whose schema is declared, or by a
/// materialized view, which BigQuery rejects after the field count.
pub(super) fn repeated_column_of_a_schema(stmt: &r::Statement) -> Result<()> {
    if !matches!(
        stmt,
        r::Statement::CreateTable(_) | r::Statement::CreateMaterializedView(_)
    ) {
        return Ok(());
    }
    let names: Vec<String> = cluster_by_columns(stmt)
        .map(|column| column.name.to_string())
        .collect();
    crate::bigquery::table_schema::repeated_clustering_field(&names).map_or(Ok(()), reject_value)
}

/// The first column that a table cannot cluster by.
pub(super) fn unsupported_clustering_column(stmt: &r::Statement) -> Result<()> {
    let table_default = created_table(stmt).map(|table| &table.collation_name);
    for column in cluster_by_columns(stmt) {
        let name = &column.name;
        if let Some(definition) = definition_of(stmt, column) {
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
        if !matches!(stmt, r::Statement::LoadData(_))
            && let Some(ty) = unclusterable(&column.ty)
        {
            return reject_value(format!(
                "Field {name} has type {ty}, which is not supported for clustering."
            ));
        }
    }
    Ok(())
}

/// The definition of a column that a `PARTITION BY` or `CLUSTER BY` clause of `stmt` names.
pub(super) fn definition_of<'s>(
    stmt: &'s r::Statement,
    column: &r::ResolvedColumn,
) -> Option<&'s r::ColumnDefinition> {
    let mut definitions = declared_columns(stmt)?.iter();
    definitions.find(|definition| definition.column.id == column.id)
}

fn definition_has_collation(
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
    definition
        .annotations
        .as_ref()
        .is_some_and(annotations_have_collation)
        || definition.column.collation.is_specified()
}

fn annotations_have_collation(annotations: &r::ColumnAnnotations) -> bool {
    !matches!(
        annotations.collation_name,
        CollationName::Unspecified | CollationName::Empty
    ) || annotations
        .child_list
        .iter()
        .any(annotations_have_collation)
}

fn cluster_by_list(stmt: &r::Statement) -> &[r::Expr] {
    Created::of(stmt).map_or(&[], |created| created.cluster_by_list)
}

fn cluster_by_columns(stmt: &r::Statement) -> impl Iterator<Item = &r::ResolvedColumn> {
    cluster_by_list(stmt).iter().filter_map(column_entry)
}

/// The column a CLUSTER BY or PARTITION BY entry names directly, if any.
pub(super) fn column_entry(entry: &r::Expr) -> Option<&r::ResolvedColumn> {
    match entry {
        r::Expr::ColumnRef { column, .. } => Some(column),
        _ => None,
    }
}

fn unclusterable(ty: &Type) -> Option<&'static str> {
    match ty {
        Type::Bytes => Some("BYTES"),
        Type::Time => Some("TIME"),
        _ => None,
    }
}

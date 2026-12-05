use super::*;
use crate::types::CollationName;

pub(super) fn cluster_by_unsupported_shapes(stmt: &r::Statement) -> Result<()> {
    let Some(created) = PartitionedCreation::of(stmt) else {
        return Ok(());
    };
    let pseudo = created.pseudo_column_list();
    for entry in created.cluster_by_list() {
        let Some(column) = column_entry(entry) else {
            return refuse("Entries in the CLUSTER BY clause must be column names");
        };
        let name = &column.name;
        let ty = &column.ty;
        if pseudo.iter().any(|p| p.id == column.id) {
            return refuse(format!(
                "In the CLUSTER BY list, {name} is not a regular column. Clustering by \
                 pseudo-columns is not supported"
            ));
        }
        if *ty == Type::Interval {
            return refuse("Use of INTERVAL type as a CLUSTER BY column is not supported");
        }
        if ty.is_composite() {
            return refuse(format!(
                "CLUSTER BY columns may only have simple types, but column {name} has type {}",
                ty.short_type_name()
            ));
        }
    }
    Ok(())
}

pub(super) fn cluster_by_field_count(stmt: &r::Statement) -> Result<()> {
    if PartitionedCreation::of(stmt).is_none() {
        return Ok(());
    }
    let count = cluster_by_columns(stmt).count();
    if count <= CLUSTER_BY_FIELD_LIMIT {
        return Ok(());
    }
    refuse(format!(
        "{count} clustering fields specified, exceeding the limit of {CLUSTER_BY_FIELD_LIMIT}."
    ))
}

const CLUSTER_BY_FIELD_LIMIT: usize = 4;

/// A column clustered twice by a query-defined table, which its query job refuses
/// before any other clustering rule.
pub(super) fn a_query_clustering_repeat(stmt: &r::Statement) -> Result<()> {
    if !matches!(
        PartitionedCreation::of(stmt),
        Some(PartitionedCreation::Table(
            TableCreation::Query(_) | TableCreation::Load(_)
        ))
    ) {
        return Ok(());
    }
    for (index, column) in cluster_by_columns(stmt).enumerate() {
        if cluster_by_columns(stmt)
            .take(index)
            .any(|seen| seen.name == column.name)
        {
            return refuse(format!(
                "Same column cannot be used multiple times as clustering column: '{}'",
                column.name
            ));
        }
    }
    Ok(())
}

/// A column clustered twice by a table whose schema is declared, or by a
/// materialized view, which the service refuses after the field count.
pub(super) fn a_schema_clustering_repeat(stmt: &r::Statement) -> Result<()> {
    if !matches!(
        PartitionedCreation::of(stmt),
        Some(
            PartitionedCreation::Table(TableCreation::Schema(_))
                | PartitionedCreation::MaterializedView(_)
        )
    ) {
        return Ok(());
    }
    let names: Vec<String> = cluster_by_columns(stmt)
        .map(|column| column.name.to_string())
        .collect();
    crate::product::table_schema::repeated_clustering_field(&names).map_or(Ok(()), refuse)
}

pub(super) fn cluster_by_unsupported_types(stmt: &r::Statement) -> Result<()> {
    if matches!(
        PartitionedCreation::of(stmt),
        Some(PartitionedCreation::Table(TableCreation::Load(_)))
    ) {
        return Ok(());
    }
    if cluster_by_columns(stmt).count() > CLUSTER_BY_FIELD_LIMIT {
        return Ok(());
    }
    for column in cluster_by_columns(stmt) {
        if let Some(spelling) = unclusterable(&column.ty) {
            return refuse(format!(
                "Field {} has type {spelling}, which is not supported for clustering.",
                column.name
            ));
        }
    }
    Ok(())
}

pub(super) fn cluster_by_collation(stmt: &r::Statement) -> Result<()> {
    let table_default = TableCreation::of(stmt).map(|table| &table.base().collation_name);
    let Some(definitions) = declared_columns(stmt) else {
        return Ok(());
    };
    for entry in cluster_by_list(stmt) {
        let r::Expr::ColumnRef { column, .. } = entry else {
            continue;
        };
        let Some(definition) = definitions
            .iter()
            .find(|definition| definition.column.id == column.id)
        else {
            continue;
        };
        if definition_has_collation(definition, table_default) {
            return refuse(format!(
                "Fields specified for clustering cannot have collation. Invalid field: {}.",
                definition.name
            ));
        }
    }
    Ok(())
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
            .filter(|collation| collation.is_written())
            .or_else(|| table_default.filter(|collation| collation.is_written()));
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
        CollationName::Unwritten | CollationName::Empty
    ) || annotations
        .child_list
        .iter()
        .any(annotations_have_collation)
}

fn cluster_by_list(stmt: &r::Statement) -> &[r::Expr] {
    PartitionedCreation::of(stmt).map_or(&[], PartitionedCreation::cluster_by_list)
}

fn cluster_by_columns(stmt: &r::Statement) -> impl Iterator<Item = &r::ResolvedColumn> {
    cluster_by_list(stmt).iter().filter_map(column_entry)
}

fn column_entry(entry: &r::Expr) -> Option<&r::ResolvedColumn> {
    match entry {
        r::Expr::ColumnRef { column, .. } => Some(column),
        r::Expr::FunctionCall { .. }
        | r::Expr::Cast { .. }
        | r::Expr::MakeStruct { .. }
        | r::Expr::MakeProto { .. }
        | r::Expr::SubqueryExpr(_)
        | r::Expr::WithExpr(_)
        | r::Expr::GetStructField { .. }
        | r::Expr::GetProtoField { .. }
        | r::Expr::Literal { .. }
        | r::Expr::CatalogColumnRef { .. }
        | r::Expr::ArgumentRef { .. }
        | r::Expr::Parameter { .. }
        | r::Expr::Constant { .. }
        | r::Expr::SystemVariable { .. }
        | r::Expr::AggregateFunctionCall(_)
        | r::Expr::ArrayAggregate(_)
        | r::Expr::AnalyticFunctionCall(_)
        | r::Expr::GetJsonField { .. }
        | r::Expr::GraphGetElementProperty(_) => None,
    }
}

fn unclusterable(ty: &Type) -> Option<&'static str> {
    match ty {
        Type::Bytes => Some("BYTES"),
        Type::Time => Some("TIME"),
        Type::Int64
        | Type::Numeric
        | Type::BigNumeric
        | Type::Bool
        | Type::String
        | Type::Date
        | Type::Datetime
        | Type::Timestamp
        | Type::Geography
        | Type::Range(_)
        | Type::Float32
        | Type::Float64
        | Type::Json
        | Type::Interval
        | Type::Array(_)
        | Type::Struct(_)
        | Type::Proto(_)
        | Type::GraphElement(_)
        | Type::GraphPath(_)
        | Type::Measure(_)
        | Type::Int32
        | Type::Uint32
        | Type::Uint64
        | Type::Uuid
        | Type::DatePart
        | Type::NormalizeMode
        | Type::Enum(_) => None,
    }
}

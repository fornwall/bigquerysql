use crate::ascii::EqIgnoreCase as _;
use crate::bigquery::resource::derived_name_index;
use crate::catalog::Column;
use crate::column_schema::{ColumnType, ScalarType, StoredColumn, StoredField, StoredForeignKey};
use crate::types::Type;

/// The error for a clustering specification that lists no fields.
pub const CLUSTERING_WITHOUT_FIELDS: &str = "Clustering is enabled but no fields were specified.";

pub(crate) const CLUSTERING_FIELD_LIMIT: usize = 4;

const CLUSTERING_FIELD_MISSING: &str =
    "The field specified for clustering cannot be found in the schema. Invalid field: ";

const CLUSTERING_FIELD_NESTED: &str =
    "Fields specified for clustering can only be top-level fields. Invalid field: ";

/// The error for a field named twice in the same case, which `tables.insert` and a query
/// job, dry run included, both report before any other error about a field.
pub fn repeated_clustering_field(fields: &[String]) -> Option<String> {
    let repeated = fields
        .iter()
        .enumerate()
        .find(|(index, field)| fields[..*index].contains(field))?
        .1;
    Some(format!(
        "Field can only appear once in clustering fields. Invalid field: {repeated}."
    ))
}

/// The error for more fields than a table may cluster by.
pub fn too_many_clustering_fields(fields: &[String]) -> Option<String> {
    too_many_clustering_columns(fields.len())
}

/// The error for clustering by `count` columns, more than a table may.
pub(crate) fn too_many_clustering_columns(count: usize) -> Option<String> {
    (count > CLUSTERING_FIELD_LIMIT).then(|| {
        format!(
            "{count} clustering fields specified, exceeding the limit of \
             {CLUSTERING_FIELD_LIMIT}."
        )
    })
}

fn clustering_column<'c>(columns: &'c [StoredColumn], field: &str) -> Option<&'c StoredColumn> {
    columns.iter().find(|c| c.name.eq_ignore_case(field))
}

/// The fields below `ty`, through any array.
fn nested_fields(ty: &ColumnType) -> Option<&[StoredField]> {
    match ty {
        ColumnType::Scalar(_) => None,
        ColumnType::Array(element) => nested_fields(element),
        ColumnType::Struct(fields) => Some(fields),
    }
}

/// Whether the dotted `path` reaches a field inside a column.
fn names_nested_field(columns: &[StoredColumn], path: &str) -> bool {
    let mut names = path.split('.');
    let Some(column) = names
        .next()
        .and_then(|name| clustering_column(columns, name))
    else {
        return false;
    };
    let mut ty = &column.ty;
    let mut descended = false;
    for name in names {
        let found = nested_fields(ty)
            .and_then(|fields| fields.iter().find(|field| field.name.eq_ignore_case(name)));
        let Some(field) = found else {
            return false;
        };
        ty = &field.ty;
        descended = true;
    }
    descended
}

fn clusters_by(ty: &Type) -> bool {
    matches!(
        ty,
        Type::Bool
            | Type::Date
            | Type::Datetime
            | Type::Int64
            | Type::BigNumeric
            | Type::Numeric
            | Type::String
            | Type::Timestamp
            | Type::Geography
            | Type::Range(_)
    )
}

fn unsupported_clustering_type(field: &str, column: &StoredColumn) -> String {
    format!(
        "Field {field} has type {}, which is not supported for clustering.",
        column.ty.schema_type_name()
    )
}

/// Checks a table's clustering as creating the table does: a field named twice, then each
/// field in order, then how many there are.
pub fn validate_clustering(
    columns: &[StoredColumn],
    fields: &[String],
) -> Result<Vec<String>, String> {
    if fields.is_empty() {
        return Err(CLUSTERING_WITHOUT_FIELDS.to_owned());
    }
    if let Some(message) = repeated_clustering_field(fields) {
        return Err(message);
    }
    for field in fields {
        if names_nested_field(columns, field) {
            return Err(format!("{CLUSTERING_FIELD_NESTED}{field}."));
        }
        let Some(column) = clustering_column(columns, field) else {
            return Err(format!("{CLUSTERING_FIELD_MISSING}{field}."));
        };
        if matches!(column.ty, ColumnType::Array(_)) {
            return Err(format!(
                "Fields specified for clustering can only be NULLABLE or REQUIRED. Invalid \
                 field: {field}."
            ));
        }
        if !clusters_by(&column.ty.to_type()) {
            return Err(unsupported_clustering_type(field, column));
        }
    }
    match too_many_clustering_fields(fields) {
        Some(message) => Err(message),
        None => Ok(fields.to_vec()),
    }
}

/// How a query job's clustering failed, which its `errorResult` reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueryClusteringError {
    /// An error BigQuery reports with the `invalid` reason.
    Invalid(String),
    /// An error BigQuery reports with the `invalidQuery` reason.
    InvalidQuery(String),
}

/// Checks a query job's clustering once its statement has produced
/// `columns`: how many fields there are, an empty one, then a column named twice
/// or one that cannot be ordered, then each field in order. A field repeated
/// exactly was rejected with the request.
pub fn validate_query_clustering(
    columns: &[StoredColumn],
    fields: &[String],
) -> Result<Vec<String>, QueryClusteringError> {
    use QueryClusteringError::{Invalid, InvalidQuery};

    if let Some(message) = too_many_clustering_fields(fields) {
        return Err(Invalid(message));
    }
    if fields.iter().any(String::is_empty) {
        return Err(InvalidQuery(
            "Empty string for clustering column is invalid".to_owned(),
        ));
    }
    for (index, field) in fields.iter().enumerate() {
        if fields[..index].iter().any(|f| f.eq_ignore_case(field)) {
            return Err(InvalidQuery(format!(
                "Same column cannot be used multiple times as clustering column: '{field}'"
            )));
        }
        let ty = clustering_column(columns, field).map(|c| c.ty.to_type());
        if let Some(ty) =
            ty.filter(|ty| matches!(ty, Type::Json | Type::Array(_) | Type::Struct(_)))
        {
            return Err(InvalidQuery(format!(
                "Clustering is not supported on non-orderable column '{field}' of type '{}'",
                ty.type_name()
            )));
        }
    }
    for field in fields {
        if field.contains('.') {
            return Err(Invalid(format!("{CLUSTERING_FIELD_NESTED}{field}")));
        }
        let Some(column) = clustering_column(columns, field) else {
            return Err(Invalid(format!("{CLUSTERING_FIELD_MISSING}{field}")));
        };
        if !clusters_by(&column.ty.to_type()) {
            return Err(Invalid(unsupported_clustering_type(field, column)));
        }
    }
    Ok(fields.to_vec())
}

/// A column of a foreign key: the name of the referenced table, the column and the column it
/// references.
pub type ForeignKeyColumn<'a> = (&'a str, &'a Column, &'a Column);

/// Checks that each foreign key column has the type of the column it references, which BigQuery
/// checks before [`key_columns`]. `Err` holds BigQuery's error message.
pub fn foreign_key_types(columns: &[ForeignKeyColumn<'_>]) -> Result<(), String> {
    let has_another_type = |(_, column, referenced): &&ForeignKeyColumn<'_>| {
        !column.ty.equals(&referenced.ty) || column.type_parameters != referenced.type_parameters
    };
    match columns.iter().find(has_another_type) {
        None => Ok(()),
        Some((table, column, referenced)) => Err(format!(
            "Referenced column {} from {table} does not have the same type as the referencing \
             column {}",
            referenced.name, column.name
        )),
    }
}

/// Checks the columns of a table's primary key, if it has one, then the collation of the
/// `referencing` columns of its foreign keys. `Err` holds BigQuery's error message.
pub fn key_columns<'a>(
    primary_key: Option<&[&Column]>,
    referencing: impl IntoIterator<Item = &'a Column>,
) -> Result<(), String> {
    match primary_key.map(<[_]>::len) {
        Some(0) => return Err("Primary key constraints must at least have one column.".to_owned()),
        Some(count) if count > MOST_PRIMARY_KEY_COLUMNS => {
            return Err(format!(
                "The primary key has {count} columns. The maximum allowed number of columns is \
                 {MOST_PRIMARY_KEY_COLUMNS}."
            ));
        }
        _ => {}
    }
    for column in primary_key.unwrap_or_default() {
        let refused = if !identifies_a_row(&column.ty) {
            format!("be of type {}", schema_type_name(&column.ty))
        } else if column.collation.is_specified() {
            "have collation".to_owned()
        } else {
            continue;
        };
        return Err(format!(
            "Primary key column cannot {refused}. Invalid column: {}.",
            column.name
        ));
    }
    let mut referencing = referencing.into_iter();
    match referencing.find(|column| column.collation.is_specified()) {
        None => Ok(()),
        Some(column) => Err(format!(
            "Foreign key referencing columns cannot have collation. Invalid column: {}.",
            column.name
        )),
    }
}

const MOST_PRIMARY_KEY_COLUMNS: usize = 16;

fn identifies_a_row(ty: &Type) -> bool {
    matches!(
        ty,
        Type::Bool
            | Type::Bytes
            | Type::Date
            | Type::Datetime
            | Type::Int64
            | Type::BigNumeric
            | Type::Numeric
            | Type::String
            | Type::Time
            | Type::Timestamp
    )
}

/// Names each foreign key in `added` that was declared without a name `fk$N`, numbering
/// on from the highest such name in `existing` and `added`.
pub fn allocate_derived_names(existing: &[StoredForeignKey], added: &mut [StoredForeignKey]) {
    let first = 1 + existing
        .iter()
        .chain(added.iter())
        .filter_map(|key| derived_name_index(&key.name))
        .max()
        .unwrap_or(0);
    for (next, key) in (first..).zip(added.iter_mut().filter(|k| !k.declared)) {
        key.name = format!("fk${next}");
    }
}

/// The error BigQuery reports for a write to the table snapshot `table`.
pub fn snapshot_is_immutable(table: impl std::fmt::Display) -> String {
    format!("Table {table} is a snapshot, and snapshots are immutable.")
}

/// The error BigQuery reports for a value of `length` characters or bytes written to a
/// `STRING(max)` or `BYTES(max)` column or variable; `type_name` is `STRING` or `BYTES`.
pub fn value_over_maximum_length(type_name: &str, max: i64, length: usize) -> String {
    format!("{type_name}({max}) has maximum length {max} but got a value with length {length}")
}

pub(crate) fn schema_type_name(ty: &Type) -> &'static str {
    match ty {
        Type::Struct(_) => "RECORD",
        Type::Array(_) => "ARRAY",
        Type::Range(_) => "RANGE",
        other => ScalarType::from_type(other).map_or("UNKNOWN", ScalarType::legacy_type_name),
    }
}

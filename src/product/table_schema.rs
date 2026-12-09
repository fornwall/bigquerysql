use crate::column_schema::{ColumnType, ScalarType, StoredColumn, StoredField, StoredForeignKey};
use crate::error::plural;
use crate::product::resource::derived_name_index;
use crate::types::Type;

/// A table column as [`validate_constraints`] reads it.
pub trait SchemaColumn {
    /// The column's name.
    fn column_name(&self) -> &str;
    /// The column's type.
    fn column_type(&self) -> Type;
}

/// The error for a clustering specification that lists no fields.
pub const CLUSTERING_WITHOUT_FIELDS: &str = "Clustering is enabled but no fields were specified.";

pub(crate) const CLUSTERING_FIELD_LIMIT: usize = 4;

const CLUSTERING_FIELD_MISSING: &str =
    "The field specified for clustering cannot be found in the schema. Invalid field: ";

const CLUSTERING_FIELD_NESTED: &str =
    "Fields specified for clustering can only be top-level fields. Invalid field: ";

/// The rejection of a field named twice, spelled alike, which `tables.insert` and
/// a query job, dry run included, both make before anything else about a field.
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

/// The rejection of more fields than a table may cluster by.
pub fn too_many_clustering_fields(fields: &[String]) -> Option<String> {
    too_many_clustering_columns(fields.len())
}

/// The rejection of clustering by `count` columns, more than a table may.
pub(crate) fn too_many_clustering_columns(count: usize) -> Option<String> {
    (count > CLUSTERING_FIELD_LIMIT).then(|| {
        format!(
            "{count} clustering fields specified, exceeding the limit of \
             {CLUSTERING_FIELD_LIMIT}."
        )
    })
}

fn clustering_column<'c>(columns: &'c [StoredColumn], field: &str) -> Option<&'c StoredColumn> {
    columns.iter().find(|c| c.name.eq_ignore_ascii_case(field))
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
        let found = nested_fields(ty).and_then(|fields| {
            fields
                .iter()
                .find(|field| field.name.eq_ignore_ascii_case(name))
        });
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

/// What a table's own write rejects of a clustering: a field named twice, then
/// each field in order, then how many there are.
pub fn validate_clustering(
    columns: &[StoredColumn],
    fields: &[String],
) -> Result<Vec<String>, String> {
    if fields.is_empty() {
        return Err(CLUSTERING_WITHOUT_FIELDS.to_owned());
    }
    if let Some(rejection) = repeated_clustering_field(fields) {
        return Err(rejection);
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
        if !clusters_by(&column.ty.to_frontend()) {
            return Err(unsupported_clustering_type(field, column));
        }
    }
    match too_many_clustering_fields(fields) {
        Some(rejection) => Err(rejection),
        None => Ok(fields.to_vec()),
    }
}

/// How a query job's clustering failed, which its `errorResult` reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueryClusteringRejection {
    /// A rejection BigQuery reports with the `invalid` error reason.
    Invalid(String),
    /// A rejection BigQuery reports with the `invalidQuery` error reason.
    InvalidQuery(String),
}

/// What a query job rejects of a clustering once its statement has produced
/// `columns`: how many fields there are, an empty one, then a column named twice
/// or one that cannot be ordered, then each field in order. A field repeated
/// exactly was rejected with the request.
pub fn validate_query_clustering(
    columns: &[StoredColumn],
    fields: &[String],
) -> Result<Vec<String>, QueryClusteringRejection> {
    use QueryClusteringRejection::{Invalid, InvalidQuery};

    if let Some(rejection) = too_many_clustering_fields(fields) {
        return Err(Invalid(rejection));
    }
    if fields.iter().any(String::is_empty) {
        return Err(InvalidQuery(
            "Empty string for clustering column is invalid".to_owned(),
        ));
    }
    for (index, field) in fields.iter().enumerate() {
        if fields[..index]
            .iter()
            .any(|f| f.eq_ignore_ascii_case(field))
        {
            return Err(InvalidQuery(format!(
                "Same column cannot be used multiple times as clustering column: '{field}'"
            )));
        }
        let ty = clustering_column(columns, field).map(|c| c.ty.to_frontend());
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
        if !clusters_by(&column.ty.to_frontend()) {
            return Err(Invalid(unsupported_clustering_type(field, column)));
        }
    }
    Ok(fields.to_vec())
}

/// Where table constraints are being declared, which changes what BigQuery checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConstraintSurface {
    /// A DDL statement, which also rejects a column named twice in a key and a foreign
    /// key whose column count differs from the referenced primary key's.
    Ddl,
    /// A table created through the REST API's `tables.insert`.
    TablesInsert,
}

pub(crate) type ResolvedKeyColumns = (Option<Vec<String>>, Vec<Vec<String>>);

/// A rejection of a table's primary or foreign keys, holding BigQuery's error message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConstraintError {
    /// A primary key column of a type keys cannot have, which BigQuery reports with
    /// the `invalid` error reason.
    PrimaryKeyColumnType(String),
    /// Any other rejection, which BigQuery reports with the `invalidQuery` error reason.
    Other(String),
}

impl std::fmt::Display for ConstraintError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::PrimaryKeyColumnType(message) | Self::Other(message) => message.fmt(f),
        }
    }
}

impl std::error::Error for ConstraintError {}

/// Checks a table's primary key and its foreign keys' referencing columns, given as
/// (referencing, referenced) column name pairs, against its columns.
///
/// Returns the primary key and each foreign key's referencing columns spelled as the
/// table declares them. Referenced columns are checked by
/// [`validate_foreign_key_target`].
pub fn validate_constraints<'k, C: SchemaColumn>(
    columns: &[C],
    primary_key: Option<&[String]>,
    foreign_keys: impl ExactSizeIterator<Item = (&'k [String], &'k [String])>,
    surface: ConstraintSurface,
) -> Result<ResolvedKeyColumns, ConstraintError> {
    let primary_key = match primary_key {
        None => None,
        Some(key) => {
            if key.is_empty() {
                return Err(ConstraintError::Other(
                    "a PRIMARY KEY needs at least one column".to_owned(),
                ));
            }
            if key.len() > 16 {
                return Err(ConstraintError::Other(format!(
                    "too many PRIMARY KEY columns: {}; BigQuery allows at most 16",
                    key.len()
                )));
            }
            Some(key_columns(columns, key, Key::Primary, surface)?)
        }
    };

    if foreign_keys.len() > 64 {
        return Err(ConstraintError::Other(format!(
            "too many FOREIGN KEY constraints: {}; BigQuery allows at most 64",
            foreign_keys.len()
        )));
    }
    let mut resolved_keys = Vec::with_capacity(foreign_keys.len());
    for (referencing, referenced) in foreign_keys {
        if referencing.is_empty() {
            return Err(ConstraintError::Other(
                "a FOREIGN KEY needs at least one column".to_owned(),
            ));
        }
        if referencing.len() != referenced.len() {
            return Err(ConstraintError::Other(format!(
                "FOREIGN KEY references {} column(s) with {} referencing column(s)",
                referenced.len(),
                referencing.len()
            )));
        }
        resolved_keys.push(key_columns(columns, referencing, Key::Foreign, surface)?);
    }
    Ok((primary_key, resolved_keys))
}

#[derive(Clone, Copy)]
enum Key {
    Primary,
    Foreign,
}

impl Key {
    fn clause(self) -> &'static str {
        match self {
            Key::Primary => "PRIMARY KEY",
            Key::Foreign => "FOREIGN KEY",
        }
    }
}

fn key_column<'a, C: SchemaColumn>(
    columns: &'a [C],
    name: &str,
    key: Key,
) -> Result<&'a C, ConstraintError> {
    let Some(column) = columns
        .iter()
        .find(|c| c.column_name().eq_ignore_ascii_case(name))
    else {
        return Err(ConstraintError::Other(format!(
            "{} column {name} is not a top-level column of the table",
            key.clause()
        )));
    };
    let ty = column.column_type();
    let supported = matches!(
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
    );
    if supported {
        return Ok(column);
    }
    Err(match key {
        Key::Primary => ConstraintError::PrimaryKeyColumnType(format!(
            "Primary key column cannot be of type {}. Invalid column: {}.",
            schema_type_name(&ty),
            column.column_name(),
        )),
        Key::Foreign => ConstraintError::Other(format!(
            "column {} of type {} cannot be part of a FOREIGN KEY; BigQuery keys must be \
             BIGNUMERIC, BOOLEAN, BYTES, DATE, DATETIME, INT64, NUMERIC, STRING, TIME or \
             TIMESTAMP",
            column.column_name(),
            ty.type_name(),
        )),
    })
}

fn key_columns<C: SchemaColumn>(
    columns: &[C],
    names: &[String],
    key: Key,
    surface: ConstraintSurface,
) -> Result<Vec<String>, ConstraintError> {
    let mut resolved: Vec<String> = Vec::with_capacity(names.len());
    for name in names {
        let column = key_column(columns, name, key)?;
        if surface == ConstraintSurface::Ddl
            && resolved
                .iter()
                .any(|f| f.eq_ignore_ascii_case(column.column_name()))
        {
            return Err(ConstraintError::Other(format!(
                "duplicate {} column {name}",
                key.clause()
            )));
        }
        resolved.push(column.column_name().to_owned());
    }
    Ok(resolved)
}

/// The table a foreign key references, as [`validate_foreign_key_target`] reads it.
#[derive(Debug, Clone, Copy)]
pub struct ForeignKeyTarget<'a> {
    /// The referenced table as the rejections name it.
    pub name: &'a str,
    /// The referenced table's primary key columns; `None` if it has no primary key.
    pub primary_key: Option<&'a [String]>,
}

/// Checks a foreign key's referenced columns against the referenced table's primary
/// key, returning them spelled as that key declares them; `target` is `None` when the
/// table was not found, which passes the columns through unchecked. `Err` holds
/// BigQuery's error message, naming the constraint by `declared_name` when given.
pub fn validate_foreign_key_target(
    declared_name: Option<&str>,
    referenced_columns: &[String],
    target: Option<ForeignKeyTarget<'_>>,
    surface: ConstraintSurface,
) -> Result<Vec<String>, String> {
    let Some(target) = target else {
        return Ok(referenced_columns.to_vec());
    };
    let Some(primary_key) = target.primary_key else {
        return Err(format!(
            "Table {} does not have Primary Key constraints",
            target.name
        ));
    };
    if surface == ConstraintSurface::Ddl && referenced_columns.len() != primary_key.len() {
        return Err(foreign_key_column_count_mismatch(
            declared_name,
            referenced_columns.len(),
            target.name,
            primary_key.len(),
        ));
    }
    let mut resolved = Vec::with_capacity(referenced_columns.len());
    for column in referenced_columns {
        let Some(declared) = primary_key.iter().find(|c| c.eq_ignore_ascii_case(column)) else {
            return Err(foreign_key_references_a_non_key_column(
                declared_name,
                column,
                target.name,
            ));
        };
        resolved.push(declared.clone());
    }
    Ok(resolved)
}

fn foreign_key_constraint(declared_name: Option<&str>) -> String {
    match declared_name {
        Some(name) => format!("Foreign Key constraint {name}"),
        None => "Foreign Key constraint".to_owned(),
    }
}

pub(crate) fn foreign_key_column_count_mismatch(
    declared_name: Option<&str>,
    referenced: usize,
    table: &str,
    primary_key: usize,
) -> String {
    format!(
        "{} references {referenced} column{}, but the referenced table {table} has {primary_key} \
         primary key{}",
        foreign_key_constraint(declared_name),
        plural(referenced),
        plural(primary_key),
    )
}

pub(crate) fn foreign_key_references_a_non_key_column(
    declared_name: Option<&str>,
    column: &str,
    table: &str,
) -> String {
    format!(
        "{} references the column {column} but it is not a Primary Key column in the table \
         {table}",
        foreign_key_constraint(declared_name),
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
        Type::Uuid => "UUID",
        other => ScalarType::from_frontend(other).map_or("UNKNOWN", ScalarType::legacy_type_name),
    }
}

impl SchemaColumn for crate::resolved::ColumnDefinition {
    fn column_name(&self) -> &str {
        &self.name
    }

    fn column_type(&self) -> Type {
        self.ty.clone()
    }
}

impl SchemaColumn for StoredColumn {
    fn column_name(&self) -> &str {
        &self.name
    }

    fn column_type(&self) -> Type {
        self.ty.to_frontend()
    }
}

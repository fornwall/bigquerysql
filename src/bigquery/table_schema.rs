use std::fmt::Display;

use crate::ascii::has_identifier_spelling;
use crate::bigquery::field_name::strictly_invalid_field_name;
use crate::catalog::Column;
use crate::column_schema::{ScalarType, StoredForeignKey};
use crate::encoding::decimal;
use crate::resolved::Value;
use crate::types::{Type, TypeParameters};

const CLUSTERING_FIELD_LIMIT: usize = 4;

/// The error for a field named twice in the same case, which `tables.insert` and a query
/// job, dry run included, both report before any other error about a field.
pub fn repeated_clustering_field(fields: &[impl PartialEq + Display]) -> Option<String> {
    let repeated = fields
        .iter()
        .enumerate()
        .find(|(index, field)| fields[..*index].contains(field))?
        .1;
    Some(format!(
        "Field can only appear once in clustering fields. Invalid field: {repeated}."
    ))
}

/// The error for clustering by `count` fields, more than a table may.
pub fn too_many_clustering_fields(count: usize) -> Option<String> {
    (count > CLUSTERING_FIELD_LIMIT).then(|| {
        format!(
            "{count} clustering fields specified, exceeding the limit of \
             {CLUSTERING_FIELD_LIMIT}."
        )
    })
}

/// Checks integer-range partitioning from `start` to `end` in steps of `interval`, which may
/// make 10,000 whole partitions. `Err` holds BigQuery's error message.
pub fn validate_range_partitions(start: i64, end: i64, interval: i64) -> Result<(), String> {
    const LIMIT: u64 = 10_000;
    if end <= start {
        return Err("End must be larger than start for range partition.".to_owned());
    }
    if interval <= 0 {
        return Err("Interval must be larger than 0 for range partition.".to_owned());
    }
    let partitions = end.abs_diff(start) / interval.unsigned_abs();
    if partitions > LIMIT {
        return Err(format!(
            "The number of possible partitions for range partitioning is {partitions}, exceeding \
             the limit of {LIMIT}."
        ));
    }
    Ok(())
}

/// Whether a table can cluster by a column of type `ty`.
pub fn clusters_by(ty: &Type) -> bool {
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

/// Checks a primary or foreign key constraint name: at most 300 ASCII letters, digits
/// and underscores, not starting with a digit. `Err` holds BigQuery's error message.
pub fn validate_constraint_name(name: &str) -> Result<(), String> {
    if name.len() <= 300 && has_identifier_spelling(name) {
        Ok(())
    } else {
        Err(strictly_invalid_field_name(name))
    }
}

/// The number `N` in a generated foreign key name `fk$N`; `None` for any other name.
pub fn derived_name_index(name: &str) -> Option<u64> {
    name.strip_prefix("fk$")?.parse().ok()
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

/// Why a scalar value is too long or too large for the parameters of its type, even after rounding.
pub(crate) fn outside_type_parameters(
    value: &Value,
    ty: &Type,
    parameters: TypeParameters,
) -> Option<String> {
    let too_long = |type_name, max: i64, length: usize| {
        let is_over = i64::try_from(length).is_ok_and(|length| length > max);
        is_over.then(|| value_over_maximum_length(type_name, max, length))
    };
    match (value, parameters) {
        (Value::String(text), TypeParameters::StringLength(max)) => {
            too_long("STRING", max, text.chars().count())
        }
        (Value::Bytes(bytes), TypeParameters::StringLength(max)) => {
            too_long("BYTES", max, bytes.len())
        }
        (Value::Decimal(text), TypeParameters::NumericDigits { precision, scale }) => {
            let is_within = decimal::rounds_within(text, precision, scale);
            (!is_within).then(|| value_out_of_precision(ty.external_name(), precision, scale))
        }
        _ => None,
    }
}

/// The error BigQuery reports for a value of `length` characters or bytes written to a
/// `STRING(max)` or `BYTES(max)` column or variable; `type_name` is `STRING` or `BYTES`.
pub fn value_over_maximum_length(type_name: &str, max: i64, length: usize) -> String {
    format!("{type_name}({max}) has maximum length {max} but got a value with length {length}")
}

/// The error BigQuery reports for a value that a `NUMERIC(precision, scale)` or `BIGNUMERIC` column
/// or variable does not take, even after rounding; `type_name` is `NUMERIC` or `BIGNUMERIC`.
pub fn value_out_of_precision(type_name: &str, precision: i64, scale: i64) -> String {
    let nines = |digits: i64| "9".repeat(usize::try_from(digits).unwrap_or_default());
    let whole = if precision > scale {
        nines(precision - scale)
    } else {
        "0".to_owned()
    };
    let (parameters, largest) = if scale == 0 {
        (precision.to_string(), whole)
    } else {
        (
            format!("{precision}, {scale}"),
            format!("{whole}.{}", nines(scale)),
        )
    };
    format!(
        "{type_name}({parameters}) has precision {precision} and scale {scale} but got a value that \
         is not in range of [-{largest}, {largest}]"
    )
}

pub(crate) fn schema_type_name(ty: &Type) -> &'static str {
    match ty {
        Type::Struct(_) => "RECORD",
        Type::Array(_) => "ARRAY",
        Type::Range(_) => "RANGE",
        other => ScalarType::from_type(other).map_or("UNKNOWN", ScalarType::legacy_type_name),
    }
}

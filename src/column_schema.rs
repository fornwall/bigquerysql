//! The stored schema of a table, as a catalog or storage layer keeps it.
//!
//! A [`StoredColumn`] has a [`ColumnType`] built from [`ScalarType`]s, a mode,
//! and written [`StoredTypeParameters`]; [`FieldMetadata`] keeps what the type
//! does not, such as descriptions and collation. [`Partitioning`] and
//! [`StoredForeignKey`] describe the table. These types hold data only;
//! [`ColumnType::to_frontend`] and [`StoredTypeParameters::to_frontend`]
//! produce the [`Type`] and [`TypeParameterTree`] a catalog hands to analysis.

use crate::ascii::EqIgnoreCase as _;
use std::sync::Arc;

use crate::encoding::range::RangeElement;
use crate::types::{
    BIGNUMERIC_MAX_PRECISION, BIGNUMERIC_MAX_SCALE, CollationName, NUMERIC_MAX_PRECISION,
    NUMERIC_MAX_SCALE, ParameterBound, StructField, Type, TypeParameterTree, TypeParameters,
};

/// A column's scalar type. `Int32`, `Uint32`, `Uint64` and `Float32` are
/// carriers a backend may hold a value in; the REST schema names each as its
/// 64-bit counterpart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScalarType {
    /// `BOOL`.
    Bool,
    /// A 32-bit integer carrier for `INT64`.
    Int32,
    /// `INT64`.
    Int64,
    /// An unsigned 32-bit integer carrier for `INT64`.
    Uint32,
    /// An unsigned 64-bit integer carrier for `INT64`.
    Uint64,
    /// A 32-bit float carrier for `FLOAT64`.
    Float32,
    /// `FLOAT64`.
    Float64,
    /// `NUMERIC`.
    Numeric,
    /// `BIGNUMERIC`.
    BigNumeric,
    /// `STRING`.
    String,
    /// `BYTES`.
    Bytes,
    /// `DATE`.
    Date,
    /// `DATETIME`.
    Datetime,
    /// `TIME`.
    Time,
    /// `TIMESTAMP`.
    Timestamp,
    /// `JSON`.
    Json,
    /// `INTERVAL`.
    Interval,
    /// `GEOGRAPHY`.
    Geography,
    /// `RANGE` of the given element type.
    Range(RangeElement),
}

impl ScalarType {
    /// The REST `TableFieldSchema.type` spelling, which names every integer
    /// `INTEGER` and every float `FLOAT`.
    pub fn legacy_type_name(self) -> &'static str {
        match self {
            Self::Bool => "BOOLEAN",
            Self::Int32 | Self::Int64 | Self::Uint32 | Self::Uint64 => "INTEGER",
            Self::Float32 | Self::Float64 => "FLOAT",
            Self::Numeric => "NUMERIC",
            Self::BigNumeric => "BIGNUMERIC",
            Self::String => "STRING",
            Self::Bytes => "BYTES",
            Self::Date => "DATE",
            Self::Datetime => "DATETIME",
            Self::Time => "TIME",
            Self::Timestamp => "TIMESTAMP",
            Self::Json => "JSON",
            Self::Interval => "INTERVAL",
            Self::Geography => "GEOGRAPHY",
            Self::Range(_) => "RANGE",
        }
    }

    /// The analysis [`Type`] of this scalar; a carrier keeps its own width.
    pub fn to_frontend(self) -> Type {
        match self {
            Self::Bool => Type::Bool,
            Self::Int32 => Type::Int32,
            Self::Int64 => Type::Int64,
            Self::Uint32 => Type::Uint32,
            Self::Uint64 => Type::Uint64,
            Self::Float32 => Type::Float32,
            Self::Float64 => Type::Float64,
            Self::Numeric => Type::Numeric,
            Self::BigNumeric => Type::BigNumeric,
            Self::String => Type::String,
            Self::Bytes => Type::Bytes,
            Self::Date => Type::Date,
            Self::Datetime => Type::Datetime,
            Self::Time => Type::Time,
            Self::Timestamp => Type::Timestamp,
            Self::Json => Type::Json,
            Self::Interval => Type::Interval,
            Self::Geography => Type::Geography,
            Self::Range(element) => {
                Type::Range(Arc::new(range_endpoint_type(element).to_frontend()))
            }
        }
    }

    pub(crate) fn from_frontend(ty: &Type) -> Option<Self> {
        Some(match ty {
            Type::Bool => Self::Bool,
            Type::Int32 => Self::Int32,
            Type::Int64 => Self::Int64,
            Type::Uint32 => Self::Uint32,
            Type::Uint64 => Self::Uint64,
            Type::Float32 => Self::Float32,
            Type::Float64 => Self::Float64,
            Type::Numeric => Self::Numeric,
            Type::BigNumeric => Self::BigNumeric,
            Type::String => Self::String,
            Type::Bytes => Self::Bytes,
            Type::Date => Self::Date,
            Type::Datetime => Self::Datetime,
            Type::Time => Self::Time,
            Type::Timestamp => Self::Timestamp,
            Type::Json => Self::Json,
            Type::Interval => Self::Interval,
            Type::Geography => Self::Geography,
            Type::Range(element) => Self::Range(match **element {
                Type::Date => RangeElement::Date,
                Type::Datetime => RangeElement::Datetime,
                Type::Timestamp => RangeElement::Timestamp,
                _ => return None,
            }),
            Type::Array(_)
            | Type::Struct(_)
            | Type::Uuid
            | Type::Proto(_)
            | Type::Enum(_)
            | Type::GraphElement(_)
            | Type::GraphPath(_)
            | Type::Measure(_)
            | Type::DatePart
            | Type::NormalizeMode => return None,
        })
    }

    /// The GoogleSQL name of this scalar, `RANGE<DATE>` for a RANGE. The four
    /// width carriers have no GoogleSQL spelling: they are named by their
    /// width (`INT32`) for messages, and [`ScalarType::is_sql_type`] is false
    /// for them.
    pub fn type_name(self) -> String {
        self.to_frontend().type_name()
    }

    /// Whether a GoogleSQL type spells this scalar, so a value of it can be
    /// written.
    pub fn is_sql_type(self) -> bool {
        !matches!(
            self,
            Self::Int32 | Self::Uint32 | Self::Uint64 | Self::Float32
        )
    }
}

/// The scalar type of a RANGE's endpoints.
pub fn range_endpoint_type(element: RangeElement) -> ScalarType {
    match element {
        RangeElement::Date => ScalarType::Date,
        RangeElement::Datetime => ScalarType::Datetime,
        RangeElement::Timestamp => ScalarType::Timestamp,
    }
}

/// A stored column's type.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ColumnType {
    /// A scalar.
    Scalar(ScalarType),
    /// An `ARRAY` of the element type, a `REPEATED` field in REST schemas.
    Array(Box<ColumnType>),
    /// A `STRUCT`, a `RECORD` in REST schemas.
    Struct(Vec<StoredField>),
}

impl ColumnType {
    /// The type name BigQuery's schema-change errors use: a scalar's REST
    /// spelling, `RECORD` for a STRUCT and `ARRAY` for an ARRAY of any element.
    pub fn schema_type_name(&self) -> &'static str {
        match self {
            ColumnType::Scalar(s) => s.legacy_type_name(),
            ColumnType::Struct(_) => "RECORD",
            ColumnType::Array(_) => "ARRAY",
        }
    }

    /// The analysis [`Type`] of this column type, whose name is the spelling
    /// BigQuery's error messages use: `INT64`, not the REST schema's `INTEGER`.
    pub fn to_frontend(&self) -> Type {
        match self {
            ColumnType::Scalar(scalar) => scalar.to_frontend(),
            ColumnType::Array(element) => Type::Array(Arc::new(element.to_frontend())),
            ColumnType::Struct(fields) => Type::Struct(Arc::new(
                fields
                    .iter()
                    .map(|field| StructField {
                        name: (!field.name.is_empty()).then(|| field.name.clone()),
                        ty: field.ty.to_frontend(),
                    })
                    .collect(),
            )),
        }
    }

    /// The column type of `ty`, with every STRUCT field nullable; `None` when
    /// no column can hold `ty`.
    pub fn from_frontend(ty: &Type) -> Option<ColumnType> {
        Some(match ty {
            Type::Array(element) => {
                ColumnType::Array(Box::new(ColumnType::from_frontend(element)?))
            }
            Type::Struct(fields) => ColumnType::Struct(
                fields
                    .iter()
                    .map(|f| {
                        Some(StoredField {
                            name: f.name.clone().unwrap_or_default(),
                            ty: ColumnType::from_frontend(&f.ty)?,
                            required: false,
                        })
                    })
                    .collect::<Option<Vec<_>>>()?,
            ),
            scalar => ColumnType::Scalar(ScalarType::from_frontend(scalar)?),
        })
    }

    /// The element of an ARRAY, which a REST schema spells as a `REPEATED`
    /// field of the element's type.
    pub fn array_element(&self) -> Option<&ColumnType> {
        match self {
            ColumnType::Array(element) => Some(element),
            ColumnType::Scalar(_) | ColumnType::Struct(_) => None,
        }
    }

    /// The REST `TableFieldSchema.type` spelling of a field of this type: a
    /// scalar's REST spelling, `RECORD` for a STRUCT, and an ARRAY named by its
    /// element, whose repetition the field's mode carries.
    pub fn legacy_field_type_name(&self) -> &'static str {
        match self {
            ColumnType::Scalar(s) => s.legacy_type_name(),
            ColumnType::Struct(_) => "RECORD",
            ColumnType::Array(element) => element.legacy_field_type_name(),
        }
    }

    /// The first scalar, in declaration order, that no GoogleSQL type spells,
    /// or `None` when a value of this type can be written.
    pub fn unwritable_scalar(&self) -> Option<ScalarType> {
        match self {
            ColumnType::Scalar(s) => (!s.is_sql_type()).then_some(*s),
            ColumnType::Array(element) => element.unwritable_scalar(),
            ColumnType::Struct(fields) => fields.iter().find_map(|f| f.ty.unwritable_scalar()),
        }
    }
}

impl From<ScalarType> for ColumnType {
    fn from(scalar: ScalarType) -> Self {
        ColumnType::Scalar(scalar)
    }
}

/// A field of a STRUCT column type. An anonymous field has an empty `name`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct StoredField {
    /// The field's name, empty when anonymous.
    pub name: String,
    /// The field's type.
    pub ty: ColumnType,
    /// Whether the field has mode `REQUIRED`, so it cannot be `NULL`.
    pub required: bool,
}

/// A column's written type parameters: `STRING(L)`/`BYTES(L)` or
/// `NUMERIC(P, S)`/`BIGNUMERIC(P, S)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypeParams {
    /// The `L` of `STRING(L)` or `BYTES(L)`.
    MaxLength(i64),
    /// The `P, S` of `NUMERIC(P, S)` or `BIGNUMERIC(P, S)`; a written
    /// `NUMERIC(P)` has scale 0.
    Numeric {
        /// The total number of digits.
        precision: i64,
        /// The number of digits after the point.
        scale: i64,
    },
}

impl TypeParams {
    /// The analysis form of these parameters.
    fn to_frontend(self) -> TypeParameters {
        match self {
            Self::MaxLength(length) => {
                TypeParameters::StringLength(ParameterBound::Written(length))
            }
            Self::Numeric { precision, scale } => TypeParameters::NumericDigits {
                precision: ParameterBound::Written(precision),
                scale,
            },
        }
    }

    /// The parameters as written after the type name: `(L)`, `(P)` when the
    /// scale is 0, or `(P, S)`.
    pub fn suffix(self) -> String {
        match self {
            Self::MaxLength(length) => format!("({length})"),
            Self::Numeric {
                precision,
                scale: 0,
            } => format!("({precision})"),
            Self::Numeric { precision, scale } => format!("({precision}, {scale})"),
        }
    }

    /// Checks that these parameters may annotate `ty`, failing with the message
    /// a DDL statement that writes them on `ty` fails with.
    pub fn validate(self, ty: &Type) -> Result<(), String> {
        if matches!(ty, Type::Array(_) | Type::Struct(_)) {
            return Err(
                "type parameters are only supported on STRING, BYTES, NUMERIC and BIGNUMERIC \
                 columns"
                    .to_owned(),
            );
        }
        match self {
            Self::MaxLength(length) => {
                if !matches!(ty, Type::String | Type::Bytes) {
                    return Err(inapplicable_parameters(ty));
                }
                if length < 1 {
                    return Err(format!(
                        "maximum length must be a positive integer, got {length}"
                    ));
                }
            }
            Self::Numeric { precision, scale } => {
                let (name, max_precision, max_scale) = match ty {
                    Type::Numeric => ("NUMERIC", NUMERIC_MAX_PRECISION, NUMERIC_MAX_SCALE),
                    Type::BigNumeric => {
                        ("BIGNUMERIC", BIGNUMERIC_MAX_PRECISION, BIGNUMERIC_MAX_SCALE)
                    }
                    _ => return Err(inapplicable_parameters(ty)),
                };
                if !(0..=max_scale).contains(&scale) {
                    return Err(format!(
                        "{name} scale must be between 0 and {max_scale}, got {scale}"
                    ));
                }
                if precision < scale.max(1) || precision > max_precision + scale {
                    return Err(format!(
                        "{name} precision must be between {} and {}, got {precision}",
                        scale.max(1),
                        max_precision + scale
                    ));
                }
            }
        }
        Ok(())
    }
}

fn inapplicable_parameters(ty: &Type) -> String {
    format!(
        "type parameters do not apply to a {} column",
        ty.type_name()
    )
}

/// Type parameters shaped like the column type they annotate: an ARRAY's
/// element is child 0 and a STRUCT's fields are children in field order. A
/// missing child is unparameterized.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StoredTypeParameters {
    /// The parameters of the type at this node, if any.
    pub parameters: Option<TypeParams>,
    /// The parameters of an `ARRAY`'s element or a `STRUCT`'s fields.
    pub children: Vec<StoredTypeParameters>,
}

impl StoredTypeParameters {
    /// The parameters of child `index`, unparameterized when it is missing.
    pub fn child(&self, index: usize) -> &Self {
        static UNPARAMETERIZED: StoredTypeParameters = StoredTypeParameters {
            parameters: None,
            children: Vec::new(),
        };
        self.children.get(index).unwrap_or(&UNPARAMETERIZED)
    }

    /// No node of the tree carries parameters.
    pub fn is_unparameterized(&self) -> bool {
        self.parameters.is_none() && self.children.iter().all(Self::is_unparameterized)
    }

    /// The tree the analyzer reads for a column of type `ty`.
    pub fn to_frontend(&self, ty: &ColumnType) -> TypeParameterTree {
        let parameters = self.parameters.map_or_default(TypeParams::to_frontend);
        let children = match ty {
            ColumnType::Scalar(_) => Vec::new(),
            ColumnType::Array(element) => vec![self.child(0).to_frontend(element)],
            ColumnType::Struct(fields) => fields
                .iter()
                .enumerate()
                .map(|(index, field)| self.child(index).to_frontend(&field.ty))
                .collect(),
        };
        TypeParameterTree {
            parameters,
            children,
        }
    }
}

/// A top-level column of a stored table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredColumn {
    /// The column's name.
    pub name: Arc<str>,
    /// The column's type.
    pub ty: ColumnType,
    /// Whether the column has mode `REQUIRED`, so it cannot be `NULL`.
    pub required: bool,
    /// The type parameters written for the column and its nested fields.
    pub type_params: StoredTypeParameters,
}

/// The properties of a stored field that its type does not carry, keyed by
/// name. `explicit_nullable` records a `NULLABLE` mode that was spelled rather
/// than defaulted; `collation_name` distinguishes a collation never written
/// from one written empty.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FieldMetadata {
    /// The field's name.
    pub name: String,
    /// Whether the schema spelled mode `NULLABLE` rather than leaving it out.
    pub explicit_nullable: bool,
    /// The field's description, if set.
    pub description: Option<String>,
    /// The `rangeElementType.type` the schema wrote for the field, if any.
    pub range_element_type: Option<String>,
    /// The field's collation, which records whether one was written.
    pub collation_name: CollationName,
    /// Nested numeric fields inherit this once, when their table or column is
    /// created; a table stores its top-level columns' modes beside its columns.
    pub rounding_mode: Option<RoundingMode>,
    /// The metadata of a `STRUCT` field's own fields.
    pub fields: Vec<FieldMetadata>,
}

/// How a `NUMERIC` or `BIGNUMERIC` column rounds values written to it, its
/// `rounding_mode` option.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RoundingMode {
    /// `ROUND_HALF_AWAY_FROM_ZERO`, the default.
    #[default]
    HalfAwayFromZero,
    /// `ROUND_HALF_EVEN`.
    HalfEven,
}

impl RoundingMode {
    /// Every mode, in the order of the `ROUNDING_MODE` enum's numbers.
    pub const ALL: [Self; 2] = [Self::HalfAwayFromZero, Self::HalfEven];

    /// The REST and `INFORMATION_SCHEMA` spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::HalfAwayFromZero => "ROUND_HALF_AWAY_FROM_ZERO",
            Self::HalfEven => "ROUND_HALF_EVEN",
        }
    }

    /// The mode an option value names, in any case.
    #[must_use]
    pub fn from_name(written: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|mode| mode.as_str().eq_ignore_case(written))
    }
}

/// The unit of time partitioning, declared from finest to coarsest, which is
/// the order `Ord` compares.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum TimeGranularity {
    /// One partition per hour.
    Hour,
    /// One partition per day.
    Day,
    /// One partition per month.
    Month,
    /// One partition per year.
    Year,
}

impl TimeGranularity {
    /// The REST `TimePartitioning.type` spelling.
    pub fn rest_name(self) -> &'static str {
        match self {
            TimeGranularity::Hour => "HOUR",
            TimeGranularity::Day => "DAY",
            TimeGranularity::Month => "MONTH",
            TimeGranularity::Year => "YEAR",
        }
    }
}

/// How a table's rows are assigned to partitions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PartitionKind {
    /// By a `DATE`, `DATETIME` or `TIMESTAMP` column's value.
    TimeColumn {
        /// The partitioning column.
        column: String,
        /// The partition width.
        granularity: TimeGranularity,
    },
    /// By the time each row was loaded, the `_PARTITIONTIME` pseudo-column.
    IngestionTime {
        /// The partition width.
        granularity: TimeGranularity,
    },
    /// By an `INT64` column, in buckets of `interval` from `start` up to
    /// `end`, as `RANGE_BUCKET` assigns them.
    IntegerRange {
        /// The partitioning column.
        column: String,
        /// The first bucket's inclusive start.
        start: i64,
        /// The exclusive end of the last bucket.
        end: i64,
        /// Each bucket's width.
        interval: i64,
    },
}

/// A table's partitioning.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Partitioning {
    /// How rows are assigned to partitions.
    pub kind: PartitionKind,
    /// Whether queries must filter on the partitioning column.
    pub require_partition_filter: bool,
    /// How long a partition is kept, in milliseconds; `None` keeps it.
    pub expiration_ms: Option<i64>,
}

/// A `FOREIGN KEY ... NOT ENFORCED` constraint. `declared` distinguishes a
/// name the request wrote from a derived `fk$N` one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredForeignKey {
    /// The constraint's name.
    pub name: String,
    /// Whether the request wrote [`name`](Self::name).
    pub declared: bool,
    /// The constrained columns, in order.
    pub columns: Vec<String>,
    /// `None` names a table in the constrained table's own dataset.
    pub referenced_dataset: Option<DatasetId>,
    /// The referenced table's name within its dataset.
    pub referenced_table: String,
    /// The referenced columns, matching [`columns`](Self::columns) by position.
    pub referenced_columns: Vec<String>,
}

/// A dataset named by its owning project, borrowed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DatasetRef<'a> {
    /// The project ID.
    pub project: &'a str,
    /// The dataset ID.
    pub dataset: &'a str,
}

impl<'a> DatasetRef<'a> {
    /// Names `dataset` in `project`.
    pub fn new(project: &'a str, dataset: &'a str) -> Self {
        DatasetRef { project, dataset }
    }
}

impl std::fmt::Display for DatasetRef<'_> {
    /// `project:dataset`, as BigQuery's messages spell it, or just `dataset`
    /// when the project is empty.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.project.is_empty() {
            return f.write_str(self.dataset);
        }
        write!(f, "{}:{}", self.project, self.dataset)
    }
}

/// A dataset named by its owning project, owned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatasetId {
    /// The project ID.
    pub project: String,
    /// The dataset ID.
    pub dataset: String,
}

impl DatasetId {
    /// Borrows this ID as a [`DatasetRef`].
    pub fn as_ref(&self) -> DatasetRef<'_> {
        DatasetRef::new(&self.project, &self.dataset)
    }
}

impl From<DatasetRef<'_>> for DatasetId {
    fn from(id: DatasetRef<'_>) -> Self {
        DatasetId {
            project: id.project.to_owned(),
            dataset: id.dataset.to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::RoundingMode;

    #[test]
    fn rounding_mode_is_named_in_any_case_and_returns_its_canonical_spelling() {
        assert_eq!(
            RoundingMode::from_name("round_half_even"),
            Some(RoundingMode::HalfEven)
        );
        assert_eq!(
            RoundingMode::from_name("Round_Half_Away_From_Zero").map(RoundingMode::as_str),
            Some("ROUND_HALF_AWAY_FROM_ZERO")
        );
        for refused in ["", " ROUND_HALF_EVEN", "ROUNDING_MODE_UNSPECIFIED"] {
            assert_eq!(RoundingMode::from_name(refused), None, "{refused:?}");
        }
    }
}

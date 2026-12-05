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
    Bool,
    Int32,
    Int64,
    Uint32,
    Uint64,
    Float32,
    Float64,
    Numeric,
    BigNumeric,
    String,
    Bytes,
    Date,
    Datetime,
    Time,
    Timestamp,
    Json,
    Interval,
    Geography,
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
    /// width (`INT32`) for messages, and [`ScalarType::is_sql_type`] refuses them.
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

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ColumnType {
    Scalar(ScalarType),
    Array(Box<ColumnType>),
    Struct(Vec<StoredField>),
}

impl ColumnType {
    /// The type a schema-change refusal names: a scalar's REST spelling,
    /// `RECORD` for a STRUCT and `ARRAY` for an ARRAY of any element.
    pub fn schema_type_name(&self) -> &'static str {
        match self {
            ColumnType::Scalar(s) => s.legacy_type_name(),
            ColumnType::Struct(_) => "RECORD",
            ColumnType::Array(_) => "ARRAY",
        }
    }

    /// The GoogleSQL type, whose `type_name` is the spelling every service
    /// message uses -- `INT64`, not the REST schema's `INTEGER`.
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
    pub name: String,
    pub ty: ColumnType,
    pub required: bool,
}

/// A column's written type parameters: `STRING(L)`/`BYTES(L)` or
/// `NUMERIC(P, S)`/`BIGNUMERIC(P, S)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypeParams {
    MaxLength(i64),
    Numeric { precision: i64, scale: i64 },
}

impl TypeParams {
    /// The parameters as a schema-change refusal spells them after the type
    /// name: `(L)`, `(P)` or `(P, S)`.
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

    /// Whether these parameters may annotate `ty`, refused as DDL refuses them.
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
    pub parameters: Option<TypeParams>,
    pub children: Vec<StoredTypeParameters>,
}

impl StoredTypeParameters {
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredColumn {
    pub name: Arc<str>,
    pub ty: ColumnType,
    pub required: bool,
    pub type_params: StoredTypeParameters,
}

/// The properties of a stored field that its type does not carry, keyed by
/// name. `explicit_nullable` records a `NULLABLE` mode that was spelled rather
/// than defaulted; `collation_name` distinguishes a collation never written
/// from one written empty.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FieldMetadata {
    pub name: String,
    pub explicit_nullable: bool,
    pub description: Option<String>,
    pub range_element_type: Option<String>,
    pub collation_name: CollationName,
    /// Nested numeric fields inherit this once, when their table or column is
    /// created; a table stores its top-level columns' modes beside its columns.
    pub rounding_mode: Option<RoundingMode>,
    pub fields: Vec<FieldMetadata>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RoundingMode {
    #[default]
    HalfAwayFromZero,
    HalfEven,
}

impl RoundingMode {
    /// The REST and `INFORMATION_SCHEMA` spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::HalfAwayFromZero => "ROUND_HALF_AWAY_FROM_ZERO",
            Self::HalfEven => "ROUND_HALF_EVEN",
        }
    }
}

/// Declared from finest to coarsest, which is the order `Ord` compares.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum TimeGranularity {
    Hour,
    Day,
    Month,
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PartitionKind {
    TimeColumn {
        column: String,
        granularity: TimeGranularity,
    },
    IngestionTime {
        granularity: TimeGranularity,
    },
    IntegerRange {
        column: String,
        start: i64,
        end: i64,
        interval: i64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Partitioning {
    pub kind: PartitionKind,
    pub require_partition_filter: bool,
    pub expiration_ms: Option<i64>,
}

/// A `FOREIGN KEY ... NOT ENFORCED` constraint. `declared` distinguishes a
/// name the request wrote from a derived `fk$N` one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredForeignKey {
    pub name: String,
    pub declared: bool,
    pub columns: Vec<String>,
    /// `None` names a table in the constrained table's own dataset.
    pub referenced_dataset: Option<DatasetId>,
    pub referenced_table: String,
    pub referenced_columns: Vec<String>,
}

/// A dataset named by its owning project, borrowed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DatasetRef<'a> {
    pub project: &'a str,
    pub dataset: &'a str,
}

impl<'a> DatasetRef<'a> {
    pub fn new(project: &'a str, dataset: &'a str) -> Self {
        DatasetRef { project, dataset }
    }
}

impl std::fmt::Display for DatasetRef<'_> {
    /// `project:dataset`, as BigQuery's messages spell it. The GoogleSQL
    /// compliance corpus's flat catalog has no project, so its datasets are
    /// spelled bare.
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
    pub project: String,
    pub dataset: String,
}

impl DatasetId {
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

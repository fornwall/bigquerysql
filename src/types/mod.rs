//! The GoogleSQL type system as BigQuery uses it.
//!
//! [`Type`] is a resolved SQL type, one variant per BigQuery type: [`Type::Int64`],
//! [`Type::String`], [`Type::Array`] with its element type, [`Type::Struct`] with its
//! [`StructField`]s in order, and so on. Nested types are shared behind [`Arc`]s, so cloning
//! a type is cheap. [`Type::array_element`] and [`Type::struct_fields`] read a container's
//! contents without a `match`.
//!
//! A type prints as BigQuery spells it, such as `ARRAY<STRUCT<a INT64>>`, through
//! [`Display`](fmt::Display) or [`Type::type_name`]; [`Type::short_type_name`] abbreviates long
//! `STRUCT`s as BigQuery's error messages do. `==` compares types exactly, field names
//! included; [`Type::equals`] ignores the case of field names and [`Type::equivalent`] ignores
//! them altogether. [`type_is_assignable`] tells whether a value of one type may be stored in
//! a column, variable or parameter of another.
//!
//! What a column or parameter declares beyond its type lives beside it: written length,
//! precision and scale parameters in a [`TypeParameterTree`], and collations in a
//! [`Collation`]; [`AnalyzedType`] holds all three. The module also defines the enum, graph
//! and measure types that [`Type`] refers to.

use crate::ascii::EqIgnoreCase as _;
use crate::lexer::keyword::to_identifier_literal;
use std::borrow::Cow;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

mod graph;
mod measure;
#[cfg(test)]
pub(crate) mod sharing_tests;
mod structural;

pub(crate) use structural::{TypeComparisons, TypeIdentity, TypePairs};

pub use crate::analyzer::types::type_is_assignable;
pub use graph::{GraphElementKind, GraphElementType, GraphPathType, GraphPropertyType};
pub use measure::MeasureType;

/// A collation name other than the empty one and `und:ci`, which have variants of their own.
/// Only [`CollationName::new`] and [`Collation::named`] build one, so each collation has one
/// spelling.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CollationSpec(Arc<str>);

impl CollationSpec {
    /// The collation string as written.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::ops::Deref for CollationSpec {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
}

/// A written collation name, preserving the distinction between absent and explicitly empty.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub enum CollationName {
    /// No `COLLATE` clause was written.
    #[default]
    Unspecified,
    /// `COLLATE ''`, which BigQuery treats as no collation.
    Empty,
    /// `COLLATE 'und:ci'`, BigQuery's case-insensitive collation.
    UndCi,
    /// Any other written collation string; BigQuery rejects these.
    Other(CollationSpec),
}

impl CollationName {
    /// Classifies a collation string as written in SQL.
    pub fn new(spec: &str) -> Self {
        Self::known(spec).unwrap_or_else(|| Self::Other(CollationSpec(spec.into())))
    }

    fn known(spec: &str) -> Option<Self> {
        match spec {
            "" => Some(Self::Empty),
            "und:ci" => Some(Self::UndCi),
            _ => None,
        }
    }

    /// The written collation string, or `None` if none was written.
    pub fn spec(&self) -> Option<&str> {
        match self {
            Self::Unspecified => None,
            Self::Empty => Some(""),
            Self::UndCi => Some("und:ci"),
            Self::Other(spec) => Some(spec),
        }
    }

    /// The written string if BigQuery does not support it.
    pub(crate) fn unsupported_name(&self) -> Option<&str> {
        match self {
            Self::Unspecified | Self::Empty | Self::UndCi => None,
            Self::Other(spec) => Some(spec),
        }
    }

    /// Whether a `COLLATE` clause was written, even an empty one.
    pub fn is_specified(&self) -> bool {
        self != &Self::Unspecified
    }

    /// Whether this collation may annotate a value of `ty`: only `STRING` takes a written one.
    pub fn is_compatible_with(&self, ty: &Type) -> bool {
        match self {
            Self::Unspecified => true,
            Self::Empty | Self::UndCi | Self::Other(_) => ty == &Type::String,
        }
    }

    /// The collation analysis applies; an empty one applies none.
    pub fn into_collation(self) -> Collation {
        match self {
            Self::Unspecified | Self::Empty => Collation::Unspecified,
            Self::UndCi => Collation::UndCi,
            Self::Other(spec) => Collation::Named(spec),
        }
    }
}

pub(crate) const NUMERIC_MAX_PRECISION: i64 = 29;
pub(crate) const NUMERIC_MAX_SCALE: i64 = 9;
pub(crate) const BIGNUMERIC_MAX_PRECISION: i64 = 38;
pub(crate) const BIGNUMERIC_MAX_SCALE: i64 = 38;

/// Length or precision and scale parameters attached to a SQL type.
///
/// BigQuery has no column or variable with a `MAX` parameter, so only
/// [`analyze_type`](crate::analyze_type) returns one.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum TypeParameters {
    /// No parameters were written.
    #[default]
    Unspecified,
    /// The maximum length of `STRING(L)` or `BYTES(L)`.
    StringLength(i64),
    /// `STRING(MAX)` or `BYTES(MAX)`.
    MaxStringLength,
    /// The precision and scale of `NUMERIC(P[, S])` or `BIGNUMERIC(P[, S])`.
    NumericDigits {
        /// Total number of decimal digits.
        precision: i64,
        /// Number of digits after the decimal point; `0` when not written.
        scale: i64,
    },
    /// `BIGNUMERIC(MAX[, S])`.
    MaxNumericDigits {
        /// Number of digits after the decimal point; `0` when not written.
        scale: i64,
    },
}

/// A resolved type with its parameter tree and collation annotations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnalyzedType {
    /// The type.
    pub ty: Type,
    /// Written length, precision and scale parameters.
    pub type_parameters: TypeParameterTree,
    /// The collation written with the type.
    pub collation: Collation,
}

/// Type parameters arranged like the corresponding ARRAY or STRUCT type.
///
/// Nonempty children contain one ARRAY element entry or one entry per STRUCT field.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct TypeParameterTree {
    /// Parameters of this level of the type.
    pub parameters: TypeParameters,
    /// Parameters of the element or fields; empty when none are written.
    pub children: Vec<TypeParameterTree>,
}

impl TypeParameterTree {
    /// The parameters of the ARRAY element, child 0, or of the STRUCT field at `index`.
    pub fn child(&self, index: usize) -> &Self {
        static UNPARAMETERIZED: TypeParameterTree = TypeParameterTree {
            parameters: TypeParameters::Unspecified,
            children: Vec::new(),
        };
        self.children.get(index).unwrap_or(&UNPARAMETERIZED)
    }

    /// Whether neither this type nor one nested in it has parameters.
    pub fn is_unparameterized(&self) -> bool {
        !self.parameters.is_specified() && self.children.iter().all(Self::is_unparameterized)
    }

    /// Whether these parameters are valid for `ty` and its nested types.
    pub fn is_compatible_with(&self, ty: &Type) -> bool {
        self.parameters.is_compatible_with(ty)
            && children_fit(&self.children, ty, Self::is_compatible_with)
    }
}

/// Whether each of `children` fits its ARRAY element or STRUCT field of `ty`. No children fit
/// any type.
fn children_fit<T>(children: &[T], ty: &Type, fits: impl Fn(&T, &Type) -> bool) -> bool {
    match ty {
        _ if children.is_empty() => true,
        Type::Array(element) => matches!(children, [child] if fits(child, element)),
        Type::Struct(fields) => {
            children.len() == fields.len()
                && children
                    .iter()
                    .zip(fields.iter())
                    .all(|(child, field)| fits(child, &field.ty))
        }
        _ => false,
    }
}

impl TypeParameters {
    /// Whether any parameters were written.
    pub fn is_specified(self) -> bool {
        self != Self::Unspecified
    }

    /// Whether the length or precision is `MAX`.
    pub(crate) fn is_max(self) -> bool {
        matches!(self, Self::MaxStringLength | Self::MaxNumericDigits { .. })
    }

    /// Whether [`validate`](Self::validate) accepts these parameters for `ty`.
    pub fn is_compatible_with(self, ty: &Type) -> bool {
        self.validate(ty).is_ok()
    }

    /// Checks that `ty` takes these parameters: a length for `STRING` and `BYTES`, a precision
    /// and scale within the limits of `NUMERIC` or `BIGNUMERIC`.
    pub fn validate(self, ty: &Type) -> Result<(), String> {
        let inapplicable = || {
            Err(format!(
                "type parameters do not apply to a {} column",
                ty.type_name()
            ))
        };
        match self {
            Self::Unspecified => Ok(()),
            _ if matches!(ty, Type::Array(_) | Type::Struct(_)) => Err(
                "type parameters are only supported on STRING, BYTES, NUMERIC and BIGNUMERIC \
                 columns"
                    .to_owned(),
            ),
            Self::StringLength(_) | Self::MaxStringLength
                if !matches!(ty, Type::String | Type::Bytes) =>
            {
                inapplicable()
            }
            Self::StringLength(length) if length < 1 => Err(format!(
                "maximum length must be a positive integer, got {length}"
            )),
            Self::StringLength(_) | Self::MaxStringLength => Ok(()),
            Self::NumericDigits { scale, .. } | Self::MaxNumericDigits { scale } => {
                let (name, max_precision, max_scale) = match ty {
                    Type::Numeric => ("NUMERIC", NUMERIC_MAX_PRECISION, NUMERIC_MAX_SCALE),
                    Type::BigNumeric => {
                        ("BIGNUMERIC", BIGNUMERIC_MAX_PRECISION, BIGNUMERIC_MAX_SCALE)
                    }
                    _ => return inapplicable(),
                };
                if !(0..=max_scale).contains(&scale) {
                    return Err(format!(
                        "{name} scale must be between 0 and {max_scale}, got {scale}"
                    ));
                }
                let precisions = scale.max(1)..=max_precision + scale;
                match self {
                    Self::NumericDigits { precision, .. } if !precisions.contains(&precision) => {
                        Err(format!(
                            "{name} precision must be between {} and {}, got {precision}",
                            precisions.start(),
                            precisions.end()
                        ))
                    }
                    Self::MaxNumericDigits { .. } if ty == &Type::Numeric => {
                        Err("NUMERIC precision must be an integer".to_owned())
                    }
                    _ => Ok(()),
                }
            }
        }
    }

    /// The parameters as SQL, such as `(10, 2)`: empty when unspecified, and without a scale
    /// of 0.
    pub fn to_sql(self) -> String {
        match self {
            Self::Unspecified => String::new(),
            Self::StringLength(length) => format!("({length})"),
            Self::MaxStringLength | Self::MaxNumericDigits { scale: 0 } => "(MAX)".to_owned(),
            Self::NumericDigits {
                precision,
                scale: 0,
            } => format!("({precision})"),
            Self::NumericDigits { precision, scale } => format!("({precision}, {scale})"),
            Self::MaxNumericDigits { scale } => format!("(MAX, {scale})"),
        }
    }

    /// Renders the parameters as GoogleSQL's debug strings do, such as `(max_length=10)`.
    pub fn debug_string(self) -> Option<String> {
        match self {
            Self::Unspecified => None,
            Self::StringLength(length) => Some(format!("(max_length={length})")),
            Self::MaxStringLength => Some("(max_length=MAX)".to_owned()),
            Self::NumericDigits { precision, scale } => {
                Some(format!("(precision={precision},scale={scale})"))
            }
            Self::MaxNumericDigits { scale } => Some(format!("(precision=MAX,scale={scale})")),
        }
    }
}

/// Written collation names arranged by ARRAY element or STRUCT field.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CollationNameTree {
    /// The collation written at this level.
    pub name: CollationName,
    /// Collations of the element or fields; empty when none are written.
    pub children: Vec<CollationNameTree>,
}

impl CollationNameTree {
    /// The collation analysis applies for this tree.
    pub fn collation(&self) -> Collation {
        if self.name.is_specified() {
            self.name.clone().into_collation()
        } else if self.children.is_empty() {
            Collation::Unspecified
        } else {
            Collation::Children(self.children.iter().map(Self::collation).collect())
        }
    }

    /// The tree that writes `collation`.
    pub fn from_collation(collation: &Collation) -> Self {
        if !collation.is_specified() {
            return Self::default();
        }
        match collation {
            Collation::Unspecified => Self::default(),
            Collation::UndCi => Self {
                name: CollationName::UndCi,
                children: Vec::new(),
            },
            Collation::Named(name) => Self {
                name: CollationName::Other(name.clone()),
                children: Vec::new(),
            },
            Collation::Children(children) => Self {
                name: CollationName::Unspecified,
                children: children.iter().map(Self::from_collation).collect(),
            },
        }
    }

    /// Whether each written collation annotates a `STRING` at its position in `ty`.
    pub fn is_compatible_with(&self, ty: &Type) -> bool {
        self.name.is_compatible_with(ty)
            && children_fit(&self.children, ty, Self::is_compatible_with)
    }
}

/// Resolved collation metadata for a scalar or nested type.
#[derive(Debug, Clone, Default)]
pub enum Collation {
    /// No collation.
    #[default]
    Unspecified,
    /// A collation BigQuery does not support, kept for the error that names it. `und:ci` is
    /// always [`Collation::UndCi`].
    Named(CollationSpec),
    /// `und:ci`, BigQuery's case-insensitive collation.
    UndCi,
    /// Collations of an `ARRAY` element or of each `STRUCT` field.
    Children(Arc<[Collation]>),
}

impl Collation {
    /// The collation a written collation string applies.
    pub fn named(spec: &str) -> Self {
        CollationName::new(spec).into_collation()
    }

    /// The collation's name if BigQuery does not support it.
    pub(crate) fn unsupported_name(&self) -> Option<&str> {
        match self {
            Self::Named(spec) => Some(spec),
            Self::Unspecified | Self::UndCi | Self::Children(_) => None,
        }
    }

    /// The collation's name, unless it is unspecified or nested.
    pub fn scalar_name(&self) -> Option<&str> {
        match self {
            Self::Named(spec) => Some(spec),
            Self::UndCi => Some("und:ci"),
            Self::Unspecified | Self::Children(_) => None,
        }
    }

    #[must_use]
    /// The collation of an `ARRAY` element or the `index`th `STRUCT` field.
    pub fn child(&self, index: usize) -> Self {
        match self {
            Self::Children(children) => children.get(index).cloned().unwrap_or_default(),
            Self::Unspecified | Self::Named(_) | Self::UndCi => Self::Unspecified,
        }
    }

    /// Whether any collation applies at this level or below.
    pub fn is_specified(&self) -> bool {
        match self {
            Self::Unspecified => false,
            Self::Named(_) | Self::UndCi => true,
            Self::Children(children) => children.iter().any(Self::is_specified),
        }
    }

    /// Whether each collation annotates a `STRING` at its position in `ty`.
    pub fn is_compatible_with(&self, ty: &Type) -> bool {
        match self {
            Self::Named(_) | Self::UndCi => ty == &Type::String,
            Self::Children(children) if self.is_specified() => {
                children_fit(children, ty, Self::is_compatible_with)
            }
            Self::Unspecified | Self::Children(_) => true,
        }
    }
}

impl PartialEq for Collation {
    fn eq(&self, other: &Self) -> bool {
        if !self.is_specified() || !other.is_specified() {
            return !self.is_specified() && !other.is_specified();
        }
        match (self, other) {
            (Self::Children(left), Self::Children(right)) => left == right,
            (Self::Children(_), _) | (_, Self::Children(_)) => false,
            _ => self.scalar_name() == other.scalar_name(),
        }
    }
}

impl Eq for Collation {}

impl Hash for Collation {
    fn hash<H: Hasher>(&self, state: &mut H) {
        match self {
            Self::Named(_) | Self::UndCi => {
                1_u8.hash(state);
                self.scalar_name().hash(state);
            }
            Self::Children(children) if self.is_specified() => {
                3_u8.hash(state);
                children.hash(state);
            }
            Self::Unspecified | Self::Children(_) => 0_u8.hash(state),
        }
    }
}

/// A resolved SQL type, independent of execution-engine representations.
///
/// Length, precision, and collation annotations are represented separately.
#[derive(Debug, Clone)]
pub enum Type {
    /// `INT32`, which BigQuery SQL cannot name; only a catalog has columns of it.
    Int32,
    /// `INT64`.
    Int64,
    /// `UINT32`, which BigQuery SQL cannot name; only a catalog has columns of it.
    Uint32,
    /// `UINT64`, which BigQuery SQL cannot name; only a catalog has columns of it.
    Uint64,
    /// `BOOL`.
    Bool,
    /// `FLOAT32`.
    Float32,
    /// `FLOAT64`.
    Float64,
    /// `STRING`.
    String,
    /// `BYTES`.
    Bytes,
    /// `DATE`.
    Date,
    /// The date part argument of functions like `DATE_TRUNC`, such as `YEAR`.
    DatePart,
    /// The mode argument of `NORMALIZE`, such as `NFC`.
    NormalizeMode,
    /// The type of an argument such as the rounding mode of `ROUND`.
    Enum(&'static EnumType),
    /// `ARRAY<T>`.
    Array(Arc<Type>),
    /// `STRUCT<...>`, with fields in order.
    Struct(Arc<Vec<StructField>>),
    /// `TIMESTAMP`.
    Timestamp,
    /// `TIME`.
    Time,
    /// `DATETIME`.
    Datetime,
    /// `GEOGRAPHY`.
    Geography,
    /// `NUMERIC`.
    Numeric,
    /// `BIGNUMERIC`.
    BigNumeric,
    /// `JSON`.
    Json,
    /// `INTERVAL`.
    Interval,
    /// `RANGE<T>`.
    Range(Arc<Type>),
    /// A property graph node or edge.
    GraphElement(Arc<GraphElementType>),
    /// A property graph path.
    GraphPath(Arc<GraphPathType>),
    /// A measure, whose values are only usable through aggregation.
    Measure(Arc<MeasureType>),
}

impl PartialEq for Type {
    fn eq(&self, other: &Self) -> bool {
        structural::equal(self, other, structural::Comparison::Exact)
    }
}

impl Eq for Type {}

impl Hash for Type {
    fn hash<H: Hasher>(&self, state: &mut H) {
        structural::hash(self, state);
    }
}

/// The type of a function argument or option that SQL writes as the name of one of a few values,
/// such as `ROUNDING_MODE`.
#[derive(Debug, PartialEq, Eq, Hash)]
pub struct EnumType {
    name: &'static str,
    values: &'static [(&'static str, i32)],
}

impl EnumType {
    pub(crate) const fn new(name: &'static str, values: &'static [(&'static str, i32)]) -> Self {
        EnumType { name, values }
    }

    /// The type's name in BigQuery's messages.
    pub fn name(&self) -> &'static str {
        self.name
    }

    /// The names of the values, each with its number.
    pub fn values(&self) -> &'static [(&'static str, i32)] {
        self.values
    }

    /// The number of the value named exactly `name`.
    pub fn find_number(&self, name: &str) -> Option<i32> {
        let mut values = self.values.iter();
        values
            .find(|(value, _)| *value == name)
            .map(|(_, number)| *number)
    }

    /// The name of the value numbered `number`.
    pub fn find_name(&self, number: i32) -> Option<&'static str> {
        let mut values = self.values.iter();
        values
            .find(|(_, value)| *value == number)
            .map(|(name, _)| *name)
    }
}

/// A STRUCT field with an optional name and a resolved SQL type.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct StructField {
    /// The field name; `None` for an anonymous field such as in `STRUCT<INT64>`.
    pub name: Option<String>,
    /// The field type.
    pub ty: Type,
}

impl StructField {
    /// A named field.
    pub fn named(name: impl Into<String>, ty: Type) -> StructField {
        StructField {
            name: Some(name.into()),
            ty,
        }
    }

    /// An anonymous field.
    pub fn unnamed(ty: Type) -> StructField {
        StructField { name: None, ty }
    }
}

macro_rules! date_timestamp_parts {
    (
        $(#[$enum_meta:meta])*
        pub enum DateTimestampPart {
            $($variant:ident = $number:literal => $name:literal,)+
        }
    ) => {
        $(#[$enum_meta])*
        pub enum DateTimestampPart {
            $(#[doc = concat!("`", $name, "`.")] $variant = $number,)+
        }

        impl DateTimestampPart {
            pub(crate) const ALL: &'static [DateTimestampPart] =
                &[$(DateTimestampPart::$variant),+];

            /// The part's SQL keyword, such as `WEEK_MONDAY`.
            pub fn name(self) -> &'static str {
                match self {
                    $(DateTimestampPart::$variant => $name,)+
                }
            }
        }
    };
}

date_timestamp_parts! {
    /// A date or time part argument, as in `EXTRACT(YEAR FROM d)` or `DATE_TRUNC(d, MONTH)`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum DateTimestampPart {
        Year = 1 => "YEAR",
        Month = 2 => "MONTH",
        Day = 3 => "DAY",
        DayOfWeek = 4 => "DAYOFWEEK",
        DayOfYear = 5 => "DAYOFYEAR",
        Quarter = 6 => "QUARTER",
        Hour = 7 => "HOUR",
        Minute = 8 => "MINUTE",
        Second = 9 => "SECOND",
        Millisecond = 10 => "MILLISECOND",
        Microsecond = 11 => "MICROSECOND",
        Nanosecond = 12 => "NANOSECOND",
        Picosecond = 25 => "PICOSECOND",
        Date = 13 => "DATE",
        Week = 14 => "WEEK",
        Datetime = 15 => "DATETIME",
        Time = 16 => "TIME",
        IsoYear = 17 => "ISOYEAR",
        IsoWeek = 18 => "ISOWEEK",
        WeekMonday = 19 => "WEEK_MONDAY",
        WeekTuesday = 20 => "WEEK_TUESDAY",
        WeekWednesday = 21 => "WEEK_WEDNESDAY",
        WeekThursday = 22 => "WEEK_THURSDAY",
        WeekFriday = 23 => "WEEK_FRIDAY",
        WeekSaturday = 24 => "WEEK_SATURDAY",
    }
}

/// The Unicode normalization form `NORMALIZE` and `NORMALIZE_AND_CASEFOLD` apply.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NormalizeMode {
    /// Canonical composition.
    Nfc = 0,
    /// Compatibility composition.
    Nfkc = 1,
    /// Canonical decomposition.
    Nfd = 2,
    /// Compatibility decomposition.
    Nfkd = 3,
}

impl NormalizeMode {
    /// The SQL keyword, such as `NFC`.
    pub fn to_sql(self) -> &'static str {
        match self {
            Self::Nfc => "NFC",
            Self::Nfkc => "NFKC",
            Self::Nfd => "NFD",
            Self::Nfkd => "NFKD",
        }
    }

    pub(crate) fn parse(name: &str) -> Option<NormalizeMode> {
        [Self::Nfc, Self::Nfkc, Self::Nfd, Self::Nfkd]
            .into_iter()
            .find(|mode| mode.to_sql().eq_ignore_case(name))
    }
}

impl DateTimestampPart {
    pub(crate) fn to_sql(self) -> &'static str {
        match self {
            DateTimestampPart::WeekMonday => "WEEK(MONDAY)",
            DateTimestampPart::WeekTuesday => "WEEK(TUESDAY)",
            DateTimestampPart::WeekWednesday => "WEEK(WEDNESDAY)",
            DateTimestampPart::WeekThursday => "WEEK(THURSDAY)",
            DateTimestampPart::WeekFriday => "WEEK(FRIDAY)",
            DateTimestampPart::WeekSaturday => "WEEK(SATURDAY)",
            other => other.name(),
        }
    }

    pub(crate) fn is_named_weekday(self) -> bool {
        self.to_sql() != self.name()
    }

    pub(crate) fn parse(name: &str) -> Option<DateTimestampPart> {
        DateTimestampPart::ALL
            .iter()
            .copied()
            .find(|p| p.name().eq_ignore_case(name))
    }
}

impl Type {
    /// Compares types using case-insensitive STRUCT field names, treating absent names as empty.
    pub fn equals(&self, other: &Type) -> bool {
        structural::equal(self, other, structural::Comparison::Equals)
    }

    /// Compares types structurally while ignoring STRUCT field names.
    pub fn equivalent(&self, other: &Type) -> bool {
        structural::equal(self, other, structural::Comparison::Equivalent)
    }

    pub(crate) fn same_argument_key(&self, other: &Type) -> bool {
        structural::equal(self, other, structural::Comparison::ArgumentKey)
    }

    /// The element type of an `ARRAY`.
    pub fn array_element(&self) -> Option<&Type> {
        match self {
            Type::Array(element) => Some(element),
            _ => None,
        }
    }

    /// The fields of a `STRUCT`.
    pub fn struct_fields(&self) -> Option<&[StructField]> {
        match self {
            Type::Struct(fields) => Some(fields),
            _ => None,
        }
    }

    /// The number and the internal name of the type's kind in GoogleSQL's `TypeKind`.
    fn kind_and_name(&self) -> (u8, &'static str) {
        match self {
            Type::Int32 => (1, "INT32"),
            Type::Int64 => (2, "INT64"),
            Type::Uint32 => (3, "UINT32"),
            Type::Uint64 => (4, "UINT64"),
            Type::Bool => (5, "BOOL"),
            Type::Float32 => (6, "FLOAT"),
            Type::Float64 => (7, "DOUBLE"),
            Type::String => (8, "STRING"),
            Type::Bytes => (9, "BYTES"),
            Type::Date => (10, "DATE"),
            Type::DatePart | Type::NormalizeMode | Type::Enum(_) => (15, "ENUM"),
            Type::Array(_) => (16, "ARRAY"),
            Type::Struct(_) => (17, "STRUCT"),
            Type::Timestamp => (19, "TIMESTAMP"),
            Type::Time => (20, "TIME"),
            Type::Datetime => (21, "DATETIME"),
            Type::Geography => (22, "GEOGRAPHY"),
            Type::Numeric => (23, "NUMERIC"),
            Type::BigNumeric => (24, "BIGNUMERIC"),
            Type::Json => (26, "JSON"),
            Type::Interval => (27, "INTERVAL"),
            Type::Range(_) => (29, "RANGE"),
            Type::GraphElement(_) => (30, "GRAPH_ELEMENT"),
            Type::GraphPath(_) => (33, "GRAPH_PATH"),
            Type::Measure(_) => (34, "MEASURE"),
        }
    }

    pub(crate) fn kind(&self) -> u8 {
        self.kind_and_name().0
    }

    pub(crate) fn internal_name(&self) -> &'static str {
        self.kind_and_name().1
    }

    pub(crate) fn external_name(&self) -> &'static str {
        match self {
            Type::Float32 => "FLOAT32",
            Type::Float64 => "FLOAT64",
            other => other.internal_name(),
        }
    }

    /// Whether GoogleSQL calls the type simple: a scalar other than an enum or a range.
    pub fn is_simple_type(&self) -> bool {
        !matches!(
            self,
            Type::DatePart
                | Type::NormalizeMode
                | Type::Enum(_)
                | Type::Array(_)
                | Type::Struct(_)
                | Type::Range(_)
                | Type::GraphElement(_)
                | Type::GraphPath(_)
                | Type::Measure(_)
        )
    }

    pub(crate) fn is_numeric(&self) -> bool {
        matches!(
            self,
            Type::Int32
                | Type::Int64
                | Type::Uint32
                | Type::Uint64
                | Type::Float32
                | Type::Float64
                | Type::Numeric
                | Type::BigNumeric
        )
    }

    pub(crate) fn is_composite(&self) -> bool {
        matches!(self, Type::Array(_) | Type::Struct(_))
    }

    /// Whether this is a `STRUCT`, or an `ARRAY` of one at any depth.
    pub(crate) fn nests_fields(&self) -> bool {
        match self {
            Type::Struct(_) => true,
            Type::Array(element) => element.nests_fields(),
            _ => false,
        }
    }

    /// The type name BigQuery error messages use, abbreviating `STRUCT`s after three fields.
    // Messages call this from a hundred sites; inlined, each copied the string allocation.
    #[cold]
    pub fn short_type_name(&self) -> String {
        self.name_in(NameStyle::Message).into_owned()
    }

    pub(crate) fn internal_short_type_name(&self) -> String {
        self.name_in(NameStyle::InternalMessage).into_owned()
    }

    /// The full BigQuery type name, such as `ARRAY<STRUCT<a INT64>>`; also [`Display`](fmt::Display).
    pub fn type_name(&self) -> String {
        self.name_in(NameStyle::Sql).into_owned()
    }

    /// The full type name in GoogleSQL's internal spelling, which writes `FLOAT64` as `DOUBLE`
    /// and `FLOAT32` as `FLOAT`.
    pub fn internal_type_name(&self) -> String {
        self.name_in(NameStyle::Internal).into_owned()
    }

    /// The type as GoogleSQL's debug strings of resolved trees print it.
    pub fn debug_string(&self) -> String {
        self.name_in(NameStyle::Debug).into_owned()
    }

    fn name_in(&self, style: NameStyle) -> Cow<'static, str> {
        let enum_name = |name, descriptor_name| match style {
            NameStyle::Debug => Cow::Owned(format!("ENUM<{descriptor_name}>")),
            _ => Cow::Borrowed(name),
        };
        Cow::Owned(match self {
            Type::Array(element) => format!("ARRAY<{}>", element.name_in(style)),
            Type::Range(element) => format!("RANGE<{}>", element.name_in(style)),
            Type::Measure(measure) => {
                format!("MEASURE<{}>", measure.result_type().name_in(style))
            }
            Type::Struct(fields) => name_with_fields(
                "STRUCT<".to_string(),
                fields
                    .iter()
                    .map(|field| (field.name.as_deref(), &field.ty)),
                style.field_limit(),
                |ty| ty.name_in(style),
            ),
            Type::GraphElement(element) => element.name_in(style),
            Type::GraphPath(path) => path.name_in(style),
            Type::DatePart => {
                return enum_name("DATE_TIME_PART", "googlesql.functions.DateTimestampPart");
            }
            Type::NormalizeMode => {
                return enum_name("NORMALIZE_MODE", "googlesql.functions.NormalizeMode");
            }
            Type::Enum(enum_type) => return enum_name(enum_type.name, enum_type.name),
            scalar => {
                return Cow::Borrowed(match style {
                    NameStyle::Sql | NameStyle::Message => scalar.external_name(),
                    _ => scalar.internal_name(),
                });
            }
        })
    }
}

/// How to write the name of a type.
#[derive(Clone, Copy, PartialEq, Eq)]
enum NameStyle {
    /// In full, as BigQuery SQL names it.
    Sql,
    /// As BigQuery's messages do: with at most three fields.
    Message,
    /// As `Sql`, but with GoogleSQL's internal names of the floating point types.
    Internal,
    /// As `Message`, with those internal names.
    InternalMessage,
    /// In full, as GoogleSQL's debug strings do.
    Debug,
}

impl NameStyle {
    fn field_limit(self) -> usize {
        match self {
            NameStyle::Message | NameStyle::InternalMessage => 3,
            NameStyle::Sql | NameStyle::Internal | NameStyle::Debug => usize::MAX,
        }
    }
}

/// Spells a `STRUCT` type from field names and already spelled field types, quoting names
/// that need it.
pub fn struct_type_name<'a>(fields: impl IntoIterator<Item = (Option<&'a str>, String)>) -> String {
    name_with_fields("STRUCT<".to_string(), fields, usize::MAX, |ty| ty)
}

/// `out`, which ends in `<`, completed with the names and types of `fields`, or of the first
/// `limit` of them.
fn name_with_fields<'a, T, N: AsRef<str>>(
    mut out: String,
    fields: impl IntoIterator<Item = (Option<&'a str>, T)>,
    limit: usize,
    type_name: impl Fn(T) -> N,
) -> String {
    for (index, (name, ty)) in fields.into_iter().enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        if index == limit {
            out.push_str("...");
            break;
        }
        if let Some(name) = name {
            out.push_str(&to_identifier_literal(name));
            out.push(' ');
        }
        out.push_str(type_name(ty).as_ref());
    }
    out.push('>');
    out
}

impl fmt::Display for Type {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.name_in(NameStyle::Sql))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_collation_fits_the_strings_of_the_annotated_type() {
        let pair = Type::Struct(Arc::new(vec![
            StructField::named("s", Type::String),
            StructField::named("n", Type::Int64),
        ]));
        let strings = Type::Array(Arc::new(Type::String));
        let nested =
            |children: &[Collation]| Collation::Children(children.iter().cloned().collect());
        let nothing = nested(&[Collation::Unspecified]);
        for (collation, ty, fits) in [
            (
                nested(&[Collation::UndCi, Collation::Unspecified]),
                &pair,
                true,
            ),
            (
                nested(&[Collation::Unspecified, Collation::UndCi]),
                &pair,
                false,
            ),
            (nested(&[Collation::UndCi]), &pair, false),
            (nested(&[Collation::UndCi]), &strings, true),
            (Collation::UndCi, &strings, false),
            (Collation::UndCi, &Type::String, true),
            (nothing.clone(), &Type::Int64, true),
        ] {
            assert_eq!(collation.is_compatible_with(ty), fits, "{collation:?} {ty}");
        }
        assert_eq!(nothing, Collation::Unspecified);
    }
}

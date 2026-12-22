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
//! [`Collation`]; [`AnalyzedType`] holds all three. The module also defines the protocol
//! buffer, enum, graph and measure types that [`Type`] refers to.

use crate::ascii::EqIgnoreCase as _;
use crate::ascii::NameSet;
use crate::lexer::keyword::to_identifier_literal;
use std::borrow::Cow;
use std::collections::HashSet;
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
        if !self.parameters.is_compatible_with(ty) {
            return false;
        }
        if self.children.is_empty() {
            return true;
        }
        children_match(&self.children, ty, Self::is_compatible_with)
    }
}

fn children_match<T>(children: &[T], ty: &Type, fits: impl Fn(&T, &Type) -> bool) -> bool {
    match ty {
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

    /// Renders the parameters as resolved-tree dumps do, such as `(max_length=10)`.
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
        if !self.name.is_compatible_with(ty) {
            return false;
        }
        if self.children.is_empty() {
            return true;
        }
        children_match(&self.children, ty, Self::is_compatible_with)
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
        if !self.is_specified() {
            return true;
        }
        match (self, ty) {
            (Self::Named(_) | Self::UndCi, Type::String) => true,
            (Self::Children(children), _) => children_match(children, ty, Self::is_compatible_with),
            _ => false,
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
    /// `INT32`, which BigQuery SQL cannot name; values arise from catalogs and protos.
    Int32,
    /// `INT64`.
    Int64,
    /// `UINT32`, which BigQuery SQL cannot name; values arise from catalogs and protos.
    Uint32,
    /// `UINT64`, which BigQuery SQL cannot name; values arise from catalogs and protos.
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
    /// A protocol buffer enum or a builtin enum-valued argument type.
    Enum(Arc<EnumType>),
    /// `ARRAY<T>`.
    Array(Arc<Type>),
    /// `STRUCT<...>`, with fields in order.
    Struct(Arc<Vec<StructField>>),
    /// A protocol buffer message.
    Proto(Arc<ProtoType>),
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
    /// `UUID`.
    Uuid,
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

/// An enum type: a protocol buffer enum, or a builtin enum such as `ROUNDING_MODE`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EnumType {
    descriptor_name: String,
    values: Box<[EnumValue]>,
    opaque: bool,
}

impl EnumType {
    /// A protocol buffer enum with its full name and values.
    ///
    /// # Panics
    ///
    /// If `descriptor_name` is empty.
    pub fn from_proto(descriptor_name: impl Into<String>, values: Vec<EnumValue>) -> Self {
        Self::build(descriptor_name, values, false)
    }

    /// A builtin enum that SQL writes as string literals and that integers do not coerce to.
    ///
    /// # Panics
    ///
    /// If `sql_name` is empty.
    pub fn opaque(sql_name: impl Into<String>, values: Vec<EnumValue>) -> Self {
        Self::build(sql_name, values, true)
    }

    fn build(descriptor_name: impl Into<String>, values: Vec<EnumValue>, opaque: bool) -> Self {
        let descriptor_name = descriptor_name.into();
        assert!(!descriptor_name.is_empty(), "an enum type must have a name");
        EnumType {
            descriptor_name,
            values: values.into(),
            opaque,
        }
    }

    /// The enum's full name, such as `pkg.Color` or `ROUNDING_MODE`.
    pub fn descriptor_name(&self) -> &str {
        &self.descriptor_name
    }

    /// The declared values.
    pub fn values(&self) -> &[EnumValue] {
        &self.values
    }

    /// Whether this is a builtin enum rather than a protocol buffer enum.
    pub(crate) fn is_opaque(&self) -> bool {
        self.opaque
    }

    /// The number of the value named exactly `name`.
    pub fn find_number(&self, name: &str) -> Option<i32> {
        self.values
            .iter()
            .find(|value| value.name == name)
            .map(|value| value.number)
    }

    /// The name of the first value numbered `number`.
    pub fn find_name(&self, number: i32) -> Option<&str> {
        self.values
            .iter()
            .find(|value| value.number == number)
            .map(|value| value.name.as_str())
    }
}

/// One named value of an [`EnumType`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EnumValue {
    /// The value's name.
    pub name: String,
    /// The value's number.
    pub number: i32,
}

impl EnumValue {
    /// # Panics
    ///
    /// If `name` is empty.
    pub fn new(name: impl Into<String>, number: i32) -> Self {
        let name = name.into();
        assert!(!name.is_empty(), "an enum value must have a name");
        EnumValue { name, number }
    }
}

/// A protocol buffer message type, with the fields and extensions SQL can read.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ProtoType {
    descriptor_name: String,
    fields: Box<[ProtoField]>,
}

impl ProtoType {
    /// A message type without fields.
    ///
    /// # Panics
    ///
    /// If `descriptor_name` is empty.
    pub fn new(descriptor_name: impl Into<String>) -> Self {
        Self::with_fields(descriptor_name, Vec::new())
    }

    /// A message type with its fields and extensions.
    ///
    /// # Panics
    ///
    /// If `descriptor_name` is empty, or two fields share a tag number or two non-extension
    /// fields share a case-insensitive name.
    pub fn with_fields(descriptor_name: impl Into<String>, fields: Vec<ProtoField>) -> Self {
        let descriptor_name = descriptor_name.into();
        assert!(
            !descriptor_name.is_empty(),
            "a proto type must have a descriptor name"
        );
        let mut numbers = HashSet::with_capacity(fields.len());
        let mut names = NameSet::default();
        for field in &fields {
            assert!(
                numbers.insert(field.number),
                "a proto type cannot use tag number {} twice",
                field.number,
            );
            assert!(
                field.extension.is_some() || names.insert(&field.name),
                "a proto type cannot declare field `{}` twice",
                field.name,
            );
        }
        ProtoType {
            descriptor_name,
            fields: fields.into(),
        }
    }

    /// The message's full name, such as `pkg.Message`.
    pub fn descriptor_name(&self) -> &str {
        &self.descriptor_name
    }

    /// The fields and extensions, in declaration order.
    pub fn fields(&self) -> &[ProtoField] {
        &self.fields
    }

    /// The non-extension field named `name`, compared case-insensitively.
    pub fn find_field(&self, name: &str) -> Option<&ProtoField> {
        self.fields
            .iter()
            .find(|field| field.extension.is_none() && field.name.eq_ignore_case(name))
    }

    /// The extension a parenthesized path such as `(pkg.ext)` names.
    pub(crate) fn find_extension(&self, path: &[&str]) -> ExtensionLookup<'_> {
        if let Some(field) = self.fields.iter().find(|field| {
            field
                .extension
                .as_deref()
                .is_some_and(|extension| extension.matches_path(path))
        }) {
            return ExtensionLookup::Found(field);
        }
        if let [written] = path
            && self.fields.iter().any(|field| {
                field
                    .extension
                    .as_deref()
                    .is_some_and(|extension| extension.is_whole_name(written))
            })
        {
            return ExtensionLookup::WholeNameAsOneIdentifier;
        }
        ExtensionLookup::NotFound
    }
}

/// The outcome of [`ProtoType::find_extension`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExtensionLookup<'a> {
    /// The extension the path names.
    Found(&'a ProtoField),
    /// The path is one quoted identifier spelling a whole dotted extension name, which BigQuery
    /// rejects.
    WholeNameAsOneIdentifier,
    /// No extension matches.
    NotFound,
}

#[derive(Debug, PartialEq, Eq, Hash)]
struct ExtensionName {
    name_path: Vec<String>,
    declared_in_a_message: bool,
}

impl ExtensionName {
    fn segments(&self) -> impl DoubleEndedIterator<Item = &str> {
        self.name_path.iter().flat_map(|part| part.split('.'))
    }

    fn matches_path(&self, written: &[&str]) -> bool {
        self.segments().eq(written.iter().copied()) || self.matches_scoped_path(written)
    }

    fn matches_scoped_path(&self, written: &[&str]) -> bool {
        if !self.declared_in_a_message {
            return false;
        }
        let Some((field_name, message)) = written.split_last() else {
            return false;
        };
        if message.is_empty() {
            return false;
        }
        let mut segments = self.segments();
        segments.next_back().is_some_and(|name| name == *field_name)
            && segments.eq(message.iter().flat_map(|part| part.split('.')))
    }

    fn is_whole_name(&self, written: &str) -> bool {
        self.segments().eq(written.split('.'))
    }
}

/// A field or extension of a [`ProtoType`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ProtoField {
    name: String,
    number: i32,
    ty: Type,
    cardinality: ProtoFieldCardinality,
    extension: Option<Arc<ExtensionName>>,
}

impl ProtoField {
    /// A regular field.
    ///
    /// # Panics
    ///
    /// If `name` is empty, `number` is not positive, or `ty` is an `ARRAY` exactly when
    /// `cardinality` is not [`Repeated`](ProtoFieldCardinality::Repeated).
    pub fn new(
        name: impl Into<String>,
        number: i32,
        ty: Type,
        cardinality: ProtoFieldCardinality,
    ) -> Self {
        Self::build(name.into(), number, ty, cardinality, None)
    }

    /// An extension declared at file scope in `package`.
    ///
    /// # Panics
    ///
    /// As [`ProtoField::new`].
    pub fn top_level_extension(
        package: impl IntoIterator<Item = impl Into<String>>,
        name: impl Into<String>,
        number: i32,
        ty: Type,
        cardinality: ProtoFieldCardinality,
    ) -> Self {
        Self::extension(package, name, false, number, ty, cardinality)
    }

    /// An extension declared inside `message`, named by its full path.
    ///
    /// # Panics
    ///
    /// As [`ProtoField::new`], or if `message` is empty.
    pub fn extension_in_message(
        message: impl IntoIterator<Item = impl Into<String>>,
        name: impl Into<String>,
        number: i32,
        ty: Type,
        cardinality: ProtoFieldCardinality,
    ) -> Self {
        Self::extension(message, name, true, number, ty, cardinality)
    }

    fn extension(
        scope: impl IntoIterator<Item = impl Into<String>>,
        name: impl Into<String>,
        declared_in_a_message: bool,
        number: i32,
        ty: Type,
        cardinality: ProtoFieldCardinality,
    ) -> Self {
        let mut name_path: Vec<String> = scope.into_iter().map(Into::into).collect();
        assert!(
            !declared_in_a_message || !name_path.is_empty(),
            "an extension declared in a message is qualified by that message's name"
        );
        let name = name.into();
        name_path.push(name.clone());
        Self::build(
            name,
            number,
            ty,
            cardinality,
            Some(
                ExtensionName {
                    name_path,
                    declared_in_a_message,
                }
                .into(),
            ),
        )
    }

    fn build(
        name: String,
        number: i32,
        ty: Type,
        cardinality: ProtoFieldCardinality,
        extension: Option<Arc<ExtensionName>>,
    ) -> Self {
        assert!(!name.is_empty(), "a proto field must have a name");
        assert!(number > 0, "a proto field tag number must be positive");
        assert_eq!(
            matches!(&ty, Type::Array(_)),
            cardinality == ProtoFieldCardinality::Repeated,
            "a repeated proto field has ARRAY type, and only a repeated field does"
        );
        ProtoField {
            name,
            number,
            ty,
            cardinality,
            extension,
        }
    }

    /// The field name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The tag number.
    pub fn number(&self) -> i32 {
        self.number
    }

    /// The SQL type of the field's value.
    pub fn ty(&self) -> &Type {
        &self.ty
    }

    /// Whether the field is optional, required or repeated.
    pub fn cardinality(&self) -> ProtoFieldCardinality {
        self.cardinality
    }

    /// The extension's qualified name, as its scope's path followed by its name; `None` for a
    /// regular field.
    pub fn extension_name_path(&self) -> Option<&[String]> {
        self.extension
            .as_deref()
            .map(|extension| extension.name_path.as_slice())
    }
}

/// A protocol buffer field's label.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProtoFieldCardinality {
    /// `optional`.
    Optional,
    /// `required`.
    Required,
    /// `repeated`; the field's type is an `ARRAY`.
    Repeated,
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
            Type::Proto(_) => (18, "PROTO"),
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
            Type::Uuid => (32, "UUID"),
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
                | Type::Proto(_)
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

    /// The type as resolved-tree dumps print it, in GoogleSQL's internal spelling.
    pub fn debug_string(&self) -> String {
        self.name_in(NameStyle::Debug).into_owned()
    }

    fn name_in(&self, style: NameStyle) -> Cow<'static, str> {
        let descriptor_name = |name: &str| match style {
            NameStyle::Sql | NameStyle::Internal => to_identifier_literal(name),
            NameStyle::Message | NameStyle::InternalMessage => name.to_string(),
            NameStyle::Debug => format!("{}<{name}>", self.internal_name()),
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
            Type::DatePart if style != NameStyle::Debug => return "DATE_TIME_PART".into(),
            Type::NormalizeMode if style != NameStyle::Debug => return "NORMALIZE_MODE".into(),
            Type::DatePart => descriptor_name("googlesql.functions.DateTimestampPart"),
            Type::NormalizeMode => descriptor_name("googlesql.functions.NormalizeMode"),
            Type::Enum(enum_type) => descriptor_name(&enum_type.descriptor_name),
            Type::Proto(proto) => descriptor_name(&proto.descriptor_name),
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
    /// As BigQuery's messages do: with at most three fields and descriptor names unquoted.
    Message,
    /// As `Sql`, but with GoogleSQL's internal names of the floating point types.
    Internal,
    /// As `Message`, with those internal names.
    InternalMessage,
    /// In full, as resolved-tree dumps do.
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
    fn is_numeric_is_upstreams_is_numerical() {
        #[rustfmt::skip]
        let cases = [
            (Type::Int32, true), (Type::Int64, true), (Type::Uint32, true), (Type::Uint64, true),
            (Type::Float32, true), (Type::Float64, true), (Type::Numeric, true), (Type::BigNumeric, true),
            (Type::Bool, false), (Type::Interval, false), (Type::Date, false), (Type::Timestamp, false),
            (Type::Json, false), (Type::Uuid, false),
        ];
        for (ty, numeric) in cases {
            assert_eq!(ty.is_numeric(), numeric, "{ty}");
        }
    }

    #[test]
    fn only_array_and_struct_are_composite() {
        #[rustfmt::skip]
        let composite = [
            Type::Array(Arc::new(Type::Int64)),
            Type::Struct(vec![StructField { name: Some("a".into()), ty: Type::Int64 }].into()),
            Type::Struct(Vec::new().into()),
        ];
        for ty in composite {
            assert!(ty.is_composite(), "{ty}");
        }
        #[rustfmt::skip]
        let whole = [
            Type::Range(Arc::new(Type::Date)),
            Type::GraphElement(GraphElementType::new(["g"], GraphElementKind::Node, Vec::new()).into()),
            Type::Json,
            Type::Proto(ProtoType::with_fields("pkg.Message", Vec::new()).into()),
            Type::Enum(EnumType::from_proto("pkg.TestEnum", vec![EnumValue::new("ZERO", 0)]).into()),
            Type::Int64,
        ];
        for ty in whole {
            assert!(!ty.is_composite(), "{ty}");
        }
    }

    #[test]
    fn an_empty_struct_is_composite() {
        assert!(Type::Struct(Vec::new().into()).is_composite());
    }

    #[test]
    fn a_proto_extension_path_is_matched_exactly_where_a_catalog_path_ignores_case() {
        #[rustfmt::skip]
        let descriptor = ProtoType::with_fields("pkg.Message", vec![
            ProtoField::new("value", 1, Type::Int64, ProtoFieldCardinality::Required),
            ProtoField::top_level_extension(["pkg"], "extension", 100, Type::String, ProtoFieldCardinality::Optional),
            ProtoField::extension_in_message(["pkg", "Holder"], "scoped", 101, Type::String, ProtoFieldCardinality::Optional),
        ]);
        let found = |path: &[&str]| match descriptor.find_extension(path) {
            ExtensionLookup::Found(field) => Some(field.number()),
            _ => None,
        };
        assert_eq!(found(&["pkg", "extension"]), Some(100));
        assert_eq!(
            descriptor.find_extension(&["pkg.extension"]),
            ExtensionLookup::WholeNameAsOneIdentifier,
            "upstream's Catalog::ConvertPathToProtoName returns \"\" for a path element holding a \
             '.', so resolver_expr.cc's FindExtensionFieldDescriptor cannot look the name up in \
             the pool and takes its own branch for it. `googlesql-frontend` under \
             `CATALOG_SAMPLE` answers `Specifying the fully qualified extension name as a quoted \
             identifier is disallowed: `googlesql_test.int_top_level_extension`` for SELECT \
             KitchenSink.(`googlesql_test.int_top_level_extension`) FROM TestTable"
        );
        assert_eq!(
            descriptor.find_extension(&["pkg.missing"]),
            ExtensionLookup::NotFound,
            "the rejection above is owed to a quoted whole name that *is* an extension of this \
             descriptor; upstream reaches it through DescriptorPool::FindExtensionByName and \
             answers `Extension `googlesql_test.nonexistent_ext` not found` otherwise, measured \
             the same way"
        );
        assert_eq!(
            found(&["pkg", "Holder", "scoped"]),
            Some(101),
            "the fully qualified spelling of an extension declared inside a message"
        );
        assert_eq!(
            found(&["pkg.Holder", "scoped"]),
            Some(101),
            "and the spelling that quotes the declaring message, which upstream resolves through \
             Resolver::FindMessageTypeForExtension rather than through the pool: \
             `googlesql-frontend` builds a tree for SELECT \
             KitchenSink.(`googlesql_test.KitchenSinkExtension`.int_extension) FROM TestTable"
        );
        assert_eq!(
            descriptor.find_extension(&["pkg", "Holder.scoped"]),
            ExtensionLookup::NotFound,
            "the extension field name is never the quoted half: upstream looks the last written \
             identifier up with Descriptor::FindExtensionByName, and answers `Extension \
             googlesql_test.`KitchenSinkExtension.int_extension` not found` for the mirror of \
             this"
        );
        assert_eq!(
            found(&["pkg", "extension", "extra"]),
            None,
            "a path longer than the registered one names nothing"
        );
        assert_eq!(
            found(&["pkg", "Extension"]),
            None,
            "an extension path names a proto descriptor symbol and is matched exactly, the way \
             upstream's DescriptorPool::FindExtensionByName does; `catalog::path_matches` walks \
             the same dotted segments but ignores ASCII case, and unifying the two walkers on \
             that rule would make two distinct registered extensions the same one"
        );
        assert_eq!(
            descriptor.find_field("VaLuE").unwrap().number(),
            1,
            "a non-extension field is found case-insensitively, so the two rules living side by \
             side in one descriptor is the decision and not an oversight"
        );
    }

    #[test]
    fn enum_and_proto_types_spell_their_descriptor_name() {
        #[rustfmt::skip]
        let enum_type = Type::Enum(EnumType::from_proto(
            "pkg.TestEnum",
            vec![EnumValue::new("ZERO", 0), EnumValue::new("ALIAS_ZERO", 0), EnumValue::new("ONE", 1)],
        ).into());
        let Type::Enum(descriptor) = &enum_type else {
            unreachable!()
        };
        assert_eq!(descriptor.find_number("ONE"), Some(1));
        assert_eq!(descriptor.find_name(0), Some("ZERO"));
        assert_eq!(enum_type.short_type_name(), "pkg.TestEnum");
        assert_eq!(enum_type.debug_string(), "ENUM<pkg.TestEnum>");
        assert_eq!(enum_type.to_string(), "`pkg.TestEnum`");

        #[rustfmt::skip]
        let proto_type = Type::Proto(ProtoType::with_fields(
            "pkg.Message",
            vec![
                ProtoField::new("value", 1, Type::Int64, ProtoFieldCardinality::Required),
                ProtoField::top_level_extension(["pkg"], "extension", 100, Type::String, ProtoFieldCardinality::Optional),
            ],
        ).into());
        assert_eq!(proto_type.short_type_name(), "pkg.Message");
        assert_eq!(proto_type.debug_string(), "PROTO<pkg.Message>");
        assert_eq!(proto_type.to_string(), "`pkg.Message`");
        let Type::Proto(descriptor) = &proto_type else {
            unreachable!()
        };
        assert_eq!(descriptor.find_field("VaLuE").unwrap().number(), 1);
        assert_eq!(
            descriptor.find_extension(&["pkg", "extension"]),
            ExtensionLookup::Found(&descriptor.fields()[1])
        );
    }

    #[test]
    fn bigquery_collations_keep_absent_empty_and_und_ci_distinct() {
        assert_eq!(CollationName::default(), CollationName::Unspecified);
        assert_eq!(
            CollationName::new(""),
            CollationName::Empty,
            "a written `COLLATE ''` is a spec BigQuery has, distinct from writing nothing"
        );
        assert_eq!(CollationName::new("und:ci"), CollationName::UndCi);
        assert!(CollationName::Empty.is_specified());
        assert!(!CollationName::Unspecified.is_specified());
        assert_eq!(Collation::default(), Collation::Unspecified);
        assert_eq!(
            Collation::named(""),
            Collation::Unspecified,
            "the empty spec annotates nothing, so it conflicts with nothing, unlike `binary`"
        );
        assert_eq!(Collation::named("und:ci"), Collation::UndCi);
        for outside in ["UND:CI", "en", "en:ci", "binary"] {
            assert_eq!(
                CollationName::new(outside).unsupported_name(),
                Some(outside),
                "`{outside}` is carried for the post-resolver rule, so resolver gates answer first"
            );
            assert_eq!(Collation::named(outside).unsupported_name(), Some(outside));
        }
        assert_ne!(Collation::named("en:ci"), Collation::named("fr:ci"));
        for ty in [Type::String, Type::Int64] {
            assert!(CollationName::Unspecified.is_compatible_with(&ty));
            assert_eq!(
                CollationName::Empty.is_compatible_with(&ty),
                ty == Type::String,
                "a written spec annotates a STRING and nothing else, empty or not"
            );
            assert_eq!(
                CollationName::UndCi.is_compatible_with(&ty),
                ty == Type::String
            );
        }
        assert!(!Collation::Unspecified.is_specified());
        assert!(Collation::named("binary").is_specified());
        assert!(Collation::UndCi.is_specified());
        let empty_children = Collation::Children(vec![Collation::Unspecified].into());
        assert!(
            !empty_children.is_specified(),
            "an all-unspecified child tree carries no annotation"
        );
        assert_eq!(
            empty_children,
            Collation::Unspecified,
            "the normalized contract has one empty semantic state"
        );
    }

    #[test]
    fn collation_shape_follows_the_annotated_type() {
        #[rustfmt::skip]
        let pair = Type::Struct(vec![
            StructField { name: Some("s".into()), ty: Type::String },
            StructField { name: Some("n".into()), ty: Type::Int64 },
        ].into());
        let nested = Collation::Children(vec![Collation::UndCi, Collation::Unspecified].into());
        assert!(nested.is_compatible_with(&pair));
        assert!(!nested.is_compatible_with(&Type::String));
        assert!(!Collation::UndCi.is_compatible_with(&Type::Int64));
        assert!(
            Collation::Children(vec![Collation::named("binary")].into())
                .is_compatible_with(&Type::Array(Arc::new(Type::String)))
        );
        assert!(
            Collation::Children(Vec::new().into())
                .is_compatible_with(&Type::Array(Arc::new(Type::String))),
            "a semantically empty annotation is compatible with every type"
        );
        assert!(
            !Collation::Children(vec![Collation::UndCi, Collation::Unspecified].into())
                .is_compatible_with(&Type::Array(Arc::new(Type::String)))
        );
    }

    #[rustfmt::skip]
    fn all_scalars() -> Vec<Type> {
        vec![
            Type::Int32, Type::Int64, Type::Uint32, Type::Uint64, Type::Bool, Type::Float32,
            Type::Float64, Type::String, Type::Bytes, Type::Date, Type::Timestamp, Type::Time,
            Type::Datetime, Type::Geography, Type::Numeric, Type::BigNumeric, Type::Json,
            Type::Interval, Type::Uuid,
        ]
    }

    #[test]
    fn internal_names_differ_from_external_ones_only_for_the_two_float_kinds() {
        for ty in all_scalars() {
            let external = ty.to_string();
            let internal = ty.internal_name();
            if matches!(ty, Type::Float32 | Type::Float64) {
                assert_ne!(external, internal, "{ty:?}");
            } else {
                assert_eq!(external, internal, "{ty:?}");
            }
        }
        assert_eq!(Type::Float32.to_string(), "FLOAT32");
        assert_eq!(Type::Float32.internal_name(), "FLOAT");
        assert_eq!(Type::Float64.to_string(), "FLOAT64");
        assert_eq!(Type::Float64.internal_name(), "DOUBLE");
        assert_eq!(Type::Float64.internal_type_name(), "DOUBLE");
        assert_eq!(Type::Int64.internal_type_name(), "INT64");
        let arr = Type::Array(Arc::new(Type::Float64));
        assert_eq!(arr.internal_type_name(), "ARRAY<DOUBLE>");
        assert_eq!(arr.type_name(), "ARRAY<FLOAT64>");
    }

    #[test]
    fn the_external_kind_name_stops_at_the_keyword_and_a_full_name_composes_its_parts() {
        for ty in all_scalars() {
            assert_eq!(ty.external_name(), ty.to_string(), "{ty:?}");
        }
        #[rustfmt::skip]
        let cases: &[(Type, &str, &str)] = &[
            (Type::Array(Arc::new(Type::Int64)), "ARRAY", "ARRAY<INT64>"),
            (Type::Array(Arc::new(Type::Float64)), "ARRAY", "ARRAY<FLOAT64>"),
            (Type::Range(Arc::new(Type::Date)), "RANGE", "RANGE<DATE>"),
            (Type::Struct(vec![StructField { name: Some("a".into()), ty: Type::Int64 }].into()), "STRUCT", "STRUCT<a INT64>"),
            (Type::Struct(vec![
                StructField { name: Some("a".into()), ty: Type::Int32 },
                StructField { name: None, ty: Type::Float32 },
            ].into()), "STRUCT", "STRUCT<a INT32, FLOAT32>"),
        ];
        for (ty, external, full) in cases {
            assert_eq!(ty.external_name(), *external, "{ty:?}");
            assert_eq!(ty.to_string(), *full, "{ty:?}");
        }
    }

    #[test]
    fn type_kinds_are_the_numbers_upstreams_proto_assigns() {
        #[rustfmt::skip]
        let cases = [
            (Type::Int32, 1), (Type::Int64, 2), (Type::Uint32, 3), (Type::Uint64, 4), (Type::Bool, 5),
            (Type::Float32, 6), (Type::Float64, 7), (Type::Date, 10), (Type::Timestamp, 19), (Type::Uuid, 32),
        ];
        for (ty, kind) in cases {
            assert_eq!(ty.kind(), kind, "{ty:?}");
        }
        let mut kinds: Vec<u8> = all_scalars().iter().map(Type::kind).collect();
        kinds.sort_unstable();
        kinds.dedup();
        assert_eq!(kinds.len(), all_scalars().len(), "duplicate TypeKind");
    }

    #[test]
    fn the_date_part_enum_spells_its_kind_and_its_short_name_differently() {
        assert_eq!(Type::DatePart.internal_name(), "ENUM");
        assert_eq!(Type::DatePart.external_name(), "ENUM");
        assert_eq!(Type::DatePart.to_string(), "DATE_TIME_PART");
        assert_eq!(Type::DatePart.kind(), 15);
    }

    #[test]
    fn date_part_numbers_are_the_ones_datetime_proto_assigns() {
        #[rustfmt::skip]
        let cases = [
            (DateTimestampPart::Year, 1), (DateTimestampPart::Nanosecond, 12), (DateTimestampPart::Picosecond, 25),
            (DateTimestampPart::Date, 13), (DateTimestampPart::IsoWeek, 18), (DateTimestampPart::WeekSaturday, 24),
        ];
        for (part, number) in cases {
            assert_eq!(part as i32, number, "{}", part.name());
        }
        let mut numbers: Vec<i32> = DateTimestampPart::ALL.iter().map(|p| *p as i32).collect();
        numbers.sort_unstable();
        numbers.dedup();
        assert_eq!(numbers.len(), DateTimestampPart::ALL.len());
        let mut names: Vec<&str> = DateTimestampPart::ALL.iter().map(|p| p.name()).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), DateTimestampPart::ALL.len());
    }

    #[test]
    fn date_part_names_parse_case_insensitively_and_without_aliases() {
        #[rustfmt::skip]
        let cases = [
            ("year", Some(DateTimestampPart::Year)),
            ("DaYoFwEeK", Some(DateTimestampPart::DayOfWeek)),
            ("dow", None), ("weekday", None),
            ("week_monday", Some(DateTimestampPart::WeekMonday)),
        ];
        for (name, want) in cases {
            assert_eq!(DateTimestampPart::parse(name), want, "{name:?}");
        }
        assert_eq!(DateTimestampPart::WeekMonday.to_sql(), "WEEK(MONDAY)");
        assert_eq!(DateTimestampPart::WeekMonday.name(), "WEEK_MONDAY");
        assert_eq!(DateTimestampPart::Week.to_sql(), "WEEK");
    }

    #[test]
    fn normalize_mode_names_parse_case_insensitively_as_the_spelling_they_render() {
        for mode in [
            NormalizeMode::Nfc,
            NormalizeMode::Nfkc,
            NormalizeMode::Nfd,
            NormalizeMode::Nfkd,
        ] {
            assert_eq!(NormalizeMode::parse(mode.to_sql()), Some(mode));
            assert_eq!(
                NormalizeMode::parse(&mode.to_sql().to_ascii_lowercase()),
                Some(mode)
            );
        }
        for name in ["", "NF", "NFX", "NFKC_CASEFOLD"] {
            assert_eq!(NormalizeMode::parse(name), None, "{name:?}");
        }
    }

    #[test]
    fn type_parameters_render_as_upstreams_debug_string_does() {
        #[rustfmt::skip]
        let cases: [(TypeParameters, Option<&str>); 4] = [
            (TypeParameters::Unspecified, None),
            (TypeParameters::StringLength(5), Some("(max_length=5)")),
            (TypeParameters::MaxStringLength, Some("(max_length=MAX)")),
            (TypeParameters::NumericDigits { precision: 5, scale: 1 }, Some("(precision=5,scale=1)")),
        ];
        for (params, want) in cases {
            assert_eq!(params.debug_string().as_deref(), want, "{params:?}");
        }
        #[rustfmt::skip]
        let max_precision = TypeParameters::MaxNumericDigits { scale: 5 };
        assert_eq!(
            max_precision.debug_string(),
            Some("(precision=MAX,scale=5)".to_string()),
            "BigQuery's post-resolver rejects every MAX keyword before a tree carrying one \
             leaves the analyzer, so the two MAX renderings are pinned here rather than by a \
             resolved dump — the format is type_parameters.cc:50-66"
        );
    }

    #[test]
    fn type_parameters_fit_only_the_types_that_accept_them() {
        let length = |n| TypeParameters::StringLength(n);
        let max_length = TypeParameters::MaxStringLength;
        assert!(TypeParameters::Unspecified.is_compatible_with(&Type::Int64));
        for ty in [Type::String, Type::Bytes] {
            assert!(length(1).is_compatible_with(&ty), "{ty:?}");
            assert!(max_length.is_compatible_with(&ty), "{ty:?}");
            assert!(!length(0).is_compatible_with(&ty), "{ty:?}");
        }
        assert!(!length(1).is_compatible_with(&Type::Int64));
        #[rustfmt::skip]
        let digits = |precision, scale| TypeParameters::NumericDigits { precision, scale };
        assert!(digits(29, 0).is_compatible_with(&Type::Numeric));
        assert!(digits(38, 9).is_compatible_with(&Type::Numeric));
        assert!(!digits(39, 9).is_compatible_with(&Type::Numeric));
        assert!(!digits(29, 10).is_compatible_with(&Type::Numeric));
        assert!(!digits(0, 0).is_compatible_with(&Type::Numeric));
        assert!(digits(76, 38).is_compatible_with(&Type::BigNumeric));
        assert!(!digits(77, 38).is_compatible_with(&Type::BigNumeric));
        assert!(!digits(5, 2).is_compatible_with(&Type::String));
        #[rustfmt::skip]
        let max_precision = |scale| TypeParameters::MaxNumericDigits { scale };
        assert!(max_precision(5).is_compatible_with(&Type::BigNumeric));
        assert!(
            !max_precision(5).is_compatible_with(&Type::Numeric),
            "only BIGNUMERIC takes MAX for its precision (simple_type.cc:1545-1547)"
        );
    }
}

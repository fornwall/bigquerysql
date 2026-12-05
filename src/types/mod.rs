use crate::ascii::NameSet;
use crate::product::type_name::ProductMode;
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

pub use graph::{GraphElementKind, GraphElementType, GraphPathType, GraphPropertyType};
pub use measure::MeasureType;

/// A written collation name, preserving the distinction between absent and explicitly empty.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub enum CollationName {
    #[default]
    Unwritten,
    Empty,
    UndCi,
    Other(Arc<str>),
}

impl CollationName {
    pub fn written(spec: &str) -> Self {
        Self::a_spec_bigquery_has(spec).unwrap_or_else(|| Self::Other(spec.into()))
    }

    fn a_spec_bigquery_has(spec: &str) -> Option<Self> {
        match spec {
            "" => Some(Self::Empty),
            "und:ci" => Some(Self::UndCi),
            _ => None,
        }
    }

    pub fn spec(&self) -> Option<&str> {
        match self {
            Self::Unwritten => None,
            Self::Empty => Some(""),
            Self::UndCi => Some("und:ci"),
            Self::Other(spec) => Some(spec),
        }
    }

    pub fn outside_bigquerys_domain(&self) -> Option<&str> {
        match self {
            Self::Unwritten | Self::Empty | Self::UndCi => None,
            Self::Other(spec) => Some(spec),
        }
    }

    pub fn is_written(&self) -> bool {
        self != &Self::Unwritten
    }

    pub fn is_compatible_with(&self, ty: &Type) -> bool {
        match self {
            Self::Unwritten => true,
            Self::Empty | Self::UndCi | Self::Other(_) => ty == &Type::String,
        }
    }

    pub fn into_collation(self) -> Collation {
        match self {
            Self::Unwritten | Self::Empty => Collation::Unspecified,
            Self::UndCi => Collation::UndCi,
            Self::Other(spec) => Collation::Named(spec),
        }
    }
}

pub(crate) const NUMERIC_MAX_PRECISION: i64 = 29;
pub(crate) const NUMERIC_MAX_SCALE: i64 = 9;
pub(crate) const BIGNUMERIC_MAX_PRECISION: i64 = 38;
pub(crate) const BIGNUMERIC_MAX_SCALE: i64 = 38;

/// A written numeric bound or the `MAX` keyword in a type parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ParameterBound {
    Written(i64),
    MaxKeyword,
}

impl ParameterBound {
    fn debug_string(self) -> String {
        match self {
            Self::Written(digits) => digits.to_string(),
            Self::MaxKeyword => "MAX".to_string(),
        }
    }
}

/// Length or precision/scale parameters attached to a SQL type.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum TypeParameters {
    #[default]
    Unwritten,
    StringLength(ParameterBound),
    NumericDigits {
        precision: ParameterBound,
        scale: i64,
    },
}

/// A resolved type with its parameter tree and collation annotations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnalyzedType {
    pub ty: Type,
    pub type_parameters: TypeParameterTree,
    pub collation: Collation,
}

/// Type parameters arranged like the corresponding ARRAY or STRUCT type.
///
/// Nonempty children contain one ARRAY element entry or one entry per STRUCT field.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct TypeParameterTree {
    pub parameters: TypeParameters,
    pub children: Vec<TypeParameterTree>,
}

impl TypeParameterTree {
    pub fn is_compatible_with(&self, ty: &Type) -> bool {
        if !self.parameters.is_compatible_with(ty) {
            return false;
        }
        if self.children.is_empty() {
            return true;
        }
        children_fit(&self.children, ty, Self::is_compatible_with)
    }
}

fn children_fit<T>(children: &[T], ty: &Type, fits: impl Fn(&T, &Type) -> bool) -> bool {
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
    pub fn is_written(self) -> bool {
        self != Self::Unwritten
    }

    pub fn holds_the_max_keyword(self) -> bool {
        matches!(
            self,
            Self::StringLength(ParameterBound::MaxKeyword)
                | Self::NumericDigits {
                    precision: ParameterBound::MaxKeyword,
                    ..
                }
        )
    }

    pub fn is_compatible_with(self, ty: &Type) -> bool {
        match self {
            Self::Unwritten => true,
            Self::StringLength(length) => {
                matches!(ty, Type::String | Type::Bytes)
                    && match length {
                        ParameterBound::Written(max_length) => max_length > 0,
                        ParameterBound::MaxKeyword => true,
                    }
            }
            Self::NumericDigits { precision, scale } => {
                let (max_precision, max_scale) = match ty {
                    Type::Numeric => (NUMERIC_MAX_PRECISION, NUMERIC_MAX_SCALE),
                    Type::BigNumeric => (BIGNUMERIC_MAX_PRECISION, BIGNUMERIC_MAX_SCALE),
                    _ => return false,
                };
                if scale < 0 || scale > max_scale {
                    return false;
                }
                match precision {
                    ParameterBound::MaxKeyword => ty == &Type::BigNumeric,
                    ParameterBound::Written(precision) => {
                        precision >= scale.max(1) && precision <= max_precision + scale
                    }
                }
            }
        }
    }

    pub fn debug_string(self) -> Option<String> {
        match self {
            Self::Unwritten => None,
            Self::StringLength(length) => Some(format!("(max_length={})", length.debug_string())),
            Self::NumericDigits { precision, scale } => Some(format!(
                "(precision={},scale={scale})",
                precision.debug_string()
            )),
        }
    }
}

/// Written collation names arranged by ARRAY element or STRUCT field.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CollationNameTree {
    pub name: CollationName,
    pub children: Vec<CollationNameTree>,
}

impl CollationNameTree {
    pub fn collation(&self) -> Collation {
        if self.name.is_written() {
            self.name.clone().into_collation()
        } else if self.children.is_empty() {
            Collation::Unspecified
        } else {
            Collation::Children(self.children.iter().map(Self::collation).collect())
        }
    }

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
                name: CollationName::written(name),
                children: Vec::new(),
            },
            Collation::Children(children) => Self {
                name: CollationName::Unwritten,
                children: children.iter().map(Self::from_collation).collect(),
            },
        }
    }

    pub fn is_compatible_with(&self, ty: &Type) -> bool {
        if !self.name.is_compatible_with(ty) {
            return false;
        }
        if self.children.is_empty() {
            return true;
        }
        children_fit(&self.children, ty, Self::is_compatible_with)
    }
}

/// Resolved collation metadata for a scalar or nested type.
#[derive(Debug, Clone, Default)]
pub enum Collation {
    #[default]
    Unspecified,
    Named(Arc<str>),
    UndCi,
    Children(Arc<[Collation]>),
}

impl Collation {
    pub fn named(spec: &str) -> Self {
        CollationName::written(spec).into_collation()
    }

    pub fn outside_bigquerys_domain(&self) -> Option<&str> {
        match self {
            Self::Named(spec) => CollationName::a_spec_bigquery_has(spec)
                .is_none()
                .then_some(&**spec),
            Self::Unspecified | Self::UndCi | Self::Children(_) => None,
        }
    }

    pub fn scalar_name(&self) -> Option<&str> {
        match self {
            Self::Named(spec) => Some(spec),
            Self::UndCi => Some("und:ci"),
            Self::Unspecified | Self::Children(_) => None,
        }
    }

    #[must_use]
    pub fn child(&self, index: usize) -> Self {
        match self {
            Self::Children(children) => children.get(index).cloned().unwrap_or_default(),
            Self::Unspecified | Self::Named(_) | Self::UndCi => Self::Unspecified,
        }
    }

    pub fn is_specified(&self) -> bool {
        match self {
            Self::Unspecified => false,
            Self::Named(_) | Self::UndCi => true,
            Self::Children(children) => children.iter().any(Self::is_specified),
        }
    }

    pub fn is_compatible_with(&self, ty: &Type) -> bool {
        if !self.is_specified() {
            return true;
        }
        match (self, ty) {
            (Self::Named(_) | Self::UndCi, Type::String) => true,
            (Self::Children(children), _) => children_fit(children, ty, Self::is_compatible_with),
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
    Int32,
    Int64,
    Uint32,
    Uint64,
    Bool,
    Float32,
    Float64,
    String,
    Bytes,
    Date,
    DatePart,
    NormalizeMode,
    Enum(Arc<EnumType>),
    Array(Arc<Type>),
    Struct(Arc<Vec<StructField>>),
    Proto(Arc<ProtoType>),
    Timestamp,
    Time,
    Datetime,
    Geography,
    Numeric,
    BigNumeric,
    Json,
    Interval,
    Range(Arc<Type>),
    GraphElement(Arc<GraphElementType>),
    Uuid,
    GraphPath(Arc<GraphPathType>),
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
        structural::hash(self, structural::Comparison::Exact, state);
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EnumType {
    descriptor_name: String,
    values: Box<[EnumValue]>,
    opaque: bool,
}

impl EnumType {
    pub fn from_proto(descriptor_name: impl Into<String>, values: Vec<EnumValue>) -> Self {
        Self::build(descriptor_name, values, false)
    }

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

    pub fn descriptor_name(&self) -> &str {
        &self.descriptor_name
    }

    pub fn values(&self) -> &[EnumValue] {
        &self.values
    }

    pub fn is_opaque(&self) -> bool {
        self.opaque
    }

    pub fn find_number(&self, name: &str) -> Option<i32> {
        self.values
            .iter()
            .find(|value| value.name == name)
            .map(|value| value.number)
    }

    pub fn find_name(&self, number: i32) -> Option<&str> {
        self.values
            .iter()
            .find(|value| value.number == number)
            .map(|value| value.name.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EnumValue {
    pub name: String,
    pub number: i32,
}

impl EnumValue {
    pub fn new(name: impl Into<String>, number: i32) -> Self {
        let name = name.into();
        assert!(!name.is_empty(), "an enum value must have a name");
        EnumValue { name, number }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ProtoType {
    descriptor_name: String,
    fields: Box<[ProtoField]>,
}

impl ProtoType {
    pub fn new(descriptor_name: impl Into<String>) -> Self {
        Self::with_fields(descriptor_name, Vec::new())
    }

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

    pub fn descriptor_name(&self) -> &str {
        &self.descriptor_name
    }

    pub fn fields(&self) -> &[ProtoField] {
        &self.fields
    }

    pub fn find_field(&self, name: &str) -> Option<&ProtoField> {
        self.fields
            .iter()
            .find(|field| field.extension.is_none() && field.name.eq_ignore_ascii_case(name))
    }

    pub fn find_extension(&self, path: &[&str]) -> ExtensionLookup<'_> {
        if let Some(field) = self.fields.iter().find(|field| {
            field
                .extension
                .as_deref()
                .is_some_and(|extension| extension.matches_written_path(path))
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExtensionLookup<'a> {
    Found(&'a ProtoField),
    WholeNameAsOneIdentifier,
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

    fn matches_written_path(&self, written: &[&str]) -> bool {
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

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ProtoField {
    name: String,
    number: i32,
    ty: Type,
    cardinality: ProtoFieldCardinality,
    extension: Option<Arc<ExtensionName>>,
}

impl ProtoField {
    pub fn new(
        name: impl Into<String>,
        number: i32,
        ty: Type,
        cardinality: ProtoFieldCardinality,
    ) -> Self {
        Self::build(name.into(), number, ty, cardinality, None)
    }

    pub fn top_level_extension(
        package: impl IntoIterator<Item = impl Into<String>>,
        name: impl Into<String>,
        number: i32,
        ty: Type,
        cardinality: ProtoFieldCardinality,
    ) -> Self {
        Self::extension(package, name, false, number, ty, cardinality)
    }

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

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn number(&self) -> i32 {
        self.number
    }

    pub fn ty(&self) -> &Type {
        &self.ty
    }

    pub fn cardinality(&self) -> ProtoFieldCardinality {
        self.cardinality
    }

    pub fn extension_name_path(&self) -> Option<&[String]> {
        self.extension
            .as_deref()
            .map(|extension| extension.name_path.as_slice())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProtoFieldCardinality {
    Optional,
    Required,
    Repeated,
}

/// A STRUCT field with an optional name and a resolved SQL type.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct StructField {
    pub name: Option<String>,
    pub ty: Type,
}

impl StructField {
    pub fn named(name: impl Into<String>, ty: Type) -> StructField {
        StructField {
            name: Some(name.into()),
            ty,
        }
    }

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
            $($variant = $number,)+
        }

        impl DateTimestampPart {
            pub(crate) const ALL: &'static [DateTimestampPart] =
                &[$(DateTimestampPart::$variant),+];

            pub fn name(self) -> &'static str {
                match self {
                    $(DateTimestampPart::$variant => $name,)+
                }
            }
        }
    };
}

date_timestamp_parts! {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NormalizeMode {
    Nfc = 0,
    Nfkc = 1,
    Nfd = 2,
    Nfkd = 3,
}

impl NormalizeMode {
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
            .find(|mode| mode.to_sql().eq_ignore_ascii_case(name))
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

    pub(crate) fn is_spelled_out_weekday(self) -> bool {
        self.to_sql() != self.name()
    }

    pub(crate) fn parse(name: &str) -> Option<DateTimestampPart> {
        DateTimestampPart::ALL
            .iter()
            .copied()
            .find(|p| p.name().eq_ignore_ascii_case(name))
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

    pub(crate) fn hash_argument_key(&self, state: &mut impl Hasher) {
        structural::hash(self, structural::Comparison::ArgumentKey, state);
    }

    pub(crate) fn find_composite_leaf(
        &self,
        arrays: bool,
        predicate: impl FnMut(&Type) -> bool,
    ) -> Option<&Type> {
        structural::find_composite_leaf(self, arrays, predicate)
    }

    pub fn array_element(&self) -> Option<&Type> {
        match self {
            Type::Array(element) => Some(element),
            _ => None,
        }
    }

    pub fn struct_fields(&self) -> Option<&[StructField]> {
        match self {
            Type::Struct(fields) => Some(fields),
            _ => None,
        }
    }

    pub(crate) fn kind(&self) -> u8 {
        match self {
            Type::Int32 => 1,
            Type::Int64 => 2,
            Type::Uint32 => 3,
            Type::Uint64 => 4,
            Type::Bool => 5,
            Type::Float32 => 6,
            Type::Float64 => 7,
            Type::String => 8,
            Type::Bytes => 9,
            Type::Date => 10,
            Type::DatePart | Type::NormalizeMode | Type::Enum(_) => 15,
            Type::Array(_) => 16,
            Type::Struct(_) => 17,
            Type::Proto(_) => 18,
            Type::Timestamp => 19,
            Type::Time => 20,
            Type::Datetime => 21,
            Type::Geography => 22,
            Type::Numeric => 23,
            Type::BigNumeric => 24,
            Type::Json => 26,
            Type::Interval => 27,
            Type::Range(_) => 29,
            Type::GraphElement(_) => 30,
            Type::Uuid => 32,
            Type::GraphPath(_) => 33,
            Type::Measure(_) => 34,
        }
    }

    pub(crate) fn is_simple_type(&self) -> bool {
        match self {
            Type::Int32
            | Type::Int64
            | Type::Uint32
            | Type::Uint64
            | Type::Bool
            | Type::Float32
            | Type::Float64
            | Type::String
            | Type::Bytes
            | Type::Date
            | Type::Timestamp
            | Type::Time
            | Type::Datetime
            | Type::Geography
            | Type::Numeric
            | Type::BigNumeric
            | Type::Json
            | Type::Interval
            | Type::Uuid => true,
            Type::DatePart
            | Type::NormalizeMode
            | Type::Enum(_)
            | Type::Array(_)
            | Type::Struct(_)
            | Type::Proto(_)
            | Type::Range(_)
            | Type::GraphElement(_)
            | Type::GraphPath(_)
            | Type::Measure(_) => false,
        }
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

    pub(crate) fn is_nonempty_struct(&self) -> bool {
        matches!(self, Type::Struct(fields) if !fields.is_empty())
    }

    pub(crate) fn internal_name(&self) -> &'static str {
        match self {
            Type::Float32 => "FLOAT",
            Type::Float64 => "DOUBLE",
            Type::Int32 => "INT32",
            Type::Int64 => "INT64",
            Type::Uint32 => "UINT32",
            Type::Uint64 => "UINT64",
            Type::Bool => "BOOL",
            Type::String => "STRING",
            Type::Bytes => "BYTES",
            Type::Date => "DATE",
            Type::DatePart | Type::NormalizeMode | Type::Enum(_) => "ENUM",
            Type::Array(_) => "ARRAY",
            Type::Struct(_) => "STRUCT",
            Type::Proto(_) => "PROTO",
            Type::Timestamp => "TIMESTAMP",
            Type::Time => "TIME",
            Type::Datetime => "DATETIME",
            Type::Geography => "GEOGRAPHY",
            Type::Numeric => "NUMERIC",
            Type::BigNumeric => "BIGNUMERIC",
            Type::Json => "JSON",
            Type::Interval => "INTERVAL",
            Type::Range(_) => "RANGE",
            Type::GraphElement(_) => "GRAPH_ELEMENT",
            Type::Uuid => "UUID",
            Type::GraphPath(_) => "GRAPH_PATH",
            Type::Measure(_) => "MEASURE",
        }
    }

    pub(crate) fn external_name(&self) -> &'static str {
        match self {
            Type::Float32 => "FLOAT32",
            Type::Float64 => "FLOAT64",
            other => other.internal_name(),
        }
    }

    pub fn short_type_name(&self) -> String {
        self.spelled(ProductMode::External, TypeSpelling::AbbreviatedForAMessage)
            .into_owned()
    }

    pub(crate) fn internal_short_type_name(&self) -> String {
        self.spelled(ProductMode::Internal, TypeSpelling::AbbreviatedForAMessage)
            .into_owned()
    }

    pub fn type_name(&self) -> String {
        self.spelled(ProductMode::External, TypeSpelling::Whole)
            .into_owned()
    }

    pub fn internal_type_name(&self) -> String {
        self.spelled(ProductMode::Internal, TypeSpelling::Whole)
            .into_owned()
    }

    fn spelled(&self, mode: ProductMode, spelling: TypeSpelling) -> Cow<'static, str> {
        match self {
            Type::Array(inner) => Cow::Owned(format!("ARRAY<{}>", inner.spelled(mode, spelling))),
            Type::Range(inner) => Cow::Owned(format!("RANGE<{}>", inner.spelled(mode, spelling))),
            Type::Measure(measure) => Cow::Owned(format!(
                "MEASURE<{}>",
                measure.result_type().spelled(mode, spelling)
            )),
            Type::Struct(fields) => {
                Cow::Owned(compose_struct(fields, spelling.field_limit(), |ty| {
                    ty.spelled(mode, spelling).into_owned()
                }))
            }
            Type::GraphElement(element) => {
                Cow::Owned(element.type_name(mode, spelling.field_limit()))
            }
            Type::GraphPath(path) => Cow::Owned(path.type_name(mode, spelling.field_limit())),
            Type::DatePart => Cow::Borrowed("DATE_TIME_PART"),
            Type::NormalizeMode => Cow::Borrowed("NORMALIZE_MODE"),
            Type::Enum(enum_type) => {
                Cow::Owned(descriptor_spelling(&enum_type.descriptor_name, spelling))
            }
            Type::Proto(proto_type) => {
                Cow::Owned(descriptor_spelling(&proto_type.descriptor_name, spelling))
            }
            scalar => Cow::Borrowed(match mode {
                ProductMode::External => scalar.external_name(),
                ProductMode::Internal => scalar.internal_name(),
            }),
        }
    }

    pub fn debug_string(&self) -> String {
        match self {
            Type::Array(inner) => format!("ARRAY<{}>", inner.debug_string()),
            Type::Range(inner) => format!("RANGE<{}>", inner.debug_string()),
            Type::Measure(measure) => format!("MEASURE<{}>", measure.result_type().debug_string()),
            Type::Struct(fields) => compose_struct(fields, usize::MAX, Type::debug_string),
            Type::GraphElement(element) => element.debug_string(),
            Type::GraphPath(path) => path.debug_string(),
            Type::DatePart => "ENUM<googlesql.functions.DateTimestampPart>".to_string(),
            Type::NormalizeMode => "ENUM<googlesql.functions.NormalizeMode>".to_string(),
            Type::Enum(enum_type) => format!("ENUM<{}>", enum_type.descriptor_name()),
            Type::Proto(proto_type) => format!("PROTO<{}>", proto_type.descriptor_name()),
            scalar => scalar.internal_name().to_string(),
        }
    }
}

#[derive(Clone, Copy)]
enum TypeSpelling {
    Whole,
    AbbreviatedForAMessage,
}

impl TypeSpelling {
    fn field_limit(self) -> usize {
        match self {
            TypeSpelling::Whole => usize::MAX,
            TypeSpelling::AbbreviatedForAMessage => 3,
        }
    }
}

fn descriptor_spelling(descriptor_name: &str, spelling: TypeSpelling) -> String {
    match spelling {
        TypeSpelling::Whole => crate::lexer::keyword::to_identifier_literal(descriptor_name),
        TypeSpelling::AbbreviatedForAMessage => descriptor_name.to_string(),
    }
}

pub fn struct_type_name<'a>(fields: impl IntoIterator<Item = (Option<&'a str>, String)>) -> String {
    compose_fields(String::from("STRUCT<"), fields, false)
}

fn compose_fields<'a>(
    mut out: String,
    fields: impl IntoIterator<Item = (Option<&'a str>, String)>,
    truncated: bool,
) -> String {
    let mut composed_any = false;
    for (name, ty) in fields {
        if composed_any {
            out.push_str(", ");
        }
        composed_any = true;
        if let Some(name) = name {
            out.push_str(&crate::lexer::keyword::to_identifier_literal(name));
            out.push(' ');
        }
        out.push_str(&ty);
    }
    if truncated {
        if composed_any {
            out.push_str(", ");
        }
        out.push_str("...");
    }
    out.push('>');
    out
}

fn compose_struct(fields: &[StructField], limit: usize, elem: impl Fn(&Type) -> String) -> String {
    compose_fields(
        String::from("STRUCT<"),
        fields
            .iter()
            .take(limit)
            .map(|field| (field.name.as_deref(), elem(&field.ty))),
        fields.len() > limit,
    )
}

impl fmt::Display for Type {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.spelled(ProductMode::External, TypeSpelling::Whole))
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
    fn only_array_and_struct_are_composite_and_a_container_shaped_type_is_not() {
        #[rustfmt::skip]
        let composite = [
            Type::Array(Arc::new(Type::Int64)),
            Type::Struct(vec![StructField { name: Some("a".into()), ty: Type::Int64 }].into()),
            Type::Struct(Vec::new().into()),
        ];
        for ty in composite {
            assert!(
                ty.is_composite(),
                "{ty} takes the element- and field-wise supertype and coercion paths, and is what \
                 the service refuses in a distinct set operation and in GROUP BY"
            );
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
            assert!(
                !ty.is_composite(),
                "{ty} holds or wraps other values but is compared and coerced whole, so widening \
                 is_composite to it would route it through composite_supertype and refuse it in a \
                 distinct set operation the service runs"
            );
        }
    }

    #[test]
    fn an_empty_struct_is_composite_but_is_not_a_struct_a_star_expands_fields_from() {
        let empty = Type::Struct(Vec::new().into());
        #[rustfmt::skip]
        let one_field = Type::Struct(vec![StructField { name: Some("a".into()), ty: Type::Int64 }].into());
        assert!(empty.is_composite() && !empty.is_nonempty_struct());
        assert!(one_field.is_composite() && one_field.is_nonempty_struct());
        assert!(
            !Type::Array(Arc::new(Type::Int64)).is_nonempty_struct(),
            "a value-table column of ARRAY type contributes its own name to a star, never element \
             names, so only STRUCT may answer this"
        );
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
            "the refusal above is owed to a quoted whole name that *is* an extension of this \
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
        fn hash_of(collation: &Collation) -> u64 {
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            collation.hash(&mut hasher);
            std::hash::Hasher::finish(&hasher)
        }

        assert_eq!(CollationName::default(), CollationName::Unwritten);
        assert_eq!(
            CollationName::written(""),
            CollationName::Empty,
            "a written `COLLATE ''` is a spec BigQuery has, distinct from writing nothing"
        );
        assert_eq!(CollationName::written("und:ci"), CollationName::UndCi);
        assert!(CollationName::Empty.is_written());
        assert!(!CollationName::Unwritten.is_written());
        assert_eq!(Collation::default(), Collation::Unspecified);
        assert_eq!(
            Collation::named(""),
            Collation::Unspecified,
            "and the spec it names annotates nothing: dry runs of 2026-07-31 accepted \
             `SELECT CONCAT(b, u)`, `SELECT CONCAT(u, b)` and `SELECT b = u` over \
             `sq_scratch.coll_t (b STRING COLLATE '', u STRING COLLATE 'und:ci')`, so a \
             `COLLATE ''` column conflicts with a `und:ci` one nowhere. \
             `Collation::named(\"binary\")` is upstream's sample-catalog collation *named* \
             `binary`, which does conflict, and which no BigQuery spec produces"
        );
        assert_eq!(Collation::named("und:ci"), Collation::UndCi);
        for outside in ["UND:CI", "en", "en:ci", "binary"] {
            assert_eq!(
                CollationName::written(outside).outside_bigquerys_domain(),
                Some(outside),
                "`{outside}` is carried, not refused, so a resolver gate downstream of the \
                 annotation answers before `product/post_resolver/collation.rs` does — which \
                 is what the service showed for `SELECT 1 FROM (SELECT COLLATE('a','und:ci') \
                 AS k) a JOIN (SELECT COLLATE('b','binary') AS k) b USING (k)`, answered \
                 `Column 'k' in USING has types that do not support equality comparison: \
                 STRING at [1:103]` (dry run 2026-07-31)"
            );
            assert_eq!(
                Collation::named(outside).outside_bigquerys_domain(),
                Some(outside)
            );
        }
        assert_ne!(Collation::named("en:ci"), Collation::named("fr:ci"));
        assert_eq!(
            Collation::Named("und:ci".into()),
            Collation::UndCi,
            "`Named` is public, so an embedder can spell `und:ci` the long way; equality, \
             hashing and `outside_bigquerys_domain` all normalise so that the two spellings \
             are one collation rather than two that conflict with each other"
        );
        assert_eq!(
            Collation::Named("und:ci".into()).outside_bigquerys_domain(),
            None
        );
        assert_eq!(
            hash_of(&Collation::Named("und:ci".into())),
            hash_of(&Collation::UndCi)
        );
        assert_eq!(
            Collation::Named("".into()),
            Collation::Named("".into()),
            "the empty spec spelled the long way is specified where `named(\"\")` is not, \
             which no analyzer path can produce — `CollationName::written` normalises first"
        );
        for ty in [Type::String, Type::Int64] {
            assert!(CollationName::Unwritten.is_compatible_with(&ty));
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
            (TypeParameters::Unwritten, None),
            (TypeParameters::StringLength(ParameterBound::Written(5)), Some("(max_length=5)")),
            (TypeParameters::StringLength(ParameterBound::MaxKeyword), Some("(max_length=MAX)")),
            (TypeParameters::NumericDigits { precision: ParameterBound::Written(5), scale: 1 }, Some("(precision=5,scale=1)")),
        ];
        for (params, want) in cases {
            assert_eq!(params.debug_string().as_deref(), want, "{params:?}");
        }
        #[rustfmt::skip]
        let max_precision = TypeParameters::NumericDigits { precision: ParameterBound::MaxKeyword, scale: 5 };
        assert_eq!(
            max_precision.debug_string(),
            Some("(precision=MAX,scale=5)".to_string()),
            "BigQuery's post-resolver refuses every MAX keyword before a tree carrying one \
             leaves the analyzer, so the two MAX renderings are pinned here rather than by a \
             resolved dump — the format is type_parameters.cc:50-66"
        );
    }

    #[test]
    fn type_parameters_fit_only_the_types_that_accept_them() {
        let length = |n| TypeParameters::StringLength(ParameterBound::Written(n));
        let max_length = TypeParameters::StringLength(ParameterBound::MaxKeyword);
        assert!(TypeParameters::Unwritten.is_compatible_with(&Type::Int64));
        for ty in [Type::String, Type::Bytes] {
            assert!(length(1).is_compatible_with(&ty), "{ty:?}");
            assert!(max_length.is_compatible_with(&ty), "{ty:?}");
            assert!(!length(0).is_compatible_with(&ty), "{ty:?}");
        }
        assert!(!length(1).is_compatible_with(&Type::Int64));
        #[rustfmt::skip]
        let digits = |precision, scale| TypeParameters::NumericDigits { precision: ParameterBound::Written(precision), scale };
        assert!(digits(29, 0).is_compatible_with(&Type::Numeric));
        assert!(digits(38, 9).is_compatible_with(&Type::Numeric));
        assert!(!digits(39, 9).is_compatible_with(&Type::Numeric));
        assert!(!digits(29, 10).is_compatible_with(&Type::Numeric));
        assert!(!digits(0, 0).is_compatible_with(&Type::Numeric));
        assert!(digits(76, 38).is_compatible_with(&Type::BigNumeric));
        assert!(!digits(77, 38).is_compatible_with(&Type::BigNumeric));
        assert!(!digits(5, 2).is_compatible_with(&Type::String));
        #[rustfmt::skip]
        let max_precision = |scale| TypeParameters::NumericDigits { precision: ParameterBound::MaxKeyword, scale };
        assert!(max_precision(5).is_compatible_with(&Type::BigNumeric));
        assert!(
            !max_precision(5).is_compatible_with(&Type::Numeric),
            "only BIGNUMERIC takes MAX for its precision (simple_type.cc:1545-1547)"
        );
    }
}

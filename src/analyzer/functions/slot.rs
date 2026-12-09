use std::sync::{Arc, LazyLock};

use crate::types::{StructField, Type};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum BuiltinArgumentType {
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
    Json,
    Interval,
    Geography,
    Date,
    Timestamp,
    Time,
    Datetime,
    RangeDate,
    RangeTimestamp,
    RangeDatetime,
    DatePart,
    NormalizeMode,
    ArrayString,
    ArrayBytes,
    ArrayInt64,
    ArrayUint64,
    ArrayFloat64,
    ArrayNumeric,
    ArrayBigNumeric,
    ArrayJson,
    ArrayGeography,
    ArrayDate,
    ArrayTimestamp,
    ArrayInterval,
    ArrayRangeDate,
    ArrayRangeTimestamp,
    ArrayRangeDatetime,
    ArraySparseInt64,
    ArraySparseString,
    StructInt64Pair,
    StructUint64Pair,
    StructFloat64Pair,
    StructNumericPair,
    GeographyBoundingBox,
    GeographyRegionStats,
    StructKeysetChain,
    StructDlpKeyChain,
    ArrayTermCount,
    ArrayIndexValue,
    MlImageFloat64,
    MlImageInt64,
    ObjectRef,
    ArrayObjectRef,
    ArrayTfdvThreshold,
    MlSparse,
    AiGenerateString,
    AiGenerateBool,
    AiGenerateFloat64,
    AiGenerateInt64,
    AiTokenCount,
    ObjectReadUrl,
    ArrayObjectReadUrl,
    AiEmbedding,
    AiTranslateDetails,
    StructAny,
    GraphPath,
    GraphElement,
    GraphNode,
    GraphEdge,
    /// A graph function's result type, computed from its arguments' graph types.
    GraphResult,
    Any1,
    Any2,
    ArrayAny1,
    ArrayAny2,
    ArrayAny3,
    ArrayAny4,
    RangeAny1,
    MeasureAny1,
    TopCountStruct,
    TopSumStruct,
    NearestNeighborsStruct,
    Arbitrary,
    ProductResult,
    LambdaAny1ToBool,
    LambdaAny1ToAny2,
    RoundingMode,
    DifferentialPrivacyCountDistinctContributionBoundingStrategy,
}

pub(super) enum SlotKind {
    Concrete(Type),
    Templated(Templated),
    TopStruct(TopStructField),
    Arbitrary,
    ProductResult,
    GraphResult,
    StructAny,
    GraphPath,
    Lambda(Lambda),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Lambda {
    Any1ToBool,
    Any1ToAny2,
}

impl Lambda {
    pub(super) fn user_facing_name(self) -> &'static str {
        match self {
            Lambda::Any1ToBool => "FUNCTION<T1->BOOL>",
            Lambda::Any1ToAny2 => "FUNCTION<T1->T2>",
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum TopStructField {
    Count,
    Sum,
    Distance,
}

impl TopStructField {
    pub(super) fn name(self) -> &'static str {
        match self {
            TopStructField::Count => "count",
            TopStructField::Sum => "sum",
            TopStructField::Distance => "distance",
        }
    }

    pub(super) fn value_name(self) -> &'static str {
        match self {
            Self::Count | Self::Sum => "value",
            Self::Distance => "neighbor",
        }
    }

    pub(super) fn second_type(self, argument: &Type) -> Type {
        match self {
            Self::Count | Self::Sum => argument.clone(),
            Self::Distance => Type::Float64,
        }
    }
}

fn anonymous_pair(ty: Type) -> Type {
    Type::Struct(vec![StructField::unnamed(ty.clone()), StructField::unnamed(ty)].into())
}

macro_rules! cached_type {
    ($name:ident, $value:expr) => {
        static $name: LazyLock<Type> = LazyLock::new(|| $value);
    };
}

cached_type!(ARRAY_STRING, Type::Array(Arc::new(Type::String)));
cached_type!(ARRAY_BYTES, Type::Array(Arc::new(Type::Bytes)));
cached_type!(ARRAY_INT64, Type::Array(Arc::new(Type::Int64)));
cached_type!(ARRAY_UINT64, Type::Array(Arc::new(Type::Uint64)));
cached_type!(ARRAY_FLOAT64, Type::Array(Arc::new(Type::Float64)));
cached_type!(ARRAY_NUMERIC, Type::Array(Arc::new(Type::Numeric)));
cached_type!(ARRAY_BIGNUMERIC, Type::Array(Arc::new(Type::BigNumeric)));
cached_type!(ARRAY_JSON, Type::Array(Arc::new(Type::Json)));
cached_type!(ARRAY_GEOGRAPHY, Type::Array(Arc::new(Type::Geography)));
cached_type!(ARRAY_DATE, Type::Array(Arc::new(Type::Date)));
cached_type!(ARRAY_TIMESTAMP, Type::Array(Arc::new(Type::Timestamp)));
cached_type!(ARRAY_INTERVAL, Type::Array(Arc::new(Type::Interval)));
cached_type!(RANGE_DATE, Type::Range(Arc::new(Type::Date)));
cached_type!(RANGE_TIMESTAMP, Type::Range(Arc::new(Type::Timestamp)));
cached_type!(RANGE_DATETIME, Type::Range(Arc::new(Type::Datetime)));
cached_type!(
    ARRAY_RANGE_DATE,
    Type::Array(Arc::new(Type::Range(Arc::new(Type::Date))))
);
cached_type!(
    ARRAY_RANGE_TIMESTAMP,
    Type::Array(Arc::new(Type::Range(Arc::new(Type::Timestamp))))
);
cached_type!(
    ARRAY_RANGE_DATETIME,
    Type::Array(Arc::new(Type::Range(Arc::new(Type::Datetime))))
);
cached_type!(
    ARRAY_SPARSE_INT64,
    Type::Array(Arc::new(Type::Struct(
        vec![
            StructField::named("key", Type::Int64),
            StructField::named("value", Type::Float64),
        ]
        .into(),
    )))
);
cached_type!(
    ARRAY_SPARSE_STRING,
    Type::Array(Arc::new(Type::Struct(
        vec![
            StructField::named("key", Type::String),
            StructField::named("value", Type::Float64),
        ]
        .into(),
    )))
);
cached_type!(STRUCT_INT64_PAIR, anonymous_pair(Type::Int64));
cached_type!(STRUCT_UINT64_PAIR, anonymous_pair(Type::Uint64));
cached_type!(STRUCT_FLOAT64_PAIR, anonymous_pair(Type::Float64));
cached_type!(STRUCT_NUMERIC_PAIR, anonymous_pair(Type::Numeric));
cached_type!(
    GEOGRAPHY_BOUNDING_BOX,
    Type::Struct(
        ["xmin", "ymin", "xmax", "ymax"]
            .into_iter()
            .map(|name| StructField::named(name, Type::Float64))
            .collect::<Vec<_>>()
            .into()
    )
);

cached_type!(
    GEOGRAPHY_REGION_STATS,
    Type::Struct(
        vec![
            StructField::named("count", Type::Int64),
            StructField::named("min", Type::Float64),
            StructField::named("max", Type::Float64),
            StructField::named("stdDev", Type::Float64),
            StructField::named("sum", Type::Float64),
            StructField::named("mean", Type::Float64),
            StructField::named("area", Type::Float64)
        ]
        .into()
    )
);
cached_type!(
    STRUCT_KEYSET_CHAIN,
    Type::Struct(
        vec![
            StructField::named("kms_resource_name", Type::String),
            StructField::named("first_level_keyset", Type::Bytes),
            StructField::named("second_level_keyset", Type::Bytes)
        ]
        .into()
    )
);
cached_type!(
    STRUCT_DLP_KEY_CHAIN,
    Type::Struct(
        vec![
            StructField::named("kms_resource_name", Type::String),
            StructField::named("wrapped_key", Type::Bytes)
        ]
        .into()
    )
);
cached_type!(
    ARRAY_TERM_COUNT,
    Type::Array(Arc::new(Type::Struct(
        vec![
            StructField::named("term", Type::String),
            StructField::named("count", Type::Int64)
        ]
        .into()
    )))
);
cached_type!(
    ARRAY_INDEX_VALUE,
    Type::Array(Arc::new(Type::Struct(
        vec![
            StructField::named("index", Type::String),
            StructField::named("value", Type::Float64)
        ]
        .into()
    )))
);
cached_type!(
    ML_IMAGE_FLOAT64,
    Type::Struct(
        vec![
            StructField::named("dimensions", LazyLock::force(&ARRAY_INT64).clone()),
            StructField::named("values", LazyLock::force(&ARRAY_FLOAT64).clone())
        ]
        .into()
    )
);
cached_type!(
    ML_IMAGE_INT64,
    Type::Struct(
        vec![
            StructField::named("dimensions", LazyLock::force(&ARRAY_INT64).clone()),
            StructField::named("values", LazyLock::force(&ARRAY_INT64).clone())
        ]
        .into()
    )
);
cached_type!(
    OBJECT_REF,
    Type::Struct(
        vec![
            StructField::named("uri", Type::String),
            StructField::named("version", Type::String),
            StructField::named("authorizer", Type::String),
            StructField::named("details", Type::Json)
        ]
        .into()
    )
);
cached_type!(
    ARRAY_OBJECT_REF,
    Type::Array(Arc::new(LazyLock::force(&OBJECT_REF).clone()))
);
cached_type!(
    ARRAY_TFDV_THRESHOLD,
    Type::Array(Arc::new(Type::Struct(
        vec![
            StructField::named("col_name", Type::String),
            StructField::named("threshold", Type::Float64)
        ]
        .into()
    )))
);

cached_type!(
    ML_SPARSE,
    Type::Array(Arc::new(Type::Struct(
        vec![
            StructField::named("index", Type::Int64),
            StructField::named("value", Type::Float64)
        ]
        .into()
    )))
);
fn ai_generate_result(result: Type) -> Type {
    Type::Struct(
        vec![
            StructField::named("result", result),
            StructField::named("full_response", Type::Json),
            StructField::named("status", Type::String),
        ]
        .into(),
    )
}

cached_type!(AI_GENERATE_STRING, ai_generate_result(Type::String));
cached_type!(AI_GENERATE_BOOL, ai_generate_result(Type::Bool));
cached_type!(AI_GENERATE_FLOAT64, ai_generate_result(Type::Float64));
cached_type!(AI_GENERATE_INT64, ai_generate_result(Type::Int64));
cached_type!(
    AI_TOKEN_COUNT,
    Type::Struct(
        vec![
            StructField::named("result", Type::Int64),
            StructField::named("full_response", Type::Json)
        ]
        .into()
    )
);
cached_type!(
    OBJECT_READ_URL,
    Type::Struct(
        vec![
            StructField::named("url", Type::String),
            StructField::named("status", Type::String)
        ]
        .into()
    )
);
cached_type!(
    ARRAY_OBJECT_READ_URL,
    Type::Array(Arc::new(LazyLock::force(&OBJECT_READ_URL).clone()))
);

cached_type!(
    AI_EMBEDDING,
    Type::Struct(
        vec![
            StructField::named("result", LazyLock::force(&ARRAY_FLOAT64).clone()),
            StructField::named("status", Type::String),
        ]
        .into()
    )
);
cached_type!(
    AI_TRANSLATE_DETAILS,
    Type::Struct(
        vec![
            StructField::named("result", Type::String),
            StructField::named("status", Type::String),
            StructField::named("details", Type::Json),
        ]
        .into()
    )
);

fn concrete(ty: &'static LazyLock<Type>) -> SlotKind {
    SlotKind::Concrete(LazyLock::force(ty).clone())
}

pub(super) fn array_int64() -> Type {
    LazyLock::force(&ARRAY_INT64).clone()
}

impl BuiltinArgumentType {
    pub(super) fn kind(self) -> SlotKind {
        match self {
            BuiltinArgumentType::Bool => SlotKind::Concrete(Type::Bool),
            BuiltinArgumentType::Int32 => SlotKind::Concrete(Type::Int32),
            BuiltinArgumentType::Int64 => SlotKind::Concrete(Type::Int64),
            BuiltinArgumentType::Uint32 => SlotKind::Concrete(Type::Uint32),
            BuiltinArgumentType::Uint64 => SlotKind::Concrete(Type::Uint64),
            BuiltinArgumentType::Float32 => SlotKind::Concrete(Type::Float32),
            BuiltinArgumentType::Float64 => SlotKind::Concrete(Type::Float64),
            BuiltinArgumentType::Numeric => SlotKind::Concrete(Type::Numeric),
            BuiltinArgumentType::BigNumeric => SlotKind::Concrete(Type::BigNumeric),
            BuiltinArgumentType::String => SlotKind::Concrete(Type::String),
            BuiltinArgumentType::Bytes => SlotKind::Concrete(Type::Bytes),
            BuiltinArgumentType::Json => SlotKind::Concrete(Type::Json),
            BuiltinArgumentType::Interval => SlotKind::Concrete(Type::Interval),
            BuiltinArgumentType::Geography => SlotKind::Concrete(Type::Geography),
            BuiltinArgumentType::Date => SlotKind::Concrete(Type::Date),
            BuiltinArgumentType::Timestamp => SlotKind::Concrete(Type::Timestamp),
            BuiltinArgumentType::Time => SlotKind::Concrete(Type::Time),
            BuiltinArgumentType::Datetime => SlotKind::Concrete(Type::Datetime),
            BuiltinArgumentType::RangeDate => concrete(&RANGE_DATE),
            BuiltinArgumentType::RangeTimestamp => concrete(&RANGE_TIMESTAMP),
            BuiltinArgumentType::RangeDatetime => concrete(&RANGE_DATETIME),
            BuiltinArgumentType::DatePart => SlotKind::Concrete(Type::DatePart),
            BuiltinArgumentType::NormalizeMode => SlotKind::Concrete(Type::NormalizeMode),
            BuiltinArgumentType::ArrayString => concrete(&ARRAY_STRING),
            BuiltinArgumentType::ArrayBytes => concrete(&ARRAY_BYTES),
            BuiltinArgumentType::ArrayInt64 => concrete(&ARRAY_INT64),
            BuiltinArgumentType::ArrayUint64 => concrete(&ARRAY_UINT64),
            BuiltinArgumentType::ArrayFloat64 => concrete(&ARRAY_FLOAT64),
            BuiltinArgumentType::ArrayNumeric => concrete(&ARRAY_NUMERIC),
            BuiltinArgumentType::ArrayBigNumeric => concrete(&ARRAY_BIGNUMERIC),
            BuiltinArgumentType::ArrayJson => concrete(&ARRAY_JSON),
            BuiltinArgumentType::ArrayGeography => concrete(&ARRAY_GEOGRAPHY),
            BuiltinArgumentType::ArrayDate => concrete(&ARRAY_DATE),
            BuiltinArgumentType::ArrayTimestamp => concrete(&ARRAY_TIMESTAMP),
            BuiltinArgumentType::ArrayInterval => concrete(&ARRAY_INTERVAL),
            BuiltinArgumentType::ArrayRangeDate => concrete(&ARRAY_RANGE_DATE),
            BuiltinArgumentType::ArrayRangeTimestamp => concrete(&ARRAY_RANGE_TIMESTAMP),
            BuiltinArgumentType::ArrayRangeDatetime => concrete(&ARRAY_RANGE_DATETIME),
            BuiltinArgumentType::ArraySparseInt64 => concrete(&ARRAY_SPARSE_INT64),
            BuiltinArgumentType::ArraySparseString => concrete(&ARRAY_SPARSE_STRING),
            BuiltinArgumentType::StructInt64Pair => concrete(&STRUCT_INT64_PAIR),
            BuiltinArgumentType::StructUint64Pair => concrete(&STRUCT_UINT64_PAIR),
            BuiltinArgumentType::StructFloat64Pair => concrete(&STRUCT_FLOAT64_PAIR),
            BuiltinArgumentType::StructNumericPair => concrete(&STRUCT_NUMERIC_PAIR),
            BuiltinArgumentType::GeographyBoundingBox => concrete(&GEOGRAPHY_BOUNDING_BOX),
            BuiltinArgumentType::MlSparse => concrete(&ML_SPARSE),
            BuiltinArgumentType::AiGenerateString => concrete(&AI_GENERATE_STRING),
            BuiltinArgumentType::AiGenerateBool => concrete(&AI_GENERATE_BOOL),
            BuiltinArgumentType::AiGenerateFloat64 => concrete(&AI_GENERATE_FLOAT64),
            BuiltinArgumentType::AiGenerateInt64 => concrete(&AI_GENERATE_INT64),
            BuiltinArgumentType::AiTokenCount => concrete(&AI_TOKEN_COUNT),
            BuiltinArgumentType::ObjectReadUrl => concrete(&OBJECT_READ_URL),
            BuiltinArgumentType::ArrayObjectReadUrl => concrete(&ARRAY_OBJECT_READ_URL),

            BuiltinArgumentType::GeographyRegionStats => concrete(&GEOGRAPHY_REGION_STATS),
            BuiltinArgumentType::StructKeysetChain => concrete(&STRUCT_KEYSET_CHAIN),
            BuiltinArgumentType::StructDlpKeyChain => concrete(&STRUCT_DLP_KEY_CHAIN),
            BuiltinArgumentType::ArrayTermCount => concrete(&ARRAY_TERM_COUNT),
            BuiltinArgumentType::ArrayIndexValue => concrete(&ARRAY_INDEX_VALUE),
            BuiltinArgumentType::MlImageFloat64 => concrete(&ML_IMAGE_FLOAT64),
            BuiltinArgumentType::MlImageInt64 => concrete(&ML_IMAGE_INT64),
            BuiltinArgumentType::ObjectRef => concrete(&OBJECT_REF),
            BuiltinArgumentType::ArrayObjectRef => concrete(&ARRAY_OBJECT_REF),
            BuiltinArgumentType::ArrayTfdvThreshold => concrete(&ARRAY_TFDV_THRESHOLD),

            BuiltinArgumentType::DifferentialPrivacyCountDistinctContributionBoundingStrategy => {
                SlotKind::Concrete(
                    crate::analyzer::types::differential_privacy_count_distinct_strategy_type(),
                )
            }
            BuiltinArgumentType::Any1 => SlotKind::Templated(Templated::Any1),
            BuiltinArgumentType::ArrayAny2 => SlotKind::Templated(Templated::ArrayAny2),
            BuiltinArgumentType::ArrayAny3 => SlotKind::Templated(Templated::ArrayAny3),
            BuiltinArgumentType::ArrayAny4 => SlotKind::Templated(Templated::ArrayAny4),
            BuiltinArgumentType::Any2 => SlotKind::Templated(Templated::Any2),
            BuiltinArgumentType::ArrayAny1 => SlotKind::Templated(Templated::ArrayAny1),
            BuiltinArgumentType::RangeAny1 => SlotKind::Templated(Templated::RangeAny1),
            BuiltinArgumentType::MeasureAny1 => SlotKind::Templated(Templated::MeasureAny1),
            BuiltinArgumentType::TopCountStruct => SlotKind::TopStruct(TopStructField::Count),
            BuiltinArgumentType::TopSumStruct => SlotKind::TopStruct(TopStructField::Sum),
            BuiltinArgumentType::NearestNeighborsStruct => {
                SlotKind::TopStruct(TopStructField::Distance)
            }
            BuiltinArgumentType::Arbitrary => SlotKind::Arbitrary,
            BuiltinArgumentType::ProductResult => SlotKind::ProductResult,
            BuiltinArgumentType::StructAny => SlotKind::StructAny,
            BuiltinArgumentType::GraphPath => SlotKind::GraphPath,
            BuiltinArgumentType::GraphElement => SlotKind::Templated(Templated::GraphElement),
            BuiltinArgumentType::GraphNode => SlotKind::Templated(Templated::GraphNode),
            BuiltinArgumentType::GraphEdge => SlotKind::Templated(Templated::GraphEdge),
            BuiltinArgumentType::GraphResult => SlotKind::GraphResult,
            BuiltinArgumentType::AiEmbedding => concrete(&AI_EMBEDDING),
            BuiltinArgumentType::AiTranslateDetails => concrete(&AI_TRANSLATE_DETAILS),
            BuiltinArgumentType::LambdaAny1ToBool => SlotKind::Lambda(Lambda::Any1ToBool),
            BuiltinArgumentType::LambdaAny1ToAny2 => SlotKind::Lambda(Lambda::Any1ToAny2),
            BuiltinArgumentType::RoundingMode => {
                SlotKind::Concrete(crate::analyzer::types::rounding_mode_type())
            }
        }
    }

    pub(super) fn user_facing_name(self) -> String {
        if matches!(self, Self::ObjectRef | Self::ArrayObjectRef) {
            let SlotKind::Concrete(ty) = self.kind() else {
                unreachable!("object reference signatures have a concrete type");
            };
            return ty.short_type_name();
        }
        match self.kind() {
            SlotKind::Concrete(ty) => ty.to_string(),
            SlotKind::StructAny => "STRUCT".to_string(),
            SlotKind::GraphPath => "GRAPH_PATH".to_string(),
            SlotKind::Templated(Templated::Any1) => "T1".to_string(),
            SlotKind::Templated(Templated::Any3) => "T3".to_string(),
            SlotKind::Templated(Templated::Any4) => "T4".to_string(),
            SlotKind::Templated(Templated::ArrayAny2) => "ARRAY<T2>".to_string(),
            SlotKind::Templated(Templated::ArrayAny3) => "ARRAY<T3>".to_string(),
            SlotKind::Templated(Templated::ArrayAny4) => "ARRAY<T4>".to_string(),
            SlotKind::Templated(Templated::Any2) => "T2".to_string(),
            SlotKind::Templated(Templated::ArrayAny1) => "ARRAY<T1>".to_string(),
            SlotKind::Templated(Templated::RangeAny1) => "RANGE".to_string(),
            SlotKind::Templated(Templated::MeasureAny1) => "MEASURE<T1>".to_string(),
            SlotKind::Templated(Templated::GraphElement) => "GRAPH_ELEMENT".to_string(),
            SlotKind::Templated(Templated::GraphNode) => "GRAPH_NODE".to_string(),
            SlotKind::Templated(Templated::GraphEdge) => "GRAPH_EDGE".to_string(),
            SlotKind::TopStruct(_)
            | SlotKind::Arbitrary
            | SlotKind::ProductResult
            | SlotKind::GraphResult => "ANY".to_string(),
            SlotKind::Lambda(lambda) => lambda.user_facing_name().to_string(),
        }
    }

    pub(super) fn is_supported(self) -> bool {
        match self {
            BuiltinArgumentType::Any1
            | BuiltinArgumentType::ArrayAny2
            | BuiltinArgumentType::ArrayAny3
            | BuiltinArgumentType::ArrayAny4
            | BuiltinArgumentType::Any2
            | BuiltinArgumentType::ArrayAny1
            | BuiltinArgumentType::RangeAny1
            | BuiltinArgumentType::MeasureAny1
            | BuiltinArgumentType::TopCountStruct
            | BuiltinArgumentType::TopSumStruct
            | BuiltinArgumentType::NearestNeighborsStruct
            | BuiltinArgumentType::RoundingMode
            | BuiltinArgumentType::DifferentialPrivacyCountDistinctContributionBoundingStrategy
            | BuiltinArgumentType::DatePart
            | BuiltinArgumentType::NormalizeMode
            | BuiltinArgumentType::Arbitrary
            | BuiltinArgumentType::ProductResult
            | BuiltinArgumentType::LambdaAny1ToBool
            | BuiltinArgumentType::LambdaAny1ToAny2
            | BuiltinArgumentType::Bool
            | BuiltinArgumentType::Int64
            | BuiltinArgumentType::Float64
            | BuiltinArgumentType::String
            | BuiltinArgumentType::Bytes
            | BuiltinArgumentType::Date
            | BuiltinArgumentType::Timestamp
            | BuiltinArgumentType::Numeric
            | BuiltinArgumentType::BigNumeric
            | BuiltinArgumentType::Json
            | BuiltinArgumentType::Interval
            | BuiltinArgumentType::Geography
            | BuiltinArgumentType::Time
            | BuiltinArgumentType::Datetime
            | BuiltinArgumentType::RangeDate
            | BuiltinArgumentType::RangeTimestamp
            | BuiltinArgumentType::RangeDatetime
            | BuiltinArgumentType::ArrayString
            | BuiltinArgumentType::ArrayBytes
            | BuiltinArgumentType::ArrayInt64
            | BuiltinArgumentType::ArrayFloat64
            | BuiltinArgumentType::ArrayDate
            | BuiltinArgumentType::ArrayTimestamp
            | BuiltinArgumentType::ArraySparseInt64
            | BuiltinArgumentType::ArraySparseString
            | BuiltinArgumentType::StructInt64Pair
            | BuiltinArgumentType::StructFloat64Pair
            | BuiltinArgumentType::StructNumericPair
            | BuiltinArgumentType::ArrayNumeric
            | BuiltinArgumentType::ArrayBigNumeric
            | BuiltinArgumentType::ArrayJson
            | BuiltinArgumentType::ArrayGeography
            | BuiltinArgumentType::GeographyBoundingBox
            | BuiltinArgumentType::AiEmbedding
            | BuiltinArgumentType::AiTranslateDetails
            | BuiltinArgumentType::StructAny
            | BuiltinArgumentType::GraphPath
            | BuiltinArgumentType::GraphElement
            | BuiltinArgumentType::GraphNode
            | BuiltinArgumentType::GraphEdge
            | BuiltinArgumentType::GraphResult
            | BuiltinArgumentType::MlSparse
            | BuiltinArgumentType::AiGenerateString
            | BuiltinArgumentType::AiGenerateBool
            | BuiltinArgumentType::AiGenerateFloat64
            | BuiltinArgumentType::AiGenerateInt64
            | BuiltinArgumentType::AiTokenCount
            | BuiltinArgumentType::ObjectReadUrl
            | BuiltinArgumentType::ArrayObjectReadUrl
            | BuiltinArgumentType::GeographyRegionStats
            | BuiltinArgumentType::StructKeysetChain
            | BuiltinArgumentType::StructDlpKeyChain
            | BuiltinArgumentType::ArrayTermCount
            | BuiltinArgumentType::ArrayIndexValue
            | BuiltinArgumentType::MlImageFloat64
            | BuiltinArgumentType::MlImageInt64
            | BuiltinArgumentType::ObjectRef
            | BuiltinArgumentType::ArrayObjectRef
            | BuiltinArgumentType::ArrayTfdvThreshold
            | BuiltinArgumentType::ArrayInterval
            | BuiltinArgumentType::ArrayRangeDate
            | BuiltinArgumentType::ArrayRangeTimestamp
            | BuiltinArgumentType::ArrayRangeDatetime => true,
            BuiltinArgumentType::Int32
            | BuiltinArgumentType::Uint32
            | BuiltinArgumentType::Uint64
            | BuiltinArgumentType::ArrayUint64
            | BuiltinArgumentType::StructUint64Pair
            | BuiltinArgumentType::Float32 => false,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(super) enum Templated {
    Any1,
    Any2,
    Any3,
    Any4,
    ArrayAny1,
    ArrayAny2,
    ArrayAny3,
    ArrayAny4,
    RangeAny1,
    MeasureAny1,
    GraphElement,
    GraphNode,
    GraphEdge,
}

impl Templated {
    pub(super) const COUNT: usize = 13;

    pub(super) fn index(self) -> usize {
        self as usize
    }

    pub(super) fn array_element(self) -> Option<Self> {
        match self {
            Self::ArrayAny1 => Some(Self::Any1),
            Self::ArrayAny2 => Some(Self::Any2),
            Self::ArrayAny3 => Some(Self::Any3),
            Self::ArrayAny4 => Some(Self::Any4),
            Self::Any1
            | Self::Any2
            | Self::Any3
            | Self::Any4
            | Self::RangeAny1
            | Self::MeasureAny1
            | Self::GraphElement
            | Self::GraphNode
            | Self::GraphEdge => None,
        }
    }

    pub(super) fn kind_string(self) -> &'static str {
        match self {
            Templated::Any1 => "<T1>",
            Templated::Any2 => "<T2>",
            Templated::Any3 => "<T3>",
            Templated::Any4 => "<T4>",
            Templated::ArrayAny1 => "<array<T1>>",
            Templated::ArrayAny2 => "<array<T2>>",
            Templated::ArrayAny3 => "<array<T3>>",
            Templated::ArrayAny4 => "<array<T4>>",
            Templated::RangeAny1 => "<range<T>>",
            Templated::MeasureAny1 => "<measure<T1>>",
            Templated::GraphElement => "<graph_element>",
            Templated::GraphNode => "<graph_node>",
            Templated::GraphEdge => "<graph_edge>",
        }
    }
}

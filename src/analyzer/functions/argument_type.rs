use std::sync::{Arc, LazyLock};

use crate::analyzer::types::{
    BITWISE_AGG_MODE, DIFFERENTIAL_PRIVACY_COUNT_DISTINCT_CONTRIBUTION_BOUNDING_STRATEGY,
    ROUNDING_MODE,
};
use crate::types::{StructField, Type};

/// Declares every argument and result type a builtin signature names, with how the matcher
/// treats it.
macro_rules! builtin_argument_types {
    (
        scalars { $($scalar:ident)* }
        composites { $($composite:ident = $ty:expr;)* }
        templated { $($templated:ident)* }
        others { $($(#[$doc:meta])* $other:ident => $kind:expr;)* }
    ) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub(crate) enum BuiltinArgumentType {
            $($scalar,)*
            $($composite,)*
            $($templated,)*
            $($(#[$doc])* $other,)*
        }

        impl BuiltinArgumentType {
            pub(super) fn kind(self) -> ArgumentKind {
                match self {
                    $(Self::$scalar => ArgumentKind::Concrete(&Type::$scalar),)*
                    $(Self::$composite => {
                        static TYPE: LazyLock<Type> = LazyLock::new(|| $ty);
                        ArgumentKind::Concrete(&TYPE)
                    })*
                    $(Self::$templated => ArgumentKind::Templated(Templated::$templated),)*
                    $(Self::$other => $kind,)*
                }
            }

            const fn templated(self) -> Option<Templated> {
                match self {
                    $(Self::$templated => Some(Templated::$templated),)*
                    _ => None,
                }
            }
        }
    };
}

builtin_argument_types! {
    scalars {
        Bool Int64 Float64 Numeric BigNumeric String Bytes Json Interval Geography
        Date Timestamp Time Datetime DatePart NormalizeMode
    }
    composites {
        RangeDate = range(Type::Date);
        RangeTimestamp = range(Type::Timestamp);
        RangeDatetime = range(Type::Datetime);
        ArrayString = array(Type::String);
        ArrayBytes = array(Type::Bytes);
        ArrayInt64 = array(Type::Int64);
        ArrayFloat64 = array(Type::Float64);
        ArrayNumeric = array(Type::Numeric);
        ArrayBigNumeric = array(Type::BigNumeric);
        ArrayJson = array(Type::Json);
        ArrayGeography = array(Type::Geography);
        ArrayDate = array(Type::Date);
        ArrayTimestamp = array(Type::Timestamp);
        ArrayInterval = array(Type::Interval);
        ArrayRangeDate = array(range(Type::Date));
        ArrayRangeTimestamp = array(range(Type::Timestamp));
        ArrayRangeDatetime = array(range(Type::Datetime));
        ArraySparseInt64 = array(record([("key", Type::Int64), ("value", Type::Float64)]));
        ArraySparseString = array(record([("key", Type::String), ("value", Type::Float64)]));
        StructInt64Pair = unnamed_pair(Type::Int64);
        StructFloat64Pair = unnamed_pair(Type::Float64);
        StructNumericPair = unnamed_pair(Type::Numeric);
        GeographyBoundingBox = record(["xmin", "ymin", "xmax", "ymax"].map(|name| (name, Type::Float64)));
        GeographyRegionStats = record([
            ("count", Type::Int64),
            ("min", Type::Float64),
            ("max", Type::Float64),
            ("stdDev", Type::Float64),
            ("sum", Type::Float64),
            ("mean", Type::Float64),
            ("area", Type::Float64),
        ]);
        StructKeysetChain = record([
            ("kms_resource_name", Type::String),
            ("first_level_keyset", Type::Bytes),
            ("second_level_keyset", Type::Bytes),
        ]);
        StructDlpKeyChain =
            record([("kms_resource_name", Type::String), ("wrapped_key", Type::Bytes)]);
        ArrayTermCount = array(record([("term", Type::String), ("count", Type::Int64)]));
        ArrayIndexValue = array(record([("index", Type::String), ("value", Type::Float64)]));
        MlImageFloat64 =
            record([("dimensions", array(Type::Int64)), ("values", array(Type::Float64))]);
        MlImageInt64 = record([("dimensions", array(Type::Int64)), ("values", array(Type::Int64))]);
        ObjectRef = object_ref();
        ArrayObjectRef = array(object_ref());
        ArrayTfdvThreshold =
            array(record([("col_name", Type::String), ("threshold", Type::Float64)]));
        MlSparse = array(record([("index", Type::Int64), ("value", Type::Float64)]));
        AiGenerateString = ai_generate_result(Type::String);
        AiGenerateBool = ai_generate_result(Type::Bool);
        AiGenerateFloat64 = ai_generate_result(Type::Float64);
        AiGenerateInt64 = ai_generate_result(Type::Int64);
        AiTokenCount = record([("result", Type::Int64), ("full_response", Type::Json)]);
        ObjectReadUrl = object_read_url();
        ArrayObjectReadUrl = array(object_read_url());
        AiEmbedding = record([("result", array(Type::Float64)), ("status", Type::String)]);
        AiTranslateDetails = record([
            ("result", Type::String),
            ("status", Type::String),
            ("details", Type::Json),
        ]);
        RoundingMode = Type::Enum(&ROUNDING_MODE);
        BitwiseAggMode = Type::Enum(&BITWISE_AGG_MODE);
        DifferentialPrivacyCountDistinctContributionBoundingStrategy =
            Type::Enum(&DIFFERENTIAL_PRIVACY_COUNT_DISTINCT_CONTRIBUTION_BOUNDING_STRATEGY);
    }
    templated {
        Any1 Any2 ArrayAny1 ArrayAny2 ArrayAny3 ArrayAny4 RangeAny1 MeasureAny1
        GraphElement GraphNode GraphEdge
    }
    others {
        GraphPath => ArgumentKind::GraphPath;
        StructAny => ArgumentKind::StructAny;
        Arbitrary => ArgumentKind::Arbitrary;
        LambdaAny1ToBool => ArgumentKind::Lambda("FUNCTION<T1->BOOL>");
        LambdaAny1ToAny2 => ArgumentKind::Lambda("FUNCTION<T1->T2>");
        TopCountStruct => ArgumentKind::TopStruct(TopStructField::Count);
        TopSumStruct => ArgumentKind::TopStruct(TopStructField::Sum);
        NearestNeighborsStruct => ArgumentKind::TopStruct(TopStructField::Distance);
        /// A result type computed from the call's arguments.
        ComputedResult => ArgumentKind::ComputedResult;
        /// A graph function's result type, computed from its arguments' graph types.
        GraphResult => ArgumentKind::GraphResult;
    }
}

#[derive(Clone, Copy)]
pub(super) enum ArgumentKind {
    Concrete(&'static Type),
    Templated(Templated),
    TopStruct(TopStructField),
    Arbitrary,
    ComputedResult,
    GraphResult,
    StructAny,
    GraphPath,
    /// A lambda, which no argument matches, with its text in a signature.
    Lambda(&'static str),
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

fn array(element: Type) -> Type {
    Type::Array(Arc::new(element))
}

fn range(element: Type) -> Type {
    Type::Range(Arc::new(element))
}

fn record<const N: usize>(fields: [(&str, Type); N]) -> Type {
    Type::Struct(Arc::new(
        fields.map(|(name, ty)| StructField::named(name, ty)).into(),
    ))
}

fn unnamed_pair(ty: Type) -> Type {
    Type::Struct(Arc::new(vec![
        StructField::unnamed(ty.clone()),
        StructField::unnamed(ty),
    ]))
}

fn object_ref() -> Type {
    record([
        ("uri", Type::String),
        ("version", Type::String),
        ("authorizer", Type::String),
        ("details", Type::Json),
    ])
}

fn object_read_url() -> Type {
    record([("url", Type::String), ("status", Type::String)])
}

fn ai_generate_result(result: Type) -> Type {
    record([
        ("result", result),
        ("full_response", Type::Json),
        ("status", Type::String),
    ])
}

impl BuiltinArgumentType {
    /// The templated types this one names, one bit each: itself and its element.
    pub(super) const fn templates(self) -> u16 {
        match self.templated() {
            None => 0,
            Some(kind) => match kind.element() {
                None => kind.bit(),
                Some(element) => kind.bit() | element.bit(),
            },
        }
    }

    /// The type of an argument that is not templated or computed.
    pub(super) fn concrete(self) -> &'static Type {
        let ArgumentKind::Concrete(ty) = self.kind() else {
            unreachable!("{self:?} is not a concrete type");
        };
        ty
    }

    pub(super) fn is_array(self) -> bool {
        match self.kind() {
            ArgumentKind::Concrete(ty) => matches!(ty, Type::Array(_)),
            ArgumentKind::Templated(kind) => kind.is_array(),
            _ => false,
        }
    }

    pub(super) fn user_facing_name(self) -> String {
        match self.kind() {
            ArgumentKind::Concrete(ty)
                if matches!(self, Self::ObjectRef | Self::ArrayObjectRef) =>
            {
                ty.short_type_name()
            }
            ArgumentKind::Concrete(ty) => ty.to_string(),
            ArgumentKind::Templated(kind) => kind.user_facing_name().to_string(),
            ArgumentKind::Lambda(text) => text.to_string(),
            ArgumentKind::StructAny => "STRUCT".to_string(),
            ArgumentKind::GraphPath => "GRAPH_PATH".to_string(),
            ArgumentKind::TopStruct(_)
            | ArgumentKind::Arbitrary
            | ArgumentKind::ComputedResult
            | ArgumentKind::GraphResult => "ANY".to_string(),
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
    /// Every kind, each after the element it is built from.
    pub(super) const ALL: [Self; 13] = [
        Self::Any1,
        Self::Any2,
        Self::Any3,
        Self::Any4,
        Self::MeasureAny1,
        Self::GraphElement,
        Self::GraphNode,
        Self::GraphEdge,
        Self::ArrayAny1,
        Self::ArrayAny2,
        Self::ArrayAny3,
        Self::ArrayAny4,
        Self::RangeAny1,
    ];

    pub(super) const fn bit(self) -> u16 {
        1 << self as u16
    }

    pub(super) const fn is_array(self) -> bool {
        matches!(
            self,
            Self::ArrayAny1 | Self::ArrayAny2 | Self::ArrayAny3 | Self::ArrayAny4
        )
    }

    /// The kind an array, range or measure is built from.
    pub(super) const fn element(self) -> Option<Self> {
        match self {
            Self::ArrayAny1 | Self::RangeAny1 | Self::MeasureAny1 => Some(Self::Any1),
            Self::ArrayAny2 => Some(Self::Any2),
            Self::ArrayAny3 => Some(Self::Any3),
            Self::ArrayAny4 => Some(Self::Any4),
            _ => None,
        }
    }

    fn user_facing_name(self) -> &'static str {
        match self {
            Templated::Any1 => "T1",
            Templated::Any2 => "T2",
            Templated::Any3 => "T3",
            Templated::Any4 => "T4",
            Templated::ArrayAny1 => "ARRAY<T1>",
            Templated::ArrayAny2 => "ARRAY<T2>",
            Templated::ArrayAny3 => "ARRAY<T3>",
            Templated::ArrayAny4 => "ARRAY<T4>",
            Templated::RangeAny1 => "RANGE",
            Templated::MeasureAny1 => "MEASURE<T1>",
            Templated::GraphElement => "GRAPH_ELEMENT",
            Templated::GraphNode => "GRAPH_NODE",
            Templated::GraphEdge => "GRAPH_EDGE",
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

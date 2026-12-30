use std::sync::OnceLock;

use super::argument_check::Arguments;
use super::{ai, ml};
use crate::analyzer::graph;

use crate::analyzer::types::{
    BITWISE_AGG_MODE, DIFFERENTIAL_PRIVACY_COUNT_DISTINCT_CONTRIBUTION_BOUNDING_STRATEGY,
    NORMALIZE_MODE, ROUNDING_MODE,
};
use crate::error::Result;
use crate::types::{GraphElementKind, StructField, Type};
use crate::{analyze_type, parse_type};
use ArgumentKind::Computed;

/// Declares every argument and result type a builtin signature names, with how the matcher
/// treats it.
macro_rules! builtin_argument_types {
    (
        scalars { $($scalar:ident)* }
        composites { $($composite:ident = $sql:expr;)* }
        enums { $($enum:ident = $definition:expr;)* }
        templated { $($templated:ident = $template:expr;)* }
        others { $($(#[$doc:meta])* $other:ident => $kind:expr;)* }
    ) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub(crate) enum BuiltinArgumentType {
            // The composite types are first, so that their numbers index the types made from SQL.
            $($composite,)*
            $($scalar,)*
            $($enum,)*
            $($templated,)*
            $($(#[$doc])* $other,)*
        }

        impl BuiltinArgumentType {
            pub(super) fn kind(self) -> ArgumentKind {
                match self {
                    $(Self::$scalar => ArgumentKind::Concrete(&Type::$scalar),)*
                    $(Self::$composite)|* => ArgumentKind::Concrete(self.composite()),
                    $(Self::$enum => ArgumentKind::Concrete(const { &Type::Enum(&$definition) }),)*
                    $(Self::$templated => ArgumentKind::Templated($template),)*
                    $(Self::$other => $kind,)*
                }
            }

            /// The composite type of this name, resolved from its SQL on first use.
            fn composite(self) -> &'static Type {
                const SQL: &[&str] = &[$($sql),*];
                static TYPES: [OnceLock<Type>; SQL.len()] = [const { OnceLock::new() }; SQL.len()];
                let index = self as usize;
                TYPES[index].get_or_init(|| {
                    let ty = parse_type(SQL[index]).and_then(|ty| analyze_type(&ty, SQL[index]));
                    ty.expect("the SQL of a builtin's type is valid").ty
                })
            }

            const fn templated(self) -> Option<Templated> {
                match self {
                    $(Self::$templated => Some($template),)*
                    _ => None,
                }
            }
        }
    };
}

builtin_argument_types! {
    scalars {
        Bool Int64 Float64 Numeric BigNumeric String Bytes Json Interval Geography
        Date Timestamp Time Datetime DatePart
    }
    composites {
        RangeDate = "RANGE<DATE>";
        RangeTimestamp = "RANGE<TIMESTAMP>";
        RangeDatetime = "RANGE<DATETIME>";
        ArrayString = "ARRAY<STRING>";
        ArrayBytes = "ARRAY<BYTES>";
        ArrayInt64 = "ARRAY<INT64>";
        ArrayFloat64 = "ARRAY<FLOAT64>";
        ArrayNumeric = "ARRAY<NUMERIC>";
        ArrayBigNumeric = "ARRAY<BIGNUMERIC>";
        ArrayJson = "ARRAY<JSON>";
        ArrayGeography = "ARRAY<GEOGRAPHY>";
        ArrayDate = "ARRAY<DATE>";
        ArrayTimestamp = "ARRAY<TIMESTAMP>";
        ArrayInterval = "ARRAY<INTERVAL>";
        ArrayRangeDate = "ARRAY<RANGE<DATE>>";
        ArrayRangeTimestamp = "ARRAY<RANGE<TIMESTAMP>>";
        ArrayRangeDatetime = "ARRAY<RANGE<DATETIME>>";
        ArraySparseInt64 = "ARRAY<STRUCT<key INT64, value FLOAT64>>";
        ArraySparseString = "ARRAY<STRUCT<key STRING, value FLOAT64>>";
        StructInt64Pair = "STRUCT<INT64, INT64>";
        StructFloat64Pair = "STRUCT<FLOAT64, FLOAT64>";
        StructNumericPair = "STRUCT<NUMERIC, NUMERIC>";
        GeographyBoundingBox = "STRUCT<xmin FLOAT64, ymin FLOAT64, xmax FLOAT64, ymax FLOAT64>";
        GeographyRegionStats = "STRUCT<count INT64, min FLOAT64, max FLOAT64, stdDev FLOAT64, \
                                sum FLOAT64, mean FLOAT64, area FLOAT64>";
        StructKeysetChain = "STRUCT<kms_resource_name STRING, first_level_keyset BYTES, \
                             second_level_keyset BYTES>";
        StructDlpKeyChain = "STRUCT<kms_resource_name STRING, wrapped_key BYTES>";
        ArrayTermCount = "ARRAY<STRUCT<term STRING, count INT64>>";
        ArrayIndexValue = "ARRAY<STRUCT<index STRING, value FLOAT64>>";
        MlImageFloat64 = "STRUCT<dimensions ARRAY<INT64>, `values` ARRAY<FLOAT64>>";
        MlImageInt64 = "STRUCT<dimensions ARRAY<INT64>, `values` ARRAY<INT64>>";
        ObjectRef = "STRUCT<uri STRING, version STRING, authorizer STRING, details JSON>";
        ArrayObjectRef = "ARRAY<STRUCT<uri STRING, version STRING, authorizer STRING, \
                          details JSON>>";
        ArrayTfdvThreshold = "ARRAY<STRUCT<col_name STRING, threshold FLOAT64>>";
        MlSparse = "ARRAY<STRUCT<index INT64, value FLOAT64>>";
        AiGenerateString = "STRUCT<result STRING, full_response JSON, status STRING>";
        AiGenerateBool = "STRUCT<result BOOL, full_response JSON, status STRING>";
        AiGenerateFloat64 = "STRUCT<result FLOAT64, full_response JSON, status STRING>";
        AiGenerateInt64 = "STRUCT<result INT64, full_response JSON, status STRING>";
        AiTokenCount = "STRUCT<result INT64, full_response JSON>";
        ObjectReadUrl = "STRUCT<url STRING, status STRING>";
        ArrayObjectReadUrl = "ARRAY<STRUCT<url STRING, status STRING>>";
        AiEmbedding = "STRUCT<result ARRAY<FLOAT64>, status STRING>";
        AiTranslateDetails = "STRUCT<result STRING, status STRING, details JSON>";
    }
    enums {
        NormalizeMode = NORMALIZE_MODE;
        RoundingMode = ROUNDING_MODE;
        BitwiseAggMode = BITWISE_AGG_MODE;
        DifferentialPrivacyCountDistinctContributionBoundingStrategy =
            DIFFERENTIAL_PRIVACY_COUNT_DISTINCT_CONTRIBUTION_BOUNDING_STRATEGY;
    }
    templated {
        Any1 = Templated::Any(1);
        Any2 = Templated::Any(2);
        ArrayAny1 = Templated::Array(1);
        ArrayAny2 = Templated::Array(2);
        ArrayAny3 = Templated::Array(3);
        ArrayAny4 = Templated::Array(4);
        RangeAny1 = Templated::Range;
        MeasureAny1 = Templated::Measure;
        GraphElement = Templated::GraphElement(None);
        GraphNode = Templated::GraphElement(Some(GraphElementKind::Node));
        GraphEdge = Templated::GraphElement(Some(GraphElementKind::Edge));
        GraphPath = Templated::GraphPath;
    }
    others {
        StructAny => ArgumentKind::StructAny;
        Arbitrary => ArgumentKind::Arbitrary;
        LambdaAny1ToBool => ArgumentKind::Lambda("FUNCTION<T1->BOOL>");
        LambdaAny1ToAny2 => ArgumentKind::Lambda("FUNCTION<T1->T2>");
        TopCounts => Computed(|call| Ok(pairs(call, "value", "count", call.args[1].ty())));
        TopSums => Computed(|call| Ok(pairs(call, "value", "sum", call.args[1].ty())));
        NearestNeighbors => Computed(|call| Ok(pairs(call, "neighbor", "distance", &Type::Float64)));
        /// What a graph function reads from the path or the elements that it takes.
        GraphResult => Computed(|call| Ok(graph::result_type(call.function, call.args)));
        RegexpGroups => Computed(super::regexp_groups::result);
        MlExpansion => Computed(ml::expansion);
        MlNormalized => Computed(ml::normalized);
        AiAggregate => Computed(ai::aggregated);
        AiCategories => Computed(ai::categories);
        AiGenerated => Computed(ai::generated);
        AiTranslation => Computed(|call| Ok(ai::translation(call)));
    }
}

/// An array of `STRUCT`s with a value of the first argument and a number of the type `second`.
fn pairs(call: &Arguments<'_>, first_name: &str, second_name: &str, second: &Type) -> Type {
    let fields = vec![
        StructField::named(first_name, call.args[0].ty().clone()),
        StructField::named(second_name, second.clone()),
    ];
    Type::Array(Type::Struct(fields.into()).into())
}

#[derive(Clone, Copy)]
pub(super) enum ArgumentKind {
    Concrete(&'static Type),
    Templated(Templated),
    /// A result type that depends on the arguments.
    Computed(fn(&Arguments<'_>) -> Result<Type>),
    Arbitrary,
    StructAny,
    /// A lambda, which no argument matches, with its text in a signature.
    Lambda(&'static str),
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
            unreachable!("the type is not concrete");
        };
        ty
    }

    pub(super) fn is_array(self) -> bool {
        match self.kind() {
            ArgumentKind::Concrete(ty) => matches!(ty, Type::Array(_)),
            ArgumentKind::Templated(kind) => matches!(kind, Templated::Array(_)),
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
            ArgumentKind::Templated(kind) => kind.user_facing_name(),
            ArgumentKind::Lambda(text) => text.to_string(),
            ArgumentKind::StructAny => "STRUCT".to_string(),
            ArgumentKind::Arbitrary | Computed(_) => "ANY".to_string(),
        }
    }
}

/// A type a signature leaves to the arguments of a call.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Templated {
    /// `T1` to `T4`.
    Any(u8),
    /// An array of one of those.
    Array(u8),
    /// A range of `T1`.
    Range,
    /// A measure of `T1`.
    Measure,
    GraphElement(Option<GraphElementKind>),
    GraphPath,
}

const _: () = {
    let mut at = 0;
    while at < Templated::ALL.len() {
        assert!(Templated::ALL[at].bit() == 1 << at);
        at += 1;
    }
};

impl Templated {
    /// Every kind, each after the element it is built from and in the order of the bits.
    pub(super) const ALL: [Self; 14] = [
        Self::Any(1),
        Self::Any(2),
        Self::Any(3),
        Self::Any(4),
        Self::Measure,
        Self::GraphElement(None),
        Self::GraphElement(Some(GraphElementKind::Node)),
        Self::GraphElement(Some(GraphElementKind::Edge)),
        Self::GraphPath,
        Self::Array(1),
        Self::Array(2),
        Self::Array(3),
        Self::Array(4),
        Self::Range,
    ];

    pub(super) const fn bit(self) -> u16 {
        1 << match self {
            Self::Any(n) => n - 1,
            Self::Measure => 4,
            Self::GraphElement(None) => 5,
            Self::GraphElement(Some(GraphElementKind::Node)) => 6,
            Self::GraphElement(Some(GraphElementKind::Edge)) => 7,
            Self::GraphPath => 8,
            Self::Array(n) => 8 + n,
            Self::Range => 13,
        }
    }

    /// The kinds whose bits `bits` has.
    pub(super) fn of_bits(mut bits: u16) -> impl Iterator<Item = Self> {
        std::iter::from_fn(move || {
            let kind = Self::ALL.get(bits.trailing_zeros() as usize)?;
            bits &= bits - 1;
            Some(*kind)
        })
    }

    /// The kind an array, range or measure is built from.
    pub(super) const fn element(self) -> Option<Self> {
        match self {
            Self::Array(n) => Some(Self::Any(n)),
            Self::Range | Self::Measure => Some(Self::Any(1)),
            Self::Any(_) | Self::GraphElement(_) | Self::GraphPath => None,
        }
    }

    fn user_facing_name(self) -> String {
        match self {
            Self::Range => "RANGE".to_string(),
            _ => {
                let kind = self.kind_string();
                kind[1..kind.len() - 1].to_ascii_uppercase()
            }
        }
    }

    pub(super) fn kind_string(self) -> String {
        match self {
            Self::Any(n) => format!("<T{n}>"),
            Self::Array(n) => format!("<array<T{n}>>"),
            Self::Range => "<range<T>>".to_string(),
            Self::Measure => "<measure<T1>>".to_string(),
            Self::GraphElement(None) => "<graph_element>".to_string(),
            Self::GraphElement(Some(GraphElementKind::Node)) => "<graph_node>".to_string(),
            Self::GraphElement(Some(GraphElementKind::Edge)) => "<graph_edge>".to_string(),
            Self::GraphPath => "<graph_path>".to_string(),
        }
    }
}

use crate::ascii::lower;
use crate::types::Type;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TypeNames {
    WithInt64Aliases,
    BuiltinOnly,
}

const INT64_ALIASES: &[&str] = &["bigint", "byteint", "int", "integer", "smallint", "tinyint"];

fn builtin_type(lower: &str) -> Option<Type> {
    Some(match lower {
        "int64" => Type::Int64,
        "bool" | "boolean" => Type::Bool,
        "float64" => Type::Float64,
        "bytes" => Type::Bytes,
        "string" => Type::String,
        "date" => Type::Date,
        "timestamp" => Type::Timestamp,
        "time" => Type::Time,
        "datetime" => Type::Datetime,
        "interval" => Type::Interval,
        "geography" => Type::Geography,
        "numeric" | "decimal" => Type::Numeric,
        "bignumeric" | "bigdecimal" => Type::BigNumeric,
        "json" => Type::Json,
        _ => return None,
    })
}

/// The type `name` stands for. BigQuery's catalog has no types, so these names are all there are.
pub(crate) fn lookup(name: &str, names: TypeNames) -> Option<Type> {
    let lower = lower(name);
    let lower = lower.as_str();
    builtin_type(lower).or_else(|| {
        (names == TypeNames::WithInt64Aliases && INT64_ALIASES.contains(&lower))
            .then_some(Type::Int64)
    })
}

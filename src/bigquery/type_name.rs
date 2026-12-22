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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn type_names_resolve_as_bigquery_resolves_them() {
        for (name, want) in [
            ("INT64", Some(Type::Int64)),
            ("FLOAT64", Some(Type::Float64)),
            ("BOOL", Some(Type::Bool)),
            ("BOOLEAN", Some(Type::Bool)),
            ("TIME", Some(Type::Time)),
            ("DATETIME", Some(Type::Datetime)),
            ("INTERVAL", Some(Type::Interval)),
            ("JSON", Some(Type::Json)),
            ("GEOGRAPHY", Some(Type::Geography)),
            ("NUMERIC", Some(Type::Numeric)),
            ("DECIMAL", Some(Type::Numeric)),
            ("BIGNUMERIC", Some(Type::BigNumeric)),
            ("BIGDECIMAL", Some(Type::BigNumeric)),
            ("INT32", None),
            ("UINT32", None),
            ("UINT64", None),
            ("DOUBLE", None),
            ("FLOAT", None),
            ("FLOAT32", None),
            ("UUID", None),
            ("TOKENLIST", None),
            ("COLUMN_LIST_SPEC", None),
            ("VARCHAR", None),
            ("INT8", None),
            ("INT4", None),
            ("REAL", None),
            ("INTEGER64", None),
        ] {
            for names in [TypeNames::WithInt64Aliases, TypeNames::BuiltinOnly] {
                assert_eq!(lookup(name, names), want, "{name}");
                for spelling in [name.to_ascii_lowercase(), name.to_ascii_uppercase()] {
                    assert_eq!(lookup(&spelling, names), want, "{spelling}");
                }
            }
        }
        assert_eq!(lookup("Int64", TypeNames::BuiltinOnly), Some(Type::Int64));
        assert_eq!(lookup("iNt32", TypeNames::WithInt64Aliases), None);
    }

    #[test]
    fn int64_aliases_resolve_only_where_bigquery_resolves_them() {
        for name in ["INTEGER", "INT", "BIGINT", "SMALLINT", "TINYINT", "BYTEINT"] {
            for spelling in [name.to_owned(), name.to_ascii_lowercase()] {
                assert_eq!(
                    lookup(&spelling, TypeNames::WithInt64Aliases),
                    Some(Type::Int64),
                    "BigQuery accepts `CAST(1 AS {spelling})` and stores the column type of \
                     `CREATE TABLE t (a {spelling})` as INT64"
                );
                assert_eq!(
                    lookup(&spelling, TypeNames::BuiltinOnly),
                    None,
                    "BigQuery answers `DECLARE x {spelling}` with `Type not found: {spelling}`"
                );
            }
        }
    }
}

use crate::ascii::lower;
use crate::types::Type;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProductMode {
    Internal,
    External,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TypeNames {
    WithInt64Aliases,
    BuiltinOnly,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Lookup {
    Found(Type),
    NotInThisProduct,
    Unknown,
}

const TYPE_NAMES_BIGQUERY_LACKS: &[&str] = &[
    "column_list_spec",
    "double",
    "float",
    "float32",
    "int32",
    "tokenlist",
    "uint32",
    "uint64",
    "uuid",
];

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

pub(crate) fn lookup(name: &str, names: TypeNames) -> Lookup {
    let lower = lower(name);
    let lower = lower.as_str();
    if TYPE_NAMES_BIGQUERY_LACKS.contains(&lower) {
        return Lookup::NotInThisProduct;
    }
    if let Some(ty) = builtin_type(lower) {
        return Lookup::Found(ty);
    }
    match names {
        TypeNames::WithInt64Aliases if INT64_ALIASES.contains(&lower) => Lookup::Found(Type::Int64),
        TypeNames::WithInt64Aliases | TypeNames::BuiltinOnly => Lookup::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn type_names_resolve_as_bigquery_resolves_them() {
        for (name, want) in [
            ("INT64", Lookup::Found(Type::Int64)),
            ("FLOAT64", Lookup::Found(Type::Float64)),
            ("BOOL", Lookup::Found(Type::Bool)),
            ("BOOLEAN", Lookup::Found(Type::Bool)),
            ("TIME", Lookup::Found(Type::Time)),
            ("DATETIME", Lookup::Found(Type::Datetime)),
            ("INTERVAL", Lookup::Found(Type::Interval)),
            ("JSON", Lookup::Found(Type::Json)),
            ("GEOGRAPHY", Lookup::Found(Type::Geography)),
            ("NUMERIC", Lookup::Found(Type::Numeric)),
            ("DECIMAL", Lookup::Found(Type::Numeric)),
            ("BIGNUMERIC", Lookup::Found(Type::BigNumeric)),
            ("BIGDECIMAL", Lookup::Found(Type::BigNumeric)),
            ("INT32", Lookup::NotInThisProduct),
            ("UINT32", Lookup::NotInThisProduct),
            ("UINT64", Lookup::NotInThisProduct),
            ("DOUBLE", Lookup::NotInThisProduct),
            ("FLOAT", Lookup::NotInThisProduct),
            ("FLOAT32", Lookup::NotInThisProduct),
            ("UUID", Lookup::NotInThisProduct),
            ("TOKENLIST", Lookup::NotInThisProduct),
            ("COLUMN_LIST_SPEC", Lookup::NotInThisProduct),
            ("VARCHAR", Lookup::Unknown),
            ("INT8", Lookup::Unknown),
            ("INT4", Lookup::Unknown),
            ("REAL", Lookup::Unknown),
            ("INTEGER64", Lookup::Unknown),
        ] {
            for names in [TypeNames::WithInt64Aliases, TypeNames::BuiltinOnly] {
                assert_eq!(
                    lookup(name, names),
                    want,
                    "a name upstream resolves and BigQuery has no spelling for answers `Type not \
                     found`; a name nothing has ever heard of stays `Unknown` so the caller goes \
                     on to ask the catalog. This test is the whole pin on \
                     `TYPE_NAMES_BIGQUERY_LACKS`: {name}"
                );
                for spelling in [name.to_ascii_lowercase(), name.to_ascii_uppercase()] {
                    assert_eq!(lookup(&spelling, names), want, "{spelling}");
                }
            }
        }
        assert_eq!(
            lookup("Int64", TypeNames::BuiltinOnly),
            Lookup::Found(Type::Int64)
        );
        assert_eq!(
            lookup("iNt32", TypeNames::WithInt64Aliases),
            Lookup::NotInThisProduct
        );
    }

    #[test]
    fn int64_aliases_resolve_only_where_bigquery_resolves_them() {
        for name in ["INTEGER", "INT", "BIGINT", "SMALLINT", "TINYINT", "BYTEINT"] {
            for spelling in [name.to_owned(), name.to_ascii_lowercase()] {
                assert_eq!(
                    lookup(&spelling, TypeNames::WithInt64Aliases),
                    Lookup::Found(Type::Int64),
                    "BigQuery accepts `CAST(1 AS {spelling})` and stores the column type of \
                     `CREATE TABLE t (a {spelling})` as INT64"
                );
                assert_eq!(
                    lookup(&spelling, TypeNames::BuiltinOnly),
                    Lookup::Unknown,
                    "BigQuery answers `DECLARE x {spelling}` with `Type not found: {spelling}`"
                );
            }
        }
    }

    #[test]
    fn a_name_bigquery_lacks_never_also_resolves() {
        for name in TYPE_NAMES_BIGQUERY_LACKS {
            assert!(
                builtin_type(name).is_none() && !INT64_ALIASES.contains(name),
                "{name} sits in `TYPE_NAMES_BIGQUERY_LACKS` and also resolves in `builtin_type` or \
                 `INT64_ALIASES`. \
                 Two answers for one name is how a rejection gets dropped: `lookup` reads the list \
                 first today, so the resolving row is dead until someone reorders the two checks"
            );
        }
        for list in [TYPE_NAMES_BIGQUERY_LACKS, INT64_ALIASES] {
            let mut sorted = list.to_vec();
            sorted.sort_unstable();
            sorted.dedup();
            assert_eq!(
                sorted, list,
                "a list of type names is searched linearly and read by hand, so it is kept \
                 sorted and duplicate-free"
            );
        }
        for alias in INT64_ALIASES {
            assert!(
                builtin_type(alias).is_none(),
                "{alias} is an INT64 alias only where BigQuery's catalog answers it, so \
                 `builtin_type` must not also resolve it everywhere"
            );
        }
    }
}

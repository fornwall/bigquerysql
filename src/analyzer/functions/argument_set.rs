use std::collections::HashSet;
use std::hash::{Hash, Hasher};

use crate::analyzer::types::{Arg, Untyped, ValueSource};
use crate::resolved as r;
use crate::stable_sort;
use crate::types::Type;

/// The arguments that differ in type or in what their value comes from, in argument order.
pub(super) fn distinct<'a>(args: impl Iterator<Item = Arg<'a>>) -> Vec<Arg<'a>> {
    let mut seen = HashSet::new();
    args.filter(|arg| {
        seen.insert(match arg {
            Arg::Untyped(untyped) => ArgKey::Untyped(*untyped),
            Arg::Typed(operand) => ArgKey::Typed(operand.source, TypeKey(operand.ty)),
        })
    })
    .collect()
}

#[derive(PartialEq, Eq, Hash)]
enum ArgKey<'a> {
    Untyped(Untyped),
    Typed(ValueSource, TypeKey<'a>),
}

struct TypeKey<'a>(&'a Type);

impl PartialEq for TypeKey<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.0.same_argument_key(other.0)
    }
}

impl Eq for TypeKey<'_> {}

impl Hash for TypeKey<'_> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.hash(state);
    }
}

pub(in crate::analyzer) fn argument_type_set(args: &[r::Expr]) -> String {
    type_set(distinct(args.iter().map(Arg::of)))
}

/// `{INT64, STRING}`: the types of `args`, ordered by type kind and then with literals last.
pub(super) fn type_set(mut args: Vec<Arg<'_>>) -> String {
    stable_sort::sort_by_key(&mut args, |arg| {
        let ty = arg.type_of();
        let class = match arg {
            Arg::Untyped(_) => 2,
            Arg::Typed(operand) => match operand.source {
                ValueSource::Expression | ValueSource::Parameter => 0,
                ValueSource::Literal => 1,
                ValueSource::LiteralElement => 2,
            },
        };
        let text = match arg {
            Arg::Untyped(Untyped::EmptyArray) => "empty array".to_string(),
            _ if ty.is_simple_type() => String::new(),
            Arg::Typed(operand) if operand.source == ValueSource::LiteralElement => {
                format!("null {}", ty.debug_string())
            }
            _ => ty.debug_string(),
        };
        (ty.kind(), class, text)
    });
    let names: Vec<String> = args
        .iter()
        .map(|arg| match arg {
            Arg::Untyped(Untyped::Null) => "NULL".to_string(),
            Arg::Untyped(Untyped::EmptyArray) => "[]".to_string(),
            _ => arg.type_of().internal_short_type_name(),
        })
        .collect();
    format!("{{{}}}", names.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analyzer::types::Operand;
    use crate::types::StructField;
    use std::hash::{BuildHasher, RandomState};
    use std::sync::Arc;

    #[test]
    fn shared_argument_types_dedupe_without_expanding() {
        use crate::types::sharing_tests::{DEEP, dag};

        let types = [dag(DEEP, Type::Int64), dag(DEEP, Type::Int64)];
        let args = distinct(types.iter().map(|ty| Arg::Typed(Operand::plain(ty))));
        assert_eq!(args.len(), 1);
    }

    #[test]
    fn argument_keys_ignore_field_name_case_without_folding_unicode() {
        let hasher = RandomState::new();
        let named = |name: Option<&str>| {
            Type::Struct(Arc::new(vec![StructField {
                name: name.map(str::to_owned),
                ty: Type::Int64,
            }]))
        };
        let wrappers: [fn(Type) -> Type; 3] = [
            |ty| ty,
            |ty| Type::Array(ty.into()),
            |ty| Type::Range(ty.into()),
        ];
        for wrap in wrappers {
            for (left, right, equal) in [
                (Some("Field"), Some("FIELD"), true),
                (None, Some(""), true),
                (Some("ÅA"), Some("Åa"), true),
                (Some("Å"), Some("å"), false),
            ] {
                let (left, right) = (wrap(named(left)), wrap(named(right)));
                assert_eq!(TypeKey(&left) == TypeKey(&right), equal);
                if equal {
                    assert_eq!(
                        hasher.hash_one(TypeKey(&left)),
                        hasher.hash_one(TypeKey(&right))
                    );
                }
            }
        }
    }
}

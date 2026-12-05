use std::collections::HashSet;
use std::hash::{Hash, Hasher};

use super::message::{Category, Member};
use crate::types::Type;

const MAX_SIZE_BEFORE_MAKING_HASH_SET: usize = 4;

#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum SetKind {
    #[default]
    UntypedNull,
    UntypedEmptyArray,
    Typed,
}

#[derive(Clone, Default)]
pub(super) struct KindTypeSet<'a> {
    pub(super) kind: SetKind,
    pub(super) typed: Vec<Member<'a>>,
    membership: Option<HashSet<(TypeKey, Category)>>,
}

impl<'a> KindTypeSet<'a> {
    pub(super) fn set_to_untyped_empty_array(&mut self) {
        if self.kind != SetKind::Typed {
            self.kind = SetKind::UntypedEmptyArray;
        }
    }

    pub(super) fn insert_typed(&mut self, member: Member<'a>) {
        self.kind = SetKind::Typed;
        if let Some(membership) = &mut self.membership {
            if membership.insert(member_key(&member)) {
                self.typed.push(member);
            }
            return;
        }
        if self.typed.iter().any(|held| {
            held.category() == member.category()
                && held
                    .ty()
                    .zip(member.ty())
                    .is_some_and(|(a, b)| a.same_argument_key(b))
        }) {
            return;
        }
        self.typed.push(member);
        if self.typed.len() > MAX_SIZE_BEFORE_MAKING_HASH_SET {
            self.membership = Some(self.typed.iter().map(member_key).collect());
        }
    }
}

pub(super) fn distinct_members<'a>(
    members: impl IntoIterator<Item = Member<'a>>,
) -> Vec<Member<'a>> {
    let mut held = HashSet::new();
    members
        .into_iter()
        .filter(|member| held.insert((member.category(), member.ty().cloned().map(TypeKey))))
        .collect()
}

#[derive(Clone)]
struct TypeKey(Type);

impl PartialEq for TypeKey {
    fn eq(&self, other: &Self) -> bool {
        self.0.same_argument_key(&other.0)
    }
}

impl Eq for TypeKey {}

impl Hash for TypeKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.hash_argument_key(state);
    }
}

fn member_key(member: &Member<'_>) -> (TypeKey, Category) {
    (
        TypeKey(
            member
                .ty()
                .expect("a typed argument set holds no untyped member")
                .clone(),
        ),
        member.category(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::hash::{BuildHasher, RandomState};
    use std::sync::Arc;

    fn element(ty: Type, parameter: bool) -> Member<'static> {
        Member::Element {
            ty,
            literal: false,
            parameter,
        }
    }

    #[test]
    fn shared_argument_types_dedupe_without_expanding_before_and_after_indexing() {
        use crate::types::sharing_tests::{dag, measured};

        for depth in [4, 8, 16, 32] {
            for indexed in [false, true] {
                let mut set = KindTypeSet::default();
                if indexed {
                    for ty in [
                        Type::Bool,
                        Type::Bytes,
                        Type::Date,
                        Type::String,
                        Type::Int64,
                    ] {
                        set.insert_typed(element(ty, false));
                    }
                }
                set.insert_typed(element(dag(depth, Type::Int64), false));
                let before = set.typed.len();
                let ((), visits) = measured(|| {
                    set.insert_typed(element(dag(depth, Type::Int64), false));
                });
                assert_eq!(set.typed.len(), before);
                assert_eq!(visits, (depth + 2) * if indexed { 2 } else { 1 });
            }
        }
    }

    #[test]
    fn kind_type_set_escalates_after_five_distinct_members() {
        let mut set = KindTypeSet::default();
        for ty in [Type::Int64, Type::String, Type::Bool, Type::Date] {
            set.insert_typed(element(ty, false));
        }
        assert!(set.membership.is_none());

        set.insert_typed(element(Type::Bytes, false));
        assert_eq!(set.typed.len(), 5);
        assert_eq!(set.membership.as_ref().map(HashSet::len), Some(5));

        set.insert_typed(element(Type::Int64, false));
        assert_eq!(set.typed.len(), 5);
        set.insert_typed(element(Type::Int64, true));
        set.insert_typed(element(Type::Int64, true));
        assert_eq!(set.typed.len(), 6);
        assert_eq!(set.membership.as_ref().map(HashSet::len), Some(6));

        assert_eq!(
            set.typed
                .iter()
                .map(|member| member.ty().expect("test members are typed").clone())
                .collect::<Vec<_>>(),
            [
                Type::Int64,
                Type::String,
                Type::Bool,
                Type::Date,
                Type::Bytes,
                Type::Int64,
            ]
        );
        assert!(set.typed[0].category() == Category::Expression);
        assert!(set.typed[5].category() == Category::Parameter);
    }

    #[test]
    fn a_hashed_kind_type_set_dedupes_composites_as_type_equals_does() {
        let named = |name: &str, ty: Type| {
            Type::Struct(Arc::new(vec![crate::types::StructField {
                name: Some(name.to_string()),
                ty,
            }]))
        };
        let distinct: Vec<Type> = (0..6)
            .map(|i| named(&format!("a{i}"), Type::Int64))
            .collect();
        let respelled = [
            named("A0", Type::Int64),
            Type::Array(Arc::new(named("A1", Type::Int64))),
            named("a2", named("X", Type::Int64)),
        ];
        let mut set = KindTypeSet::default();
        for ty in distinct.iter().chain(
            [
                Type::Array(Arc::new(distinct[1].clone())),
                named("a2", named("x", Type::Int64)),
            ]
            .iter(),
        ) {
            set.insert_typed(element(ty.clone(), false));
        }
        assert!(set.membership.is_some());
        let held = set.typed.len();
        for ty in respelled {
            assert!(
                set.typed
                    .iter()
                    .any(|member| member.ty().expect("test members are typed").equals(&ty)),
                "`{ty:?}` equals a held member",
            );
            set.insert_typed(element(ty, false));
        }
        assert_eq!(set.typed.len(), held);
        set.insert_typed(element(named("a7", Type::Int64), false));
        assert_eq!(set.typed.len(), held + 1);
    }

    #[test]
    fn indexed_composite_keys_share_the_original_type() {
        let fields = Arc::new(vec![crate::types::StructField::named("Field", Type::Int64)]);
        let member = element(Type::Struct(Arc::clone(&fields)), false);
        let (key, _) = member_key(&member);
        let Type::Struct(held) = &key.0 else {
            panic!("a struct key retains its type")
        };
        assert!(Arc::ptr_eq(&fields, held));
    }

    #[test]
    fn type_keys_hash_equal_spellings_without_folding_unicode() {
        let hasher = RandomState::new();
        let named = |name: Option<&str>| {
            Type::Struct(Arc::new(vec![crate::types::StructField {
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
                let left = TypeKey(wrap(named(left)));
                let right = TypeKey(wrap(named(right)));
                assert_eq!(left == right, equal);
                if equal {
                    assert_eq!(hasher.hash_one(&left), hasher.hash_one(&right));
                }
            }
        }
    }
}

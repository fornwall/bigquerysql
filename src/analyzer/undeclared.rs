use crate::analysis::UndeclaredParameters;
use crate::error::{Error, Result, Span};
use crate::options::QueryParameters;
use crate::resolved as r;
use crate::types::Type;
use std::cell::RefCell;
use std::collections::{BTreeMap, btree_map::Entry};

#[derive(Debug, Default)]
pub(super) struct UndeclaredParameterLog {
    entries: RefCell<Entries>,
}

#[derive(Debug, Default)]
struct Entries {
    untyped: BTreeMap<usize, (r::ParameterBinding, Span)>,
    inferred: Vec<(r::ParameterBinding, Span, Type)>,
}

impl UndeclaredParameterLog {
    pub(super) fn record_untyped(&self, binding: &r::ParameterBinding, span: Span) {
        self.entries
            .borrow_mut()
            .untyped
            .insert(span.start, (binding.clone(), span));
    }

    pub(super) fn assign(&self, expr: &r::Expr, target: &Type) -> Option<r::Expr> {
        let r::Expr::Parameter {
            binding,
            declaration: r::ParameterDeclaration::UndeclaredUntyped(span),
            ..
        } = expr
        else {
            return None;
        };
        let mut entries = self.entries.borrow_mut();
        entries.untyped.remove(&span.start);
        entries
            .inferred
            .push((binding.clone(), *span, target.clone()));
        Some(r::Expr::Parameter {
            binding: binding.clone(),
            ty: target.clone(),
            declaration: r::ParameterDeclaration::UndeclaredInferred(*span),
        })
    }

    pub(super) fn finish(
        self,
        parameters: &QueryParameters,
    ) -> Result<Option<UndeclaredParameters>> {
        let Entries { untyped, inferred } = self.entries.into_inner();
        let inferred = inferred.into_iter().chain(
            untyped
                .into_values()
                .map(|(binding, span)| (binding, span, Type::Int64)),
        );
        match parameters {
            QueryParameters::UndeclaredNamed(_) => {
                Ok(Some(UndeclaredParameters::Named(fold_named(inferred)?)))
            }
            QueryParameters::UndeclaredPositional => {
                let by_position: BTreeMap<_, _> = inferred
                    .map(|(binding, _, ty)| {
                        let r::ParameterBinding::Position(position) = binding else {
                            unreachable!(
                                "positional parameter mode resolves every parameter to a position"
                            );
                        };
                        (position, ty)
                    })
                    .collect();
                Ok(Some(UndeclaredParameters::Positional(
                    by_position.into_values().collect(),
                )))
            }
            QueryParameters::Named(_) | QueryParameters::Positional(_) | QueryParameters::None => {
                Ok(None)
            }
        }
    }
}

fn fold_named(
    inferred: impl Iterator<Item = (r::ParameterBinding, Span, Type)>,
) -> Result<BTreeMap<String, Type>> {
    let mut byname: BTreeMap<String, Result<Type>> = BTreeMap::new();
    for (binding, span, ty) in inferred {
        let r::ParameterBinding::Name(name) = binding else {
            unreachable!("named parameter mode resolves every parameter to a name");
        };
        match byname.entry(name) {
            Entry::Vacant(entry) => {
                entry.insert(Ok(ty));
            }
            Entry::Occupied(mut entry) => {
                if let Ok(first) = entry.get()
                    && !first.equals(&ty)
                {
                    let error = Error::type_mismatch(
                        Some(span),
                        format!(
                            "Undeclared parameter '{}' is used assuming different types ({} vs {})",
                            entry.key(),
                            first.short_type_name(),
                            ty.short_type_name(),
                        ),
                    );
                    *entry.get_mut() = Err(error);
                }
            }
        }
    }
    byname
        .into_iter()
        .map(|(name, ty)| ty.map(|ty| (name, ty)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_conflicts_follow_name_order_then_inference_order() {
        let inferred = [
            ("z", 0, Type::Int64),
            ("z", 1, Type::Bool),
            ("a", 4, Type::String),
            ("a", 3, Type::Bytes),
            ("a", 2, Type::Int64),
        ]
        .into_iter()
        .map(|(name, at, ty)| {
            (
                r::ParameterBinding::Name(name.to_string()),
                Span::new(at, at + 1),
                ty,
            )
        });
        assert_eq!(
            fold_named(inferred).expect_err("both names have conflicting inferences"),
            Error::type_mismatch(
                Some(Span::new(3, 4)),
                "Undeclared parameter 'a' is used assuming different types (STRING vs BYTES)",
            ),
        );
    }

    #[test]
    fn equal_named_inferences_keep_the_first_type() {
        let named_struct =
            |name| Type::Struct(vec![crate::types::StructField::named(name, Type::Int64)].into());
        let first = named_struct("Field");
        let inferred = [
            ("p", first.clone()),
            ("q", Type::Bool),
            ("p", named_struct("FIELD")),
        ]
        .into_iter()
        .enumerate()
        .map(|(at, (name, ty))| {
            (
                r::ParameterBinding::Name(name.to_string()),
                Span::new(at, at + 1),
                ty,
            )
        });
        assert_eq!(
            fold_named(inferred).expect("field-name case does not change type equality"),
            BTreeMap::from([("p".to_string(), first), ("q".to_string(), Type::Bool)]),
        );
    }
}

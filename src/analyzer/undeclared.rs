use crate::analysis::UndeclaredParameters;
use crate::error::{Error, Result, Span};
use crate::hash::HashMap;
use crate::options::QueryParameters;
use crate::resolved as r;
use crate::stable_sort;
use crate::types::Type;
use std::cell::RefCell;
use std::collections::BTreeMap;

#[derive(Debug, Default)]
pub(super) struct UndeclaredParameterLog {
    entries: RefCell<Entries>,
}

#[derive(Debug, Default)]
struct Entries {
    /// The parameters that have no type yet, by where they start.
    untyped: HashMap<usize, Option<(r::ParameterBinding, Span)>>,
    inferred: Vec<(r::ParameterBinding, Span, Type)>,
}

impl UndeclaredParameterLog {
    pub(super) fn record_untyped(&self, binding: &r::ParameterBinding, span: Span) {
        self.entries
            .borrow_mut()
            .untyped
            .insert(span.start, Some((binding.clone(), span)));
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
        entries.untyped.insert(span.start, None);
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
        let Entries {
            untyped,
            mut inferred,
        } = self.entries.into_inner();
        let mut untyped: Vec<_> = untyped.into_iter().filter_map(|(_, entry)| entry).collect();
        stable_sort::sort_by_key(&mut untyped, |(_, span)| span.start);
        let default = |(binding, span)| (binding, span, Type::Int64);
        inferred.extend(untyped.into_iter().map(default));
        match parameters {
            QueryParameters::UndeclaredNamed(_) => {
                Ok(Some(UndeclaredParameters::Named(fold_named(inferred)?)))
            }
            QueryParameters::UndeclaredPositional => {
                let mut types = Vec::new();
                for (binding, _, ty) in inferred {
                    let r::ParameterBinding::Position(position) = binding else {
                        unreachable!(
                            "positional parameter mode resolves every parameter to a position"
                        );
                    };
                    let position = position as usize;
                    types.resize(types.len().max(position), None);
                    types[position - 1] = Some(ty);
                }
                Ok(Some(UndeclaredParameters::Positional(
                    types.into_iter().flatten().collect(),
                )))
            }
            QueryParameters::Named(_) | QueryParameters::Positional(_) | QueryParameters::None => {
                Ok(None)
            }
        }
    }
}

/// The type of each parameter, or the first conflict by name and then in the order of inference.
fn fold_named(
    mut inferred: Vec<(r::ParameterBinding, Span, Type)>,
) -> Result<BTreeMap<String, Type>> {
    stable_sort::sort_by(&mut inferred, |(a, ..), (b, ..)| a.cmp(b));
    let mut named: Vec<(String, Type)> = Vec::new();
    for (binding, span, ty) in inferred {
        let r::ParameterBinding::Name(name) = binding else {
            unreachable!("named parameter mode resolves every parameter to a name");
        };
        match named.last() {
            Some((last, first)) if *last == name => {
                if !first.equals(&ty) {
                    return Err(Error::type_mismatch(
                        span,
                        format!(
                            "Undeclared parameter '{name}' is used assuming different types \
                             ({} vs {})",
                            first.short_type_name(),
                            ty.short_type_name(),
                        ),
                    ));
                }
            }
            _ => named.push((name, ty)),
        }
    }
    Ok(named.into_iter().collect())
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
            fold_named(inferred.collect()).expect_err("both names have conflicting inferences"),
            Error::type_mismatch(
                Span::new(3, 4),
                "Undeclared parameter 'a' is used assuming different types (STRING vs BYTES)"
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
            fold_named(inferred.collect()).expect("field-name case does not change type equality"),
            BTreeMap::from([("p".to_string(), first), ("q".to_string(), Type::Bool)]),
        );
    }
}

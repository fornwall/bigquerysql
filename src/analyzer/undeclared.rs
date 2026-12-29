use crate::analysis::UndeclaredParameter;
use crate::error::{Error, Result, Span};
use crate::hash::HashMap;
use crate::resolved as r;
use crate::stable_sort;
use crate::types::Type;
use std::cell::RefCell;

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

    /// The parameters and their types, or the first conflict of the types of one name.
    pub(super) fn finish(self) -> Result<Vec<UndeclaredParameter>> {
        let Entries {
            untyped,
            mut inferred,
        } = self.entries.into_inner();
        let mut untyped: Vec<_> = untyped.into_iter().filter_map(|(_, entry)| entry).collect();
        stable_sort::sort_by_key(&mut untyped, |(_, span)| span.start);
        let default = |(binding, span)| (binding, span, Type::Int64);
        inferred.extend(untyped.into_iter().map(default));
        // By name or position, and then in the order of inference.
        stable_sort::sort_by(&mut inferred, |(a, ..), (b, ..)| a.cmp(b));
        let mut parameters: Vec<(r::ParameterBinding, Type)> = Vec::new();
        for (binding, span, ty) in inferred {
            match parameters.last_mut() {
                Some((last, known)) if *last == binding => match &binding {
                    r::ParameterBinding::Name(name) if !known.equals(&ty) => {
                        return Err(Error::type_mismatch(
                            span,
                            format!(
                                "Undeclared parameter '{name}' is used assuming different types \
                                 ({} vs {})",
                                known.short_type_name(),
                                ty.short_type_name(),
                            ),
                        ));
                    }
                    r::ParameterBinding::Name(_) => {}
                    r::ParameterBinding::Position(_) => *known = ty,
                },
                _ => parameters.push((binding, ty)),
            }
        }
        let parameters = parameters.into_iter().map(|(binding, ty)| {
            let name = match binding {
                r::ParameterBinding::Name(name) => Some(name),
                r::ParameterBinding::Position(_) => None,
            };
            UndeclaredParameter { name, ty }
        });
        Ok(parameters.collect())
    }
}

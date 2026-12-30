use super::matcher::Matched;
use crate::error::{Error, Result, Span};
use crate::function::BuiltinFunction;
use crate::resolved as r;
use crate::types::{Collation, Type};
use CollationUse::*;

/// What a function does with the collations of its arguments.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CollationUse {
    /// The result has them.
    Propagates,
    /// The result has the first argument's.
    PropagatesFirst,
    /// They decide how the function compares, and the result has them.
    Operates,
    /// A `CASE`, whose results are among its values, and which compares its operand if it has one.
    Case {
        operand: bool,
    },
    /// The result has the one that the second argument, a string literal, names.
    Names,
    Ignores,
    Rejects,
}

impl CollationUse {
    fn propagates(self, index: usize, len: usize) -> bool {
        match self {
            Propagates | Operates => true,
            PropagatesFirst => index == 0,
            Case { operand } => is_case_value(operand, index, len),
            Names | Ignores | Rejects => false,
        }
    }

    fn operates(self, index: usize, len: usize) -> bool {
        match self {
            Operates => true,
            Case { operand } => operand && !is_case_value(operand, index, len),
            _ => false,
        }
    }
}

/// Whether the argument is one that a `CASE` can return: each `THEN` and, last, the `ELSE`.
fn is_case_value(operand: bool, index: usize, len: usize) -> bool {
    index + 1 == len || index > 0 && index.is_multiple_of(2) == operand
}

pub(crate) fn merge_collation(
    accumulated: &mut Collation,
    incoming: &Collation,
) -> std::result::Result<(), (Collation, Collation)> {
    if !incoming.is_specified() {
        return Ok(());
    }
    if !accumulated.is_specified() {
        *accumulated = incoming.clone();
        return Ok(());
    }
    if let (Collation::Children(left), Collation::Children(right)) = (&mut *accumulated, incoming) {
        assert_eq!(
            left.len(),
            right.len(),
            "a compatible annotation has one entry per type child"
        );
        let left = std::sync::Arc::make_mut(left);
        for (slot, value) in left.iter_mut().zip(right.iter()) {
            merge_collation(slot, value)?;
        }
        return Ok(());
    }
    assert!(
        !matches!(accumulated, Collation::Children(_))
            && !matches!(incoming, Collation::Children(_)),
        "a compatible annotation has the same shape as its argument type"
    );
    if accumulated == incoming {
        Ok(())
    } else {
        Err((incoming.clone(), accumulated.clone()))
    }
}

pub(crate) fn scalar_collation_name(collation: &Collation) -> &str {
    match collation {
        Collation::Named(spec) => spec,
        Collation::UndCi => "und:ci",
        Collation::Unspecified | Collation::Children(_) => {
            unreachable!("a merge conflict identifies scalar leaves")
        }
    }
}

/// `collation` as GoogleSQL prints it: `_` for none and `<...>` around a composite type's. An
/// annotation map labels each name and prints `_` for a composite type without any.
fn collation_text(collation: &Collation, annotation_map: bool) -> String {
    match collation {
        Collation::Named(_) | Collation::UndCi => {
            let name = scalar_collation_name(collation);
            if annotation_map {
                format!("{{Collation:\"{name}\"}}")
            } else {
                format!("\"{name}\"")
            }
        }
        Collation::Children(children) => {
            let children: Vec<String> = children
                .iter()
                .map(|child| collation_text(child, annotation_map))
                .collect();
            format!("<{}>", children.join(","))
        }
        Collation::Unspecified => "_".to_string(),
    }
}

pub(crate) fn collation_debug(collation: &Collation) -> String {
    collation_text(collation, false)
}

pub(crate) fn annotation_map_debug(collation: &Collation) -> String {
    if collation.is_specified() {
        collation_text(collation, true)
    } else {
        "null".to_string()
    }
}

pub(crate) fn reject_sql_argument_annotations(
    argument: &r::Expr,
    parameter_name: &str,
    span: Span,
) -> Result<()> {
    if !argument.value_collation().is_specified() {
        return Ok(());
    }
    Err(invalid!(
        span,
        "Annotations on arguments of SQL functions are not supported, but found annotations on \
         argument {parameter_name}"
    ))
}

fn type_supports_collation(ty: &Type) -> bool {
    match ty {
        Type::String => true,
        Type::Array(element) => type_supports_collation(element),
        Type::Struct(fields) => fields
            .iter()
            .any(|field| type_supports_collation(&field.ty)),
        _ => false,
    }
}

pub(super) fn resolve_call_collations(
    function: BuiltinFunction,
    args: &[r::Expr],
    ret: &Type,
    sql_name: &dyn Fn() -> String,
    span: Span,
    distinct: bool,
    matched: Option<&Matched>,
) -> Result<r::OperationCollation> {
    let collation_use = function.definition().collation;
    if collation_use == Names {
        let r::Expr::Literal {
            value: r::Value::String(name),
            ..
        } = &args[1]
        else {
            unreachable!("the function's check requires a string literal");
        };
        return Ok(r::OperationCollation::new(
            Collation::default(),
            Collation::named(name),
        ));
    }
    let propagates = type_supports_collation(ret);
    if !propagates && !distinct && matches!(collation_use, Propagates | PropagatesFirst | Ignores) {
        return Ok(r::OperationCollation::default());
    }
    let mut result = Collation::Unspecified;
    let mut operation = Collation::Unspecified;
    for (index, arg) in args.iter().enumerate() {
        let collation = arg.value_collation();
        if !collation.is_specified() {
            continue;
        }
        // A collated path may read a JSON value, though not a text.
        if collation_use == Rejects && *args[0].ty() != Type::Json {
            return Err(Error::type_mismatch(
                span,
                format!(
                    "Collation is not allowed on argument {} ({}){}",
                    index + 1,
                    collation_debug(&collation),
                    match arg.ty() {
                        Type::String => ". Use COLLATE(arg, '') to remove collation",
                        _ => "",
                    }
                ),
            ));
        }
        let param = matched.and_then(|matched| matched.param(index));
        // A function that takes an array and returns none reads the elements.
        let (ty, collation) = match arg.ty() {
            Type::Array(element)
                if !matches!(ret, Type::Array(_))
                    && param.is_none_or(|param| param.ty.is_array()) =>
            {
                (&**element, collation.child(0).clone())
            }
            ty => (ty, collation),
        };
        let merge = |accumulated: &mut Collation, incoming: &Collation| {
            merge_collation(accumulated, incoming).map_err(|(incoming, accumulated)| {
                let name = param.and_then(|param| param.name);
                Error::type_mismatch(
                    span,
                    format!(
                        "Collation conflict: \"{}\" vs. \"{}\". Collation on argument {} ({}) in \
                         function {} is not compatible with other arguments",
                        scalar_collation_name(&incoming),
                        scalar_collation_name(&accumulated),
                        name.map_or_else(|| (index + 1).to_string(), str::to_owned),
                        collation_debug(&collation),
                        sql_name(),
                    ),
                )
            })
        };
        if propagates && collation_use.propagates(index, args.len()) {
            match ret {
                _ if ty.equivalent(ret) => merge(&mut result, &collation)?,
                Type::Array(element) if ty.equivalent(element) => {
                    merge(&mut result, &Collation::nested([collation.clone()]))?;
                }
                _ => {}
            }
        }
        if distinct || collation_use.operates(index, args.len()) {
            merge(&mut operation, &collation)?;
        }
    }
    debug_assert!(result.is_compatible_with(ret));
    Ok(r::OperationCollation::new(operation, result))
}

use super::matcher::Matched;
use crate::error::{Error, Result, Span};
use crate::function::BuiltinFunction;
use crate::resolved as r;
use crate::types::{Collation, Type};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CollationUse {
    Propagates,
    Operates,
    OperatesOnCaseComparands,
    Rejects,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CollationPropagation {
    EveryArgument,
    NoArgument,
    FirstArgument,
    CaseResults,
    CaseWithValueResults,
}

pub(in crate::analyzer) fn merge_collation(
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

pub(in crate::analyzer) fn scalar_collation_name(collation: &Collation) -> &str {
    match collation {
        Collation::Named(spec) => spec,
        Collation::UndCi => "und:ci",
        Collation::Unspecified | Collation::Children(_) => {
            unreachable!("a merge conflict identifies scalar leaves")
        }
    }
}

#[derive(Clone, Copy)]
enum CollationRendering {
    Debug,
    AnnotationMap,
}

impl CollationRendering {
    fn leaf(self, spec: &str) -> String {
        match self {
            Self::Debug => format!("\"{spec}\""),
            Self::AnnotationMap => format!("{{Collation:\"{spec}\"}}"),
        }
    }

    const fn collapses_unspecified_subtree(self) -> bool {
        matches!(self, Self::AnnotationMap)
    }
}

fn render_collation(collation: &Collation, rendering: CollationRendering) -> String {
    if rendering.collapses_unspecified_subtree() && !collation.is_specified() {
        return "_".to_string();
    }
    match collation {
        Collation::Unspecified => "_".to_string(),
        Collation::Named(spec) => rendering.leaf(spec),
        Collation::UndCi => rendering.leaf("und:ci"),
        Collation::Children(children) => {
            let mut rendered = String::from("<");
            for (index, child) in children.iter().enumerate() {
                if index > 0 {
                    rendered.push(',');
                }
                rendered.push_str(&render_collation(child, rendering));
            }
            rendered.push('>');
            rendered
        }
    }
}

pub(crate) fn collation_debug(collation: &Collation) -> String {
    render_collation(collation, CollationRendering::Debug)
}

pub(in crate::analyzer) fn annotation_map_debug(collation: &Collation) -> String {
    if collation.is_specified() {
        render_collation(collation, CollationRendering::AnnotationMap)
    } else {
        "null".to_string()
    }
}

pub(in crate::analyzer) fn reject_sql_argument_annotations(
    argument: &r::Expr,
    parameter_name: Option<&str>,
    span: Span,
) -> Result<()> {
    if !argument.value_collation().is_specified() {
        return Ok(());
    }
    let parameter_name = parameter_name.ok_or_else(|| {
        Error::unsupported("a collated argument to an unnamed SQL function parameter")
    })?;
    Err(Error::invalid_clause_argument(
        Some(span),
        format!(
            "Annotations on arguments of SQL functions are not supported, but found \
             annotations on argument {parameter_name}"
        ),
    ))
}

fn collation_conflict(
    incoming: &Collation,
    accumulated: &Collation,
    argument: &Collation,
    argument_name: Option<&str>,
    index: usize,
    sql_name: &str,
    span: Span,
) -> Error {
    Error::type_mismatch(
        Some(span),
        format!(
            "Collation conflict: \"{}\" vs. \"{}\". Collation on argument {} ({}) in function \
             {sql_name} is not compatible with other arguments",
            scalar_collation_name(incoming),
            scalar_collation_name(accumulated),
            argument_name.map_or_else(|| (index + 1).to_string(), str::to_string),
            collation_debug(argument),
        ),
    )
}

pub(in crate::analyzer) fn array_element_collation(collation: Collation) -> Collation {
    match collation {
        Collation::Children(children) => {
            children.first().cloned().unwrap_or(Collation::Unspecified)
        }
        Collation::Unspecified => Collation::Unspecified,
        Collation::Named(_) | Collation::UndCi => {
            unreachable!("a scalar annotation cannot describe an ARRAY")
        }
    }
}

fn propagation_argument(propagation: CollationPropagation, index: usize, len: usize) -> bool {
    match propagation {
        CollationPropagation::EveryArgument => true,
        CollationPropagation::NoArgument => false,
        CollationPropagation::FirstArgument => index == 0,
        CollationPropagation::CaseResults => !index.is_multiple_of(2) || index + 1 == len,
        CollationPropagation::CaseWithValueResults => {
            (index >= 2 && index.is_multiple_of(2)) || index + 1 == len
        }
    }
}

fn operation_argument(
    collation_use: CollationUse,
    index: usize,
    len: usize,
    distinct: bool,
) -> bool {
    if distinct {
        return true;
    }
    match collation_use {
        CollationUse::Operates => true,
        CollationUse::OperatesOnCaseComparands => {
            index == 0 || (!index.is_multiple_of(2) && index + 1 < len)
        }
        CollationUse::Propagates | CollationUse::Rejects => false,
    }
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
    sql_name: impl Fn() -> String,
    span: Span,
    distinct: bool,
    matched: Option<&Matched>,
) -> Result<r::OperationCollation> {
    let collation_use = function.definition().collation;
    let propagates = type_supports_collation(ret);
    let operates = matches!(
        collation_use,
        CollationUse::Operates | CollationUse::OperatesOnCaseComparands
    ) || distinct;
    if !propagates && !operates && collation_use != CollationUse::Rejects {
        return Ok(r::OperationCollation::new());
    }
    if collation_use == CollationUse::Rejects {
        for (index, arg) in args.iter().enumerate() {
            let annotation = arg.value_collation();
            if annotation.is_specified() {
                return Err(Error::type_mismatch(
                    Some(span),
                    format!(
                        "Collation is not allowed on argument {} ({}). Use COLLATE(arg, '') to \
                         remove collation",
                        index + 1,
                        collation_debug(&annotation),
                    ),
                ));
            }
        }
    }

    let conflict = |incoming: &Collation, accumulated: &Collation, at: usize, of: &Collation| {
        collation_conflict(
            incoming,
            accumulated,
            of,
            matched.and_then(|m| m.param(at)?.argument_name()),
            at,
            &sql_name(),
            span,
        )
    };
    let mut result = Collation::Unspecified;
    let mut operation = Collation::Unspecified;
    for (index, arg) in args.iter().enumerate() {
        let annotation = if function
            .definition()
            .array_element_arguments
            .contains(&index)
        {
            array_element_collation(arg.value_collation())
        } else {
            arg.value_collation()
        };
        if propagation_argument(
            function.definition().collation_propagation,
            index,
            args.len(),
        ) && propagates
            && let Err((incoming, accumulated)) = merge_collation(&mut result, &annotation)
        {
            return Err(conflict(&incoming, &accumulated, index, &annotation));
        }
        if operation_argument(collation_use, index, args.len(), distinct)
            && annotation.is_specified()
            && let Err((incoming, accumulated)) = merge_collation(&mut operation, &annotation)
        {
            return Err(conflict(&incoming, &accumulated, index, &annotation));
        }
    }
    if function.definition().wraps_array_result && result.is_specified() {
        result = Collation::Children(vec![result].into());
    }
    debug_assert!(result.is_compatible_with(ret));
    let resolved = if operation.is_specified() {
        r::OperationCollation::one(operation)
    } else {
        r::OperationCollation::new()
    };
    Ok(resolved.with_result(result))
}

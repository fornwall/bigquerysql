use std::sync::Arc;

use crate::analyzer::types::{
    Arg, Operand, Untyped, add_cast_or_convert_literal, coerces_by_value, coerces_implicitly,
    coercion_cost, folded_cast_value, implicitly_coerces_to, is_literal, is_untyped_argument,
    is_untyped_empty_array, unify_args,
};
use crate::analyzer::value::FoldEnv;
use crate::error::{Error, Result, Span};
use crate::resolved as r;
use crate::types::{GraphElementKind, StructField, Type};

use super::argument_set::{distinct, type_set};
use super::argument_type::{ArgumentKind, BuiltinArgumentType, Templated};
use super::message::argument_user_facing_name;
use super::named::undeclared_name;
use super::signature::{ArgumentLayout, CallInput, Explain, Param, Signature, concat_coerces_from};
use crate::function::{ArgumentCardinality, BuiltinFunction};

const NULL_LITERAL_COERCION_COST: u32 = 1;

/// Why `arg` does not fit `param`.
fn mismatch(param: &Param, arg: &r::Expr, index: usize, input: CallInput<'_>) -> String {
    let kind = param.ty.kind();
    let expected = match kind {
        ArgumentKind::Concrete(ty) => ty.short_type_name(),
        _ => param.ty.user_facing_name(),
    };
    let found = argument_user_facing_name(arg);
    let untyped = is_untyped_argument(arg) || is_untyped_empty_array(arg);
    let text = match kind {
        ArgumentKind::StructAny if is_untyped_argument(arg) => {
            return "Unable to determine type for untyped null for argument kind <struct>".into();
        }
        ArgumentKind::StructAny if untyped => {
            return "Unexpected untyped empty array for argument type <struct>".into();
        }
        _ if holds_misplaced_measure(param, arg) => {
            let category = match kind {
                ArgumentKind::Templated(kind) if !kind.is_array() => "ANY",
                _ => &expected,
            };
            format!(
                "expected {expected}, found {found}: which is not allowed for {category} arguments"
            )
        }
        ArgumentKind::Concrete(_) => super::message::unable_to_coerce(&found, &expected),
        ArgumentKind::StructAny => format!("expected STRUCT but found {found}"),
        ArgumentKind::Templated(Templated::RangeAny1) => {
            format!("expected range type but found {found}")
        }
        ArgumentKind::Templated(kind) if kind.is_array() => {
            format!("expected array type but found {found}")
        }
        ArgumentKind::Templated(Templated::MeasureAny1) if untyped => {
            format!("Measure cannot be inferred from untyped argument: {found}")
        }
        _ => format!("expected {expected}, found {found}"),
    };
    super::named::at_argument(input.name(index).map(|name| name.name), index, &text)
}

/// Whether `arg` holds a `MEASURE`, which only a measure parameter takes.
fn holds_misplaced_measure(param: &Param, arg: &r::Expr) -> bool {
    !arg.ty().is_simple_type()
        && param.ty != BuiltinArgumentType::MeasureAny1
        && arg.ty().contains_measure()
}

/// What a signature's implicit coercions cost: the matching signature that costs least is
/// called, comparing the fields in order.
#[derive(PartialEq, Eq, PartialOrd, Ord, Default)]
struct MatchCost {
    non_literals_coerced: u32,
    non_literals_distance: u32,
    literals_coerced: u32,
    literals_distance: u32,
}

impl MatchCost {
    fn charge(&mut self, literal: bool, distance: u32) {
        let (coerced, total_distance) = if literal {
            (&mut self.literals_coerced, &mut self.literals_distance)
        } else {
            (
                &mut self.non_literals_coerced,
                &mut self.non_literals_distance,
            )
        };
        *coerced += 1;
        *total_distance += distance;
    }
}

pub(super) struct Matched {
    layout: ArgumentLayout,
    templated: TemplatedTypes,
    cost: MatchCost,
}

/// The type an argument has where nothing decides it: `INT64` for an untyped `NULL` and
/// `ARRAY<INT64>` for an untyped `[]`.
pub(super) fn input_argument_type(arg: &r::Expr) -> &Type {
    if is_untyped_argument(arg) {
        &Type::Int64
    } else if is_untyped_empty_array(arg) {
        BuiltinArgumentType::ArrayInt64.concrete()
    } else {
        arg.ty()
    }
}

/// Finds the signature of `b` that takes `args` at the least cost, the first of equals; the
/// error gives each signature's reason for not matching.
pub(super) fn find_signature(
    b: BuiltinFunction,
    args: &[r::Expr],
    input: CallInput<'_>,
) -> std::result::Result<Matched, Vec<String>> {
    let mut best: Option<Matched> = None;
    for signature in b.signatures() {
        if let Ok(candidate) = try_signature(b, signature, args, Explain::No, input)
            && best.as_ref().is_none_or(|best| candidate.cost < best.cost)
        {
            let exact = candidate.cost == MatchCost::default();
            best = Some(candidate);
            if exact {
                break;
            }
        }
    }
    let Some(mut best) = best else {
        let reason = |signature| try_signature(b, signature, args, Explain::Yes, input).err();
        return Err(b.signatures().iter().filter_map(reason).collect());
    };
    best.layout.add_defaults();
    Ok(best)
}

/// Matches `args` against one signature; the error is why it does not match, empty when not
/// explaining.
fn try_signature(
    b: BuiltinFunction,
    signature: &'static Signature,
    args: &[r::Expr],
    explain: Explain,
    input: CallInput<'_>,
) -> std::result::Result<Matched, String> {
    if let Some(name) = undeclared_name(signature.params, input.names) {
        return Err(explain.say(|| super::does_not_exist_in_signature(name)));
    }
    let layout = signature.lay_out(args.len(), explain, input)?;
    let mut cost = MatchCost::default();
    for (index, param, arg) in layout.arguments(args) {
        if !fits(b, param, arg, &mut cost) {
            return Err(explain.say(|| mismatch(param, arg, index, input)));
        }
    }
    let templated = TemplatedTypes::infer(&layout, args, explain)?;
    for (kind, arg) in templated_arguments(&layout, args) {
        let actual = input_argument_type(arg);
        let target = templated
            .get(kind)
            .expect("a templated parameter with an argument is inferred");
        if actual.equals(target) {
            continue;
        }
        if is_untyped_argument(arg) || is_untyped_empty_array(arg) {
            cost.charge(true, NULL_LITERAL_COERCION_COST);
        } else {
            cost.charge(is_literal(arg), coercion_cost(actual, target));
        }
    }
    if let Some(constraint) = signature.constraint {
        constraint.check(&layout, args, explain)?;
    }
    Ok(Matched {
        layout,
        templated,
        cost,
    })
}

/// Whether `param` alone takes `arg`, charging the coercion a concrete type takes. How a
/// templated argument coerces waits for the type the arguments together infer.
fn fits(b: BuiltinFunction, param: &Param, arg: &r::Expr, cost: &mut MatchCost) -> bool {
    if holds_misplaced_measure(param, arg) {
        return false;
    }
    let actual = arg.ty();
    let untyped = is_untyped_argument(arg);
    let expected = match param.ty.kind() {
        ArgumentKind::Concrete(expected) => expected,
        ArgumentKind::Arbitrary => return true,
        ArgumentKind::StructAny => return !untyped && matches!(actual, Type::Struct(_)),
        ArgumentKind::GraphPath => return matches!(actual, Type::GraphPath(_)),
        ArgumentKind::Lambda(_) => return false,
        ArgumentKind::Templated(kind) => {
            let is_element = |kind: Option<GraphElementKind>| {
                matches!(actual, Type::GraphElement(element)
                    if kind.is_none_or(|kind| element.element_kind() == kind))
            };
            return match kind {
                Templated::GraphElement => is_element(None),
                Templated::GraphNode => is_element(Some(GraphElementKind::Node)),
                Templated::GraphEdge => is_element(Some(GraphElementKind::Edge)),
                Templated::MeasureAny1 => matches!(actual, Type::Measure(_)),
                Templated::RangeAny1 => {
                    untyped || is_untyped_empty_array(arg) || matches!(actual, Type::Range(_))
                }
                _ => !kind.is_array() || untyped || matches!(actual, Type::Array(_)),
            };
        }
        ArgumentKind::TopStruct(_) | ArgumentKind::ComputedResult | ArgumentKind::GraphResult => {
            unreachable!("a computed result type is never a parameter")
        }
    };
    if untyped || is_untyped_empty_array(arg) {
        if input_argument_type(arg) != expected {
            cost.charge(true, NULL_LITERAL_COERCION_COST);
        }
        return true;
    }
    let coercible = b.definition().coercible;
    let equal = actual.equals(expected)
        || match (actual, expected) {
            (Type::Struct(_), Type::Struct(_)) => {
                actual.equivalent(expected) || coercible && implicitly_coerces_to(arg, expected)
            }
            (Type::Array(_), Type::Array(_)) => actual.equivalent(expected),
            _ => false,
        };
    if equal {
        return true;
    }
    if !coercible {
        return false;
    }
    let literal = if coerces_implicitly(actual, expected) {
        is_literal(arg)
    } else if coerces_by_value(Operand::of(arg), expected) {
        true
    } else if param.concat_coercible && concat_coerces_from(actual) {
        is_literal(arg)
    } else {
        return false;
    };
    cost.charge(literal, coercion_cost(actual, expected));
    true
}

/// The arguments given to templated parameters.
fn templated_arguments<'a>(
    layout: &'a ArgumentLayout,
    args: &'a [r::Expr],
) -> impl Iterator<Item = (Templated, &'a r::Expr)> + Clone {
    let templated = layout.signature.is_templated();
    (templated.then(|| layout.arguments(args)).into_iter())
        .flatten()
        .filter_map(|(_, param, arg)| match param.ty.kind() {
            ArgumentKind::Templated(kind) => Some((kind, arg)),
            _ => None,
        })
}

/// What `arg`, given to a `param` parameter, says about `kind`.
fn evidence(param: Templated, arg: &r::Expr, kind: Templated) -> Option<Arg<'_>> {
    if param == kind {
        return Some(Arg::of(arg));
    }
    if param.element() != Some(kind) {
        return None;
    }
    if is_untyped_argument(arg) || is_untyped_empty_array(arg) {
        return param.is_array().then_some(Arg::Untyped(Untyped::Null));
    }
    let element = match arg.ty() {
        Type::Array(element) | Type::Range(element) => element,
        Type::Measure(measure) => measure.result_type(),
        _ => unreachable!("the argument matched an array, range or measure parameter"),
    };
    Some(Arg::Typed(Operand::element_of(element, arg)))
}

/// The type `args` infer for `kind`; `None` when there are none.
fn unify<'a>(
    kind: Templated,
    args: impl Iterator<Item = Arg<'a>> + Clone,
    explain: Explain,
) -> std::result::Result<Option<Type>, String> {
    let typed = args.clone().filter(|arg| matches!(arg, Arg::Typed(_)));
    let mut types = typed
        .clone()
        .filter_map(Arg::typed)
        .map(|o| o.ty)
        .peekable();
    let unified = if types.peek().is_none() {
        if args.clone().next().is_none() {
            return Ok(None);
        }
        unify_args(args)
    } else if types.all(Type::is_simple_type) {
        unify_args(typed.clone())
    } else {
        unify_args(distinct(typed.clone()).into_iter())
    };
    unified.map(Some).ok_or_else(|| {
        explain.say(|| {
            let kind = kind.kind_string();
            format!(
                "Unable to find common supertype for templated argument {kind}\n  \
                 Input types for {kind}: {}",
                type_set(distinct(typed))
            )
        })
    })
}

/// The types a signature's templated kinds stand for in one call; a kind no argument decides
/// stands for `INT64`, or for nothing when it is a measure or a graph type.
///
/// Most signatures name one kind or none, so only the others allocate.
#[derive(Default)]
struct TemplatedTypes {
    first: Option<(Templated, Type)>,
    rest: Vec<(Templated, Type)>,
}

impl TemplatedTypes {
    fn get(&self, kind: Templated) -> Option<&Type> {
        let mut inferred = self.first.iter().chain(&self.rest);
        inferred.find(|(of, _)| *of == kind).map(|(_, ty)| ty)
    }

    fn insert(&mut self, kind: Templated, ty: Option<Type>) {
        let ty = ty.map(|ty| (kind, ty));
        if self.first.is_none() {
            self.first = ty;
        } else {
            self.rest.extend(ty);
        }
    }

    fn infer(
        layout: &ArgumentLayout,
        args: &[r::Expr],
        explain: Explain,
    ) -> std::result::Result<Self, String> {
        let signature = layout.signature;
        let mut types = TemplatedTypes::default();
        if !signature.is_templated() {
            return Ok(types);
        }
        let args = templated_arguments(layout, args);
        let ret = match signature.ret.kind() {
            ArgumentKind::Templated(kind) => Some(kind),
            _ => None,
        };
        let named = || {
            Templated::ALL
                .into_iter()
                .filter(|kind| signature.names(*kind))
        };
        for kind in named() {
            let ty = if kind.is_array() {
                let arrays = args.clone().filter(|(param, _)| *param == kind);
                types.infer_array(kind, arrays.map(|(_, arg)| arg), ret == Some(kind), explain)?
            } else if kind == Templated::RangeAny1 {
                if args
                    .clone()
                    .any(|(param, arg)| param == kind && is_untyped_empty_array(arg))
                {
                    types.check_range_of_empty_array(explain)?;
                }
                None
            } else {
                let evidence = args
                    .clone()
                    .filter_map(|(param, arg)| evidence(param, arg, kind));
                unify(kind, evidence, explain)?
            };
            types.insert(kind, ty);
        }
        if let Some(ret) = ret
            && types.get(ret.element().unwrap_or(ret)).is_none()
        {
            return Err(explain.say(|| {
                format!(
                    "Unable to determine type for function return type of kind {}",
                    signature.ret.user_facing_name()
                )
            }));
        }
        for kind in named() {
            if types.get(kind).is_none() {
                let element = || {
                    let element = kind.element().and_then(|element| types.get(element));
                    Arc::new(element.cloned().unwrap_or(Type::Int64))
                };
                let ty = match kind {
                    Templated::Any1 | Templated::Any2 | Templated::Any3 | Templated::Any4 => {
                        Some(Type::Int64)
                    }
                    Templated::ArrayAny1
                    | Templated::ArrayAny2
                    | Templated::ArrayAny3
                    | Templated::ArrayAny4 => Some(Type::Array(element())),
                    Templated::RangeAny1 => Some(Type::Range(element())),
                    Templated::MeasureAny1
                    | Templated::GraphElement
                    | Templated::GraphNode
                    | Templated::GraphEdge => None,
                };
                types.insert(kind, ty);
            }
        }
        Ok(types)
    }

    /// Checks that the other arguments decide a range type an untyped `[]` can stand for.
    fn check_range_of_empty_array(&self, explain: Explain) -> std::result::Result<(), String> {
        match self.get(Templated::Any1) {
            Some(Type::Date | Type::Datetime | Type::Timestamp) => Ok(()),
            Some(element) => Err(explain.say(|| {
                let element = element.short_type_name();
                format!("Unsupported type: RANGE<{element}> is not supported")
            })),
            None => Err(explain
                .say(|| "Unexpected untyped empty array for argument type <range<T>>".to_owned())),
        }
    }

    /// The array of the element type inferred for `kind`, which `arrays` must coerce to.
    fn infer_array<'a>(
        &self,
        kind: Templated,
        arrays: impl Iterator<Item = &'a r::Expr> + Clone,
        returned: bool,
        explain: Explain,
    ) -> std::result::Result<Option<Type>, String> {
        let element = kind.element().and_then(|element| self.get(element));
        let Some(element) = element.filter(|_| returned || arrays.clone().next().is_some()) else {
            return Ok(None);
        };
        if matches!(element, Type::Array(_)) {
            return Err(explain.say(|| {
                format!(
                    "{} is inferred to be array of array, which is not supported",
                    kind.kind_string()
                )
            }));
        }
        let inferred = Type::Array(Arc::new(element.clone()));
        let mut typed = arrays.filter(|arg| matches!(Arg::of(arg), Arg::Typed(_)));
        if let Some(array) = typed.find(|array| !array.ty().equivalent(&inferred)) {
            return Err(explain.say(|| {
                format!(
                    "Unable to coerce type {} to inferred array type {} for argument {}",
                    array.ty().short_type_name(),
                    inferred.short_type_name(),
                    kind.kind_string()
                )
            }));
        }
        Ok(Some(inferred))
    }
}

impl Matched {
    /// The position, in the SQL, of the argument the parameter in place `i` takes.
    pub(super) fn input_index(&self, i: usize) -> Option<usize> {
        self.layout.argument(i)
    }

    pub(super) fn param(&self, i: usize) -> Option<&'static Param> {
        self.layout.param(i)
    }

    /// The type `param` takes, where its declaration or the arguments decide one.
    fn parameter_type(&self, param: &Param) -> Option<&Type> {
        match param.ty.kind() {
            ArgumentKind::Concrete(ty) => Some(ty),
            ArgumentKind::Templated(kind) => self.templated.get(kind),
            _ => None,
        }
    }

    fn concrete_signature(&self, coerced: &[r::Expr]) -> r::CallSignature {
        let signature = self.layout.signature;
        if signature.params.iter().all(|param| {
            param.cardinality == ArgumentCardinality::Required && param.argument_name().is_none()
        }) {
            return r::CallSignature::each_argument_required();
        }
        let mut out = Vec::with_capacity(signature.params.len());
        for (index, param) in signature.params.iter().enumerate() {
            let named = |argument: r::SignatureArgument| argument.named(param.argument_name());
            let (occurrences, first) = match param.cardinality {
                ArgumentCardinality::Required => (1, Some(index)),
                ArgumentCardinality::Repeated => {
                    let repetitions = self.layout.repetitions;
                    (repetitions, (repetitions > 0).then_some(index))
                }
                ArgumentCardinality::Optional => {
                    let first = self.layout.first_place(index);
                    (usize::from(first.is_some()), first)
                }
            };
            if let (ArgumentCardinality::Repeated, ArgumentKind::Arbitrary, Some(first)) =
                (param.cardinality, param.ty.kind(), first)
            {
                out.extend((0..occurrences).map(|occurrence| {
                    let arg = &coerced[first + occurrence * signature.repeated()];
                    named(r::SignatureArgument::repeated(arg.ty().clone(), 1))
                }));
                continue;
            }
            let ty = match first.and_then(|first| coerced.get(first)) {
                Some(arg) => Some(arg.ty()),
                None => self.parameter_type(param),
            };
            out.push(named(match ty {
                Some(ty) => r::SignatureArgument::typed(ty.clone(), param.cardinality, occurrences),
                None => r::SignatureArgument::any_type(param.cardinality),
            }));
        }
        r::CallSignature::of(out, coerced)
    }
}

pub(super) fn apply(
    matched: &Matched,
    args: Vec<r::Expr>,
    arg_span: &dyn Fn(usize) -> Option<Span>,
    env: FoldEnv<'_>,
) -> Result<(Vec<r::Expr>, r::CallSignature)> {
    let coerced: Vec<r::Expr> = matched
        .layout
        .bind(args)
        .into_iter()
        .enumerate()
        .map(|(i, arg)| {
            let param = matched
                .param(i)
                .expect("the matched signature has one parameter per argument");
            let Some(target) = matched.parameter_type(param) else {
                return Ok(arg);
            };
            let untyped = is_untyped_argument(&arg) || is_untyped_empty_array(&arg);
            let at = matched.input_index(i).and_then(arg_span);
            if matches!(param.ty, BuiltinArgumentType::RangeAny1)
                && !untyped
                && !arg.ty().equals(target)
            {
                return Err(Error::type_mismatch(
                    at,
                    crate::analyzer::types::expected_type_found(
                        &target.short_type_name(),
                        &arg.ty().short_type_name(),
                    ),
                ));
            }
            if param.concat_coercible && !arg.ty().equals(target) && !untyped {
                coerce_argument(arg, target, env)
            } else {
                add_cast_or_convert_literal(arg, target, env, at)
            }
        })
        .collect::<Result<_>>()?;
    let signature = matched.concrete_signature(&coerced);
    Ok((coerced, signature))
}

pub(super) fn result_type(
    builtin: BuiltinFunction,
    matched: &Matched,
    coerced: &[r::Expr],
    span: Span,
) -> Result<Type> {
    Ok(match matched.layout.signature.ret.kind() {
        ArgumentKind::Concrete(ty) => ty.clone(),
        ArgumentKind::Templated(kind) => matched
            .templated
            .get(kind)
            .expect("inference decides the result type")
            .clone(),
        ArgumentKind::TopStruct(field) => {
            let [value, second, ..] = coerced else {
                unreachable!("a top-struct signature leads with the value and its count or weight");
            };
            Type::Array(Arc::new(Type::Struct(
                vec![
                    StructField::named(field.value_name(), value.ty().clone()),
                    StructField::named(field.name(), field.second_type(second.ty())),
                ]
                .into(),
            )))
        }
        ArgumentKind::Lambda(_) => {
            unreachable!("no builtin returns a lambda")
        }
        ArgumentKind::ComputedResult => {
            let names = (0..coerced.len())
                .map(|i| matched.param(i).and_then(|param| param.argument_name()))
                .collect::<Vec<_>>();
            super::bigquery_builtins::result(builtin, coerced, &names, span)?
        }
        ArgumentKind::GraphResult => crate::analyzer::graph::result_type(builtin, coerced),
        ArgumentKind::StructAny => unreachable!("a struct argument slot cannot be a return type"),
        ArgumentKind::GraphPath => {
            // BigQuery resolves a path concatenation, rejecting some by the paths' element
            // properties, and then rejects every one as not yet implemented.
            return Err(Error::unsupported(
                "graph path concatenation (`||` on GRAPH_PATH arguments)",
            ));
        }
        ArgumentKind::Arbitrary => {
            return Err(Error::unsupported(
                "a function with an ARBITRARY result type",
            ));
        }
    })
}

fn coerce_argument(arg: r::Expr, target: &Type, env: FoldEnv<'_>) -> Result<r::Expr> {
    let unsupported = || {
        Error::unsupported(format!(
            "coercing a {} argument to {target} (the CONCAT mixed-type conversion is not ported \
             for this pair)",
            arg.ty()
        ))
    };
    let r::Expr::Literal {
        has_explicit_type, ..
    } = &arg
    else {
        return Ok(r::Expr::cast(arg, target.clone()));
    };
    Ok(r::Expr::Literal {
        value: folded_cast_value(&arg, target, env, unsupported)?,
        ty: target.clone(),
        has_explicit_type: *has_explicit_type,
        float_literal_id: r::FloatLiteralId::default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn match_cost_charges_literal_and_non_literal_coercions_separately() {
        let mut cost = MatchCost::default();
        cost.charge(true, 2);
        cost.charge(true, 3);
        cost.charge(false, 5);

        assert_eq!(cost.literals_coerced, 2);
        assert_eq!(cost.literals_distance, 5);
        assert_eq!(cost.non_literals_coerced, 1);
        assert_eq!(cost.non_literals_distance, 5);
    }

    #[test]
    fn templated_graph_supertypes_keep_every_element_table() {
        use crate::types::{GraphElementType, GraphPathType, GraphPropertyType};

        let graph = |table: &str, property: &str, path| {
            let element = |kind| {
                Arc::new(GraphElementType::new_with_element_tables(
                    ["g"],
                    kind,
                    [table],
                    vec![GraphPropertyType::new(property, Type::Int64)],
                ))
            };
            let node = element(GraphElementKind::Node);
            if path {
                Type::GraphPath(GraphPathType::new(node, element(GraphElementKind::Edge)).into())
            } else {
                Type::GraphElement(node)
            }
        };
        let wrappers: [fn(Type) -> Type; 3] = [
            |ty| ty,
            |ty| Type::Array(ty.into()),
            |ty| Type::Struct(vec![StructField::named("item", ty)].into()),
        ];
        for path in [false, true] {
            for (index, wrap) in wrappers.into_iter().enumerate() {
                for seeds in [0, 5].into_iter().take(if index == 0 { 2 } else { 1 }) {
                    let args: Vec<r::Expr> = (0..seeds)
                        .map(|seed| graph("Seed", &format!("p{seed}"), path))
                        .chain(["Person", "Account"].map(|table| graph(table, "id", path)))
                        .map(|ty| r::Expr::ColumnRef {
                            column: r::ResolvedColumn::new(1, "t", "c", wrap(ty)),
                            is_correlated: false,
                        })
                        .collect();
                    let inferred = unify(Templated::Any1, args.iter().map(Arg::of), Explain::Yes)
                        .unwrap_or_else(|why| panic!("{why}"))
                        .expect("the arguments have a type");
                    let inner = match &inferred {
                        Type::Array(element) => element.as_ref(),
                        Type::Struct(fields) => &fields[0].ty,
                        other => other,
                    };
                    let tables = match inner {
                        Type::GraphElement(element) => element.element_table_names(),
                        Type::GraphPath(path) => {
                            assert_eq!(
                                path.node_type().element_table_names(),
                                path.edge_type().element_table_names(),
                            );
                            path.node_type().element_table_names()
                        }
                        other => panic!("unexpected inferred type {other:?}"),
                    };
                    let expected: &[&str] = match seeds {
                        0 => &["Account", "Person"],
                        _ => &["Account", "Person", "Seed"],
                    };
                    assert_eq!(tables, expected);
                }
            }
        }
    }
}

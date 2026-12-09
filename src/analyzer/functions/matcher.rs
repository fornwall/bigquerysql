use std::sync::Arc;

use crate::analyzer::types::{
    Operand, add_cast_or_convert_literal, array_coerces_implicitly, coerces_by_value,
    coerces_implicitly, coercion_cost, folded_cast_value, implicitly_coerces_to,
    is_float_literal_coercion, is_literal, is_literal_only_coercion, is_narrowing_literal_coercion,
    is_untyped_argument, is_untyped_empty_array, unify_arguments,
};
use crate::analyzer::value::FoldEnv;
use crate::error::{Error, Result, Span};
use crate::resolved as r;
use crate::types::{GraphElementKind, Type};

use super::argument_set::{KindTypeSet, SetKind};
use super::message::{Member, argument_user_facing_name, member_type_set};
use super::signature::{
    Arity, CallInput, ExpandedSlots, Explain, Param, Signature, concat_coerces_from,
};
use super::slot::{Lambda, SlotKind, Templated, array_int64};
use crate::function::BuiltinFunction;

const NULL_LITERAL_COERCION_COST: u32 = 1;

#[derive(Default)]
struct TemplatedArguments<'a>([Option<KindTypeSet<'a>>; Templated::COUNT]);

impl<'a> TemplatedArguments<'a> {
    fn entry(&mut self, kind: Templated) -> &mut KindTypeSet<'a> {
        self.0[kind.index()].get_or_insert_with(KindTypeSet::default)
    }

    fn get(&self, kind: Templated) -> Option<&KindTypeSet<'a>> {
        self.0[kind.index()].as_ref()
    }
}

enum ArgMismatch {
    UnableToCoerce { from: Type, to: Type },
    ExpectedArray { found: Type },
    ExpectedRange { found: Type },
    ExpectedStruct { found: Type },
    ExpectedGraph { expected: String, found: String },
    ExpectedLambda { lambda: Lambda, found: String },
}

impl ArgMismatch {
    fn at(&self, index: usize, input: CallInput<'_>) -> String {
        let short = |ty: &Type| ty.short_type_name();
        let text = match self {
            ArgMismatch::UnableToCoerce { from, to } => {
                super::message::unable_to_coerce(&short(from), &short(to))
            }
            ArgMismatch::ExpectedArray { found } => {
                format!("expected array type but found {}", short(found))
            }
            ArgMismatch::ExpectedStruct { found } => {
                format!("expected STRUCT but found {}", short(found))
            }
            ArgMismatch::ExpectedGraph { expected, found } => {
                format!("expected {expected}, found {found}")
            }
            ArgMismatch::ExpectedRange { found } => {
                format!("expected range type but found {}", short(found))
            }
            ArgMismatch::ExpectedLambda { lambda, found } => {
                format!("expected {}, found {found}", lambda.user_facing_name())
            }
        };
        super::named::at_argument(
            input.named().and_then(|named| named.slot_name(index)),
            index,
            &text,
        )
    }
}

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
    pub(super) signature: &'static Signature,
    slots: ExpandedSlots,
    argument_order: Option<Vec<usize>>,
    argument_defaults: Vec<r::Expr>,
    input_count: usize,
    pub(super) templated: ResolvedTemplated,
}

struct Candidate {
    templated: ResolvedTemplated,
    cost: MatchCost,
}

pub(super) fn input_argument_type(arg: &r::Expr) -> Type {
    if is_untyped_argument(arg) {
        Type::Int64
    } else if is_untyped_empty_array(arg) {
        array_int64()
    } else {
        arg.ty().clone()
    }
}

pub(super) fn find_signature(
    b: BuiltinFunction,
    args: &[r::Expr],
    input: CallInput<'_>,
) -> Result<std::result::Result<Matched, Vec<String>>> {
    let Some(best) = best_signature(b, args, input, Explain::No, &mut Vec::new())? else {
        let mut reasons: Vec<String> = Vec::with_capacity(b.signatures().len());
        let second = best_signature(b, args, input, Explain::Yes, &mut reasons)?;
        debug_assert!(
            second.is_none(),
            "the explaining pass rejects exactly what the quiet pass did"
        );
        return Ok(Err(reasons));
    };
    Ok(Ok(best))
}

fn best_signature(
    b: BuiltinFunction,
    args: &[r::Expr],
    input: CallInput<'_>,
    explain: Explain,
    reasons: &mut Vec<String>,
) -> Result<Option<Matched>> {
    let mut best: Option<(&'static Signature, ExpandedSlots, Candidate)> = None;
    for signature in b.signatures() {
        let reason = match try_signature(b, signature, args, explain, input)? {
            Ok((slots, matched)) => {
                if best
                    .as_ref()
                    .is_none_or(|(_, _, best)| matched.cost < best.cost)
                {
                    best = Some((signature, slots, matched));
                }
                String::new()
            }
            Err(reason) => reason,
        };
        if explain == Explain::Yes {
            reasons.push(reason);
        }
    }
    Ok(best.map(|(signature, mut slots, matched)| {
        let mut argument_defaults = Vec::new();
        for (index, param) in signature.params.iter().enumerate() {
            if let Some(default) = param.default
                && slots.first_argument(index).is_none()
            {
                slots.append_optional(index);
                argument_defaults.push(default.expr());
            }
        }
        let argument_order = slots.canonicalize();
        Matched {
            signature,
            slots,
            argument_order,
            argument_defaults,
            input_count: args.len(),
            templated: matched.templated,
        }
    }))
}

/// Matches `args` against one signature; the error is why it does not match, empty for a
/// disabled signature or when not explaining.
fn try_signature(
    b: BuiltinFunction,
    signature: &'static Signature,
    args: &[r::Expr],
    explain: Explain,
    input: CallInput<'_>,
) -> Result<std::result::Result<(ExpandedSlots, Candidate), String>> {
    if signature.disabled() {
        return Ok(Err(String::new()));
    }
    if let Some(absent) = input
        .named()
        .and_then(|named| named.absent_from(signature.params))
    {
        return Ok(Err(super::does_not_exist_in_signature(absent)));
    }
    let slots = match signature.expand(args.len(), explain, input) {
        Ok(slots) => slots,
        Err(reason) => return Ok(Err(reason)),
    };
    if input
        .named()
        .is_none_or(|named| !named.is_bound() && !named.any_written_by_name())
        && let Err(reason) = slots.validate_positional(signature, explain)
    {
        return Ok(Err(reason));
    }
    Ok(match_one(b, signature, &slots, args, explain, input)?.map(|matched| (slots, matched)))
}

fn match_one(
    b: BuiltinFunction,
    signature: &'static Signature,
    slots: &ExpandedSlots,
    args: &[r::Expr],
    explain: Explain,
    input: CallInput<'_>,
) -> Result<std::result::Result<Candidate, String>> {
    let mut cost = MatchCost::default();
    let mut templated = TemplatedArguments::default();
    for (i, arg) in args.iter().enumerate() {
        let slot = slots
            .get(signature, i)
            .expect("the expanded signature has one parameter per argument");
        if arg.ty().contains_measure()
            && !matches!(
                slot.slot.kind(),
                SlotKind::Templated(Templated::MeasureAny1)
            )
        {
            return Ok(Err(explain.say(|| {
                let expected = slot.slot.user_facing_name();
                let category = match slot.slot.kind() {
                    SlotKind::Templated(kind) if kind.array_element().is_none() => "ANY".to_string(),
                    _ => expected.clone(),
                };
                super::named::at_argument(input.named().and_then(|named| named.slot_name(i)), i,
                    &format!("expected {expected}, found {}: which is not allowed for {category} arguments", arg.ty().short_type_name()))
            })));
        }
        let param = match slot.slot.kind() {
            SlotKind::TopStruct(_) | SlotKind::ProductResult | SlotKind::GraphResult => {
                unreachable!("a computed result type is never a parameter")
            }
            SlotKind::Arbitrary => continue,
            SlotKind::StructAny => {
                if is_untyped_argument(arg) {
                    return Ok(Err(explain.say(|| {
                        "Unable to determine type for untyped null for argument kind <struct>"
                            .to_string()
                    })));
                }
                if !matches!(arg.ty(), Type::Struct(_)) {
                    return Ok(Err(explain.say(|| {
                        ArgMismatch::ExpectedStruct {
                            found: arg.ty().clone(),
                        }
                        .at(i, input)
                    })));
                }
                continue;
            }
            SlotKind::GraphPath => {
                if !matches!(arg.ty(), Type::GraphPath(_)) {
                    return Ok(Err(explain.say(|| {
                        ArgMismatch::ExpectedGraph {
                            expected: slot.slot.user_facing_name(),
                            found: argument_user_facing_name(arg),
                        }
                        .at(i, input)
                    })));
                }
                continue;
            }
            SlotKind::Templated(
                kind @ (Templated::GraphElement | Templated::GraphNode | Templated::GraphEdge),
            ) => {
                let fits = match arg.ty() {
                    Type::GraphElement(element) => match kind {
                        Templated::GraphNode => element.element_kind() == GraphElementKind::Node,
                        Templated::GraphEdge => element.element_kind() == GraphElementKind::Edge,
                        _ => true,
                    },
                    _ => false,
                };
                if !fits {
                    return Ok(Err(explain.say(|| {
                        ArgMismatch::ExpectedGraph {
                            expected: slot.slot.user_facing_name(),
                            found: argument_user_facing_name(arg),
                        }
                        .at(i, input)
                    })));
                }
                templated.entry(kind).insert_typed(Member::Written(arg));
                continue;
            }
            SlotKind::Lambda(lambda) => {
                return Ok(Err(explain.say(|| {
                    ArgMismatch::ExpectedLambda {
                        lambda,
                        found: argument_user_facing_name(arg),
                    }
                    .at(i, input)
                })));
            }
            SlotKind::Templated(Templated::MeasureAny1) => {
                let Type::Measure(measure) = arg.ty() else {
                    return Ok(Err(explain.say(|| {
                        let found = argument_user_facing_name(arg);
                        let reason = if is_untyped_argument(arg) || is_untyped_empty_array(arg) {
                            format!("Measure cannot be inferred from untyped argument: {found}")
                        } else {
                            format!("expected MEASURE<T1>, found {found}")
                        };
                        super::named::at_argument(
                            input.named().and_then(|named| named.slot_name(i)),
                            i,
                            &reason,
                        )
                    })));
                };
                templated
                    .entry(Templated::MeasureAny1)
                    .insert_typed(Member::Written(arg));
                templated
                    .entry(Templated::Any1)
                    .insert_typed(Member::Element {
                        ty: measure.result_type().clone(),
                        literal: false,
                        parameter: false,
                    });
                continue;
            }
            SlotKind::Templated(Templated::RangeAny1) => {
                if is_untyped_empty_array(arg) {
                    return Ok(Err(explain.say(|| {
                        format!(
                            "Unexpected untyped empty array for argument type {}",
                            Templated::RangeAny1.kind_string()
                        )
                    })));
                }
                if is_untyped_argument(arg) {
                    templated.entry(Templated::RangeAny1);
                    continue;
                }
                let Type::Range(element) = arg.ty() else {
                    return Ok(Err(explain.say(|| {
                        ArgMismatch::ExpectedRange {
                            found: arg.ty().clone(),
                        }
                        .at(i, input)
                    })));
                };
                let element = element.as_ref().clone();
                templated
                    .entry(Templated::RangeAny1)
                    .insert_typed(Member::Written(arg));
                templated
                    .entry(Templated::Any1)
                    .insert_typed(Member::Element {
                        ty: element,
                        literal: is_literal(arg),
                        parameter: matches!(arg, r::Expr::Parameter { .. }),
                    });
                continue;
            }
            SlotKind::Templated(kind) => {
                if is_untyped_argument(arg) || is_untyped_empty_array(arg) {
                    let set = templated.entry(kind);
                    if is_untyped_empty_array(arg) {
                        set.set_to_untyped_empty_array();
                    }
                    if let Some(element) = kind.array_element() {
                        templated.entry(element);
                    }
                    continue;
                }
                let Type::Array(element) = arg.ty() else {
                    if kind.array_element().is_some() {
                        return Ok(Err(explain.say(|| {
                            ArgMismatch::ExpectedArray {
                                found: arg.ty().clone(),
                            }
                            .at(i, input)
                        })));
                    }
                    templated.entry(kind).insert_typed(Member::Written(arg));
                    continue;
                };
                let element = element.as_ref().clone();
                templated.entry(kind).insert_typed(Member::Written(arg));
                if let Some(element_kind) = kind.array_element() {
                    templated.entry(element_kind).insert_typed(Member::Element {
                        ty: element,
                        literal: is_literal(arg),
                        parameter: matches!(arg, r::Expr::Parameter { .. }),
                    });
                }
                continue;
            }
            SlotKind::Concrete(param) => param,
        };
        if is_untyped_argument(arg) {
            if param != Type::Int64 {
                cost.charge(true, NULL_LITERAL_COERCION_COST);
            }
            continue;
        }
        if is_untyped_empty_array(arg) {
            if param != array_int64() {
                cost.charge(true, NULL_LITERAL_COERCION_COST);
            }
            continue;
        }
        let actual = arg.ty();
        let coercible = b.arguments_are_coercible();
        if actual.equals(&param)
            || (matches!((actual, &param), (Type::Struct(_), Type::Struct(_)))
                && (actual.equivalent(&param)
                    || (coercible && implicitly_coerces_to(arg, &param)?)))
            || (matches!((actual, &param), (Type::Array(_), Type::Array(_)))
                && array_coerces_implicitly(actual, &param))
        {
            continue;
        }
        if !coercible || !coerces_implicitly(actual, &param) {
            if coercible
                && ((coerces_by_value(arg) && is_literal_only_coercion(actual, &param))
                    || (is_literal(arg)
                        && (is_float_literal_coercion(actual, &param)
                            || is_narrowing_literal_coercion(actual, &param))))
            {
                cost.charge(true, coercion_cost(actual, &param));
                continue;
            }
            if !coercible || !slot.concat_coercible || !concat_coerces_from(actual) {
                return Ok(Err(explain.say(|| {
                    ArgMismatch::UnableToCoerce {
                        from: actual.clone(),
                        to: param,
                    }
                    .at(i, input)
                })));
            }
        }
        cost.charge(is_literal(arg), coercion_cost(actual, &param));
    }

    if let SlotKind::Templated(kind) = signature.ret.kind()
        && let Some(element) = kind.array_element()
        && templated.get(element).is_some()
    {
        templated.entry(kind);
    }

    let resolved = match resolve_templated_arguments(&templated, explain) {
        Ok(resolved) => resolved,
        Err(reason) => return Ok(Err(reason)),
    };

    if let SlotKind::Templated(kind) = signature.ret.kind()
        && templated
            .get(kind.array_element().unwrap_or(match kind {
                Templated::RangeAny1 | Templated::MeasureAny1 => Templated::Any1,
                _ => kind,
            }))
            .is_none()
    {
        return Ok(Err(explain.say(|| {
            format!(
                "Unable to determine type for function return type of kind {}",
                signature.ret.user_facing_name()
            )
        })));
    }

    for (i, arg) in args.iter().enumerate() {
        let slot = slots
            .get(signature, i)
            .expect("the expanded signature has one parameter per argument");
        let SlotKind::Templated(kind) = slot.slot.kind() else {
            continue;
        };
        let target = resolved.concrete(kind);
        let untyped = is_untyped_argument(arg) || is_untyped_empty_array(arg);
        let actual = input_argument_type(arg);
        if actual.equals(&target) {
            continue;
        }
        if untyped {
            cost.charge(true, NULL_LITERAL_COERCION_COST);
        } else {
            cost.charge(is_literal(arg), coercion_cost(&actual, &target));
        }
    }

    if let Some(reason) = signature.constraint.and_then(|c| c.check(args, explain)) {
        return Ok(Err(reason));
    }
    Ok(Ok(Candidate {
        templated: resolved,
        cost,
    }))
}

#[derive(Clone)]
pub(super) struct ResolvedTemplated {
    /// The types `ANY TYPE` 1 to 4 bind.
    any: [Type; 4],
    measure_any1: Option<Type>,
    /// The common supertypes of the graph element, node and edge arguments; `None` for a
    /// kind no argument matched.
    graph_element: Option<Type>,
    graph_node: Option<Type>,
    graph_edge: Option<Type>,
}

impl ResolvedTemplated {
    /// The type `kind` binds; `None` for a measure or graph kind no argument matched.
    fn bound(&self, kind: Templated) -> Option<Type> {
        Some(match kind {
            Templated::Any1 | Templated::Any2 | Templated::Any3 | Templated::Any4 => {
                self.any[kind as usize].clone()
            }
            Templated::ArrayAny1
            | Templated::ArrayAny2
            | Templated::ArrayAny3
            | Templated::ArrayAny4 => Type::Array(Arc::new(
                self.bound(kind.array_element().expect("an array kind has an element"))?,
            )),
            Templated::RangeAny1 => Type::Range(Arc::new(self.any[0].clone())),
            Templated::MeasureAny1 => return self.measure_any1.clone(),
            Templated::GraphElement => return self.graph_element.clone(),
            Templated::GraphNode => return self.graph_node.clone(),
            Templated::GraphEdge => return self.graph_edge.clone(),
        })
    }

    fn concrete(&self, kind: Templated) -> Type {
        self.bound(kind)
            .expect("a measure or graph kind is bound by the argument it matched")
    }
}

fn unify_templated(
    templated: &TemplatedArguments<'_>,
    kind: Templated,
    explain: Explain,
) -> std::result::Result<Type, String> {
    let set = templated.get(kind);
    Ok(match set.map_or_default(|s| s.kind) {
        SetKind::UntypedNull => Type::Int64,
        SetKind::UntypedEmptyArray => array_int64(),
        SetKind::Typed => {
            let members = &set.expect("a TYPED set exists").typed;
            let operands: Vec<Operand<'_>> = members.iter().filter_map(Member::operand).collect();
            let Some(ty) = unify_arguments(&operands) else {
                return Err(explain.say(|| {
                    let kind = kind.kind_string();
                    format!(
                        "Unable to find common supertype for templated argument {kind}\n  \
                         Input types for {kind}: {}",
                        member_type_set(members)
                    )
                }));
            };
            ty
        }
    })
}

pub(in crate::analyzer) fn unify_any1_arguments(
    args: &[&r::Expr],
) -> std::result::Result<Type, String> {
    let mut templated = TemplatedArguments::default();
    for arg in args {
        let set = templated.entry(Templated::Any1);
        if is_untyped_empty_array(arg) {
            set.set_to_untyped_empty_array();
        } else if !is_untyped_argument(arg) {
            set.insert_typed(Member::Written(arg));
        }
    }
    unify_templated(&templated, Templated::Any1, Explain::Yes)
}

fn resolve_templated_arguments(
    templated: &TemplatedArguments<'_>,
    explain: Explain,
) -> std::result::Result<ResolvedTemplated, String> {
    let any = [
        unify_templated(templated, Templated::Any1, explain)?,
        unify_templated(templated, Templated::Any2, explain)?,
        unify_templated(templated, Templated::Any3, explain)?,
        unify_templated(templated, Templated::Any4, explain)?,
    ];
    let bind = |kind| match templated.get(kind) {
        Some(_) => unify_templated(templated, kind, explain).map(Some),
        None => Ok(None),
    };
    let resolved = ResolvedTemplated {
        any,
        measure_any1: bind(Templated::MeasureAny1)?,
        graph_element: bind(Templated::GraphElement)?,
        graph_node: bind(Templated::GraphNode)?,
        graph_edge: bind(Templated::GraphEdge)?,
    };
    for kind in [
        Templated::ArrayAny1,
        Templated::ArrayAny2,
        Templated::ArrayAny3,
        Templated::ArrayAny4,
    ] {
        let Some(set) = templated.get(kind) else {
            continue;
        };
        if matches!(
            resolved.concrete(kind.array_element().expect("an array kind has an element")),
            Type::Array(_)
        ) {
            return Err(explain.say(|| {
                let kind = kind.kind_string();
                format!("{kind} is inferred to be array of array, which is not supported")
            }));
        }
        let inferred = resolved.concrete(kind);
        if set.kind == SetKind::Typed {
            for member in &set.typed {
                let Some(ty) = member.ty() else { continue };
                if !array_coerces_implicitly(ty, &inferred) {
                    return Err(explain.say(|| {
                        let kind = kind.kind_string();
                        format!(
                            "Unable to coerce type {} to inferred array type {} for argument \
                             {kind}",
                            member.user_facing_name(),
                            inferred.short_type_name()
                        )
                    }));
                }
            }
        }
    }
    Ok(resolved)
}

impl Matched {
    pub(super) fn input_index(&self, index: usize) -> Option<usize> {
        let source = self
            .argument_order
            .as_ref()
            .map_or(index, |order| order[index]);
        (source < self.input_count).then_some(source)
    }

    pub(super) fn constraint(&self, i: usize) -> Option<&'static super::constraint::ArgConstraint> {
        self.slots
            .get(self.signature, i)
            .and_then(|param| param.constraint)
    }

    pub(super) fn argument_name(&self, i: usize) -> Option<&'static str> {
        self.slots
            .get(self.signature, i)
            .and_then(Param::argument_name)
    }

    fn declared_type(&self, param: &Param) -> Result<Option<Type>> {
        match param.slot.kind() {
            SlotKind::Concrete(ty) => Ok(Some(ty)),
            SlotKind::Templated(kind) => Ok(self.templated.bound(kind)),
            SlotKind::TopStruct(_) | SlotKind::ProductResult | SlotKind::GraphResult => {
                unreachable!("a computed result type is never a parameter")
            }
            SlotKind::Lambda(_) => {
                unreachable!("a lambda argument is rejected before any signature is matched")
            }
            SlotKind::Arbitrary | SlotKind::StructAny | SlotKind::GraphPath => Ok(None),
        }
    }

    pub(super) fn concrete_signature(&self, coerced: &[r::Expr]) -> Result<r::CallSignature> {
        if self
            .signature
            .params
            .iter()
            .all(|p| !p.is_optional() && !p.is_repeated() && p.argument_name().is_none())
        {
            return Ok(r::CallSignature::each_argument_required());
        }
        let Arity {
            required,
            repeated: repeated_params,
            optional: _,
        } = self.signature.arity();
        let repetitions = self.slots.repetitions();
        let mut required_seen = 0;
        let mut repeated_seen = 0;
        let mut out = Vec::with_capacity(self.signature.params.len());
        for (param_index, param) in self.signature.params.iter().enumerate() {
            let (occurrences, first_arg) = if param.is_repeated() {
                let at = required + repeated_seen;
                repeated_seen += 1;
                (repetitions, (repetitions > 0).then_some(at))
            } else if param.is_optional() {
                let at = self.slots.first_argument(param_index);
                (usize::from(at.is_some()), at)
            } else {
                let at = required_seen;
                required_seen += 1;
                (1, Some(at))
            };
            let cardinality = param.cardinality;
            if param.is_repeated()
                && matches!(param.slot.kind(), SlotKind::Arbitrary)
                && occurrences > 0
            {
                let at = first_arg.expect("a repetition that occurred has an argument");
                for occurrence in 0..occurrences {
                    let arg = &coerced[at + occurrence * repeated_params];
                    out.push(
                        r::SignatureArgument::repeated(arg.ty().clone(), 1)
                            .named(param.argument_name()),
                    );
                }
                continue;
            }
            let ty = match first_arg.and_then(|at| coerced.get(at)) {
                Some(arg) => Some(arg.ty().clone()),
                None => self.declared_type(param)?,
            };
            out.push(match ty {
                Some(ty) => r::SignatureArgument::typed(ty, cardinality, occurrences)
                    .named(param.argument_name()),
                None => r::SignatureArgument::any_type(cardinality).named(param.argument_name()),
            });
        }
        Ok(r::CallSignature::of(out, coerced))
    }
}

pub(super) fn apply(
    matched: &Matched,
    mut args: Vec<r::Expr>,
    arg_span: &dyn Fn(usize) -> Option<Span>,
    env: FoldEnv<'_>,
) -> Result<(Vec<r::Expr>, r::CallSignature)> {
    args.extend(matched.argument_defaults.iter().cloned());
    let args = match &matched.argument_order {
        Some(order) => super::named::apply(order, args, Vec::new()),
        None => args,
    };
    let coerced: Vec<r::Expr> = args
        .into_iter()
        .enumerate()
        .map(|(i, arg)| {
            let param = matched
                .slots
                .get(matched.signature, i)
                .expect("the matched signature has one parameter per argument");
            let Some(target) = matched.declared_type(&param)? else {
                return Ok(arg);
            };
            let untyped = is_untyped_argument(&arg) || is_untyped_empty_array(&arg);
            let at = matched.input_index(i).and_then(arg_span);
            if matches!(param.slot.kind(), SlotKind::Templated(Templated::RangeAny1))
                && !untyped
                && !arg.ty().equals(&target)
            {
                return Err(Error::type_mismatch(
                    at,
                    crate::analyzer::types::expected_type_found(
                        &target.short_type_name(),
                        &arg.ty().short_type_name(),
                    ),
                ));
            }
            if param.concat_coercible && !arg.ty().equals(&target) && !untyped {
                coerce_argument(arg, &target, env)
            } else {
                add_cast_or_convert_literal(arg, &target, env, at)
            }
        })
        .collect::<Result<_>>()?;
    let signature = matched.concrete_signature(&coerced)?;
    Ok((coerced, signature))
}

pub(super) fn result_type(
    builtin: BuiltinFunction,
    matched: &Matched,
    coerced: &[r::Expr],
    span: Span,
) -> Result<Type> {
    Ok(match matched.signature.ret.kind() {
        SlotKind::Concrete(ty) => ty,
        SlotKind::Templated(kind) => matched.templated.concrete(kind),
        SlotKind::TopStruct(field) => {
            let [value, second, ..] = coerced else {
                unreachable!("a top-struct signature leads with the value and its count or weight");
            };
            Type::Array(Arc::new(Type::Struct(
                vec![
                    crate::types::StructField::named(field.value_name(), value.ty().clone()),
                    crate::types::StructField::named(field.name(), field.second_type(second.ty())),
                ]
                .into(),
            )))
        }
        SlotKind::Lambda(_) => {
            unreachable!("no builtin returns a lambda")
        }
        SlotKind::ProductResult => {
            let names = (0..coerced.len())
                .map(|i| {
                    matched
                        .slots
                        .get(matched.signature, i)
                        .and_then(Param::argument_name)
                })
                .collect::<Vec<_>>();
            super::product_builtins::result(builtin, coerced, &names, span)?
        }
        SlotKind::GraphResult => crate::analyzer::graph::result_type(builtin, coerced),
        SlotKind::StructAny => unreachable!("a struct argument slot cannot be a return type"),
        SlotKind::GraphPath => {
            // BigQuery resolves a path concatenation, rejecting some by the paths' element
            // properties, and then rejects every one as not yet implemented.
            return Err(Error::unsupported(
                "graph path concatenation (`||` on GRAPH_PATH arguments)",
            ));
        }
        SlotKind::Arbitrary => {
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

    fn element(ty: Type, parameter: bool) -> Member<'static> {
        Member::Element {
            ty,
            literal: false,
            parameter,
        }
    }

    #[test]
    fn array_template_groups_infer_independent_element_types() {
        let mut arguments = TemplatedArguments::default();
        let groups = [
            (Templated::ArrayAny1, Type::Int64),
            (Templated::ArrayAny2, Type::String),
            (Templated::ArrayAny3, Type::Bool),
            (Templated::ArrayAny4, Type::Bytes),
        ];
        for (array, ty) in &groups {
            arguments
                .entry(array.array_element().unwrap())
                .insert_typed(element(ty.clone(), false));
            arguments
                .entry(*array)
                .insert_typed(element(Type::Array(Arc::new(ty.clone())), false));
        }
        let inferred = resolve_templated_arguments(&arguments, Explain::Yes)
            .unwrap_or_else(|why| panic!("{why}"));
        for (array, ty) in groups {
            assert_eq!(inferred.concrete(array), Type::Array(Arc::new(ty)));
        }
    }

    #[test]
    fn templated_graph_supertypes_preserve_provenance_before_and_after_indexing() {
        use crate::types::{
            GraphElementKind, GraphElementType, GraphPathType, GraphPropertyType, StructField,
        };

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
        let mut observed = Vec::new();
        let mut expected = Vec::new();
        for path in [false, true] {
            for (index, wrap) in wrappers.into_iter().enumerate() {
                for prefix in [0, 5].into_iter().take(if index == 0 { 2 } else { 1 }) {
                    let mut arguments = TemplatedArguments::default();
                    let set = arguments.entry(Templated::Any1);
                    for index in 0..prefix {
                        set.insert_typed(element(
                            wrap(graph("Seed", &format!("p{index}"), path)),
                            false,
                        ));
                    }
                    for table in ["Person", "Account"] {
                        set.insert_typed(element(wrap(graph(table, "id", path)), false));
                    }
                    let inferred = resolve_templated_arguments(&arguments, Explain::Yes)
                        .unwrap_or_else(|why| panic!("{why}"))
                        .concrete(Templated::Any1);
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
                    observed.push(tables.to_vec());
                    expected.push(if prefix == 0 {
                        vec!["Account", "Person"]
                    } else {
                        vec!["Account", "Person", "Seed"]
                    });
                }
            }
        }
        assert_eq!(observed, expected);
    }
}

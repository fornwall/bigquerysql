use crate::ascii::EqIgnoreCase as _;
use std::borrow::Cow;

use super::signature::BuiltinArgumentNameKind;
use crate::analyzer::expr::WrittenArguments;
use crate::analyzer::expr::special_args::ArgumentSpans;
use crate::analyzer::value::FoldEnv;
use crate::ascii;
use crate::ast;
use crate::catalog::TableValuedFunctionArgument;
use crate::error::{Error, Result, Span};
use crate::function::{ArgumentCardinality, BuiltinFunction};
use crate::resolved as r;

use super::signature::{CallInput, DefaultArgument, Param, Signature};

#[derive(Clone, Copy)]
pub(in crate::analyzer) struct WrittenName<'a> {
    pub(in crate::analyzer) name: &'a str,
    pub(in crate::analyzer) span: Span,
}

pub(in crate::analyzer) struct NamedCall<'a> {
    bound: bool,
    slots: Vec<Option<WrittenName<'a>>>,
    written_slots: Vec<usize>,
}

impl<'a> NamedCall<'a> {
    pub(in crate::analyzer) fn as_written(written: &[Option<WrittenName<'a>>]) -> NamedCall<'a> {
        NamedCall {
            bound: false,
            slots: written.to_vec(),
            written_slots: (0..written.len()).collect(),
        }
    }

    pub(super) fn slot_name(&self, slot: usize) -> Option<&'a str> {
        self.slots.get(slot)?.map(|entry| entry.name)
    }

    pub(super) fn is_bound(&self) -> bool {
        self.bound
    }

    pub(super) fn slot_span(&self, slot: usize) -> Option<Span> {
        self.slots.get(slot)?.map(|entry| entry.span)
    }

    pub(super) fn any_written_by_name(&self) -> bool {
        self.slots.iter().any(Option::is_some)
    }

    pub(super) fn written_order(&self) -> impl Iterator<Item = (Option<&'a str>, usize)> + '_ {
        self.written_slots
            .iter()
            .map(|&slot| (self.slot_name(slot), slot))
    }

    pub(super) fn absent_from(&self, params: &[Param]) -> Option<&'a str> {
        undeclared_name(params, self.written_order().filter_map(|(name, _)| name))
    }
}

fn binding_signatures(builtin: BuiltinFunction) -> impl Iterator<Item = &'static Signature> {
    builtin
        .signatures()
        .iter()
        .filter(|signature| !signature.disabled())
        .chain(builtin.report_signatures())
}

fn declared_layout(builtin: BuiltinFunction) -> Option<&'static Signature> {
    let mut signatures = binding_signatures(builtin);
    let first = signatures.next()?;
    if !first
        .params
        .iter()
        .any(|param| param.named_argument_name().is_some())
    {
        return None;
    }
    if !signatures.all(|signature| {
        signature.params.len() == first.params.len()
            && signature
                .params
                .iter()
                .zip(first.params)
                .all(|(a, b)| a.name == b.name && a.cardinality == b.cardinality)
    }) {
        return None;
    }
    assert!(
        first
            .params
            .iter()
            .filter(|param| param.cardinality == ArgumentCardinality::Repeated)
            .all(|param| param.named_argument_name().is_none()),
        "`{}` declares a shared argument layout, whose repeated slots must remain positional",
        builtin.name(),
    );
    Some(first)
}

fn layout(builtin: BuiltinFunction, arguments: usize) -> Option<Cow<'static, [Param]>> {
    let signature = declared_layout(builtin)?;
    let params = signature.params;
    let arity = signature.arity();
    if arity.repeated == 0 {
        return Some(Cow::Borrowed(params));
    }
    let repeated_end = arity.required + arity.repeated;
    let mut expanded: Vec<Param> = params[..arity.required].to_vec();
    for _ in 0..arity.repetitions(arguments) {
        expanded.extend_from_slice(&params[arity.required..repeated_end]);
    }
    expanded.extend_from_slice(&params[repeated_end..]);
    Some(Cow::Owned(expanded))
}

pub(in crate::analyzer) fn declares_argument_names(builtin: BuiltinFunction) -> bool {
    declared_layout(builtin).is_some()
}

enum Source {
    Written(usize),
    Default(DefaultArgument),
}

pub(in crate::analyzer) enum Binding<'a> {
    AsWritten(NamedCall<'a>),
    Bound {
        order: Vec<usize>,
        fills: Vec<(usize, r::Expr)>,
        named: NamedCall<'a>,
    },
    NoMatch(NamedCall<'a>, String),
    MissingRepeated(String),
}

pub(in crate::analyzer) fn bind<'a>(
    builtin: BuiltinFunction,
    written: &[Option<WrittenName<'a>>],
) -> Result<Option<Binding<'a>>> {
    let Some(params) = layout(builtin, written.len()) else {
        if binding_signatures(builtin).any(|signature| {
            undeclared_name(
                signature.params,
                written.iter().flatten().map(|entry| entry.name),
            )
            .is_none()
                && arity_admits(signature.params, written)
        }) && let Some(misplaced) = misplaced_argument(written)
        {
            return Err(misplaced.rejection(&full_name(builtin)));
        }
        return Ok(None);
    };
    bind_to(builtin, &params, written).map(Some)
}

fn bind_to<'a>(
    builtin: BuiltinFunction,
    params: &[Param],
    written: &[Option<WrittenName<'a>>],
) -> Result<Binding<'a>> {
    if undeclared_name(params, written.iter().flatten().map(|entry| entry.name)).is_some()
        || !arity_admits(params, written)
    {
        return Ok(Binding::AsWritten(NamedCall::as_written(written)));
    }
    if let Some(misplaced) = misplaced_argument(written) {
        return Err(misplaced.rejection(&full_name(builtin)));
    }
    let first_named = written.iter().position(Option::is_some);
    let mut sources: Vec<Source> = Vec::with_capacity(params.len());
    let mut positional = 0usize;
    for (slot, param) in params.iter().enumerate() {
        let declared = param.named_argument_name();
        let by_name = declared.and_then(|declared| {
            written
                .iter()
                .position(|entry| entry.is_some_and(|e| e.name.eq_ignore_case(declared)))
        });
        if first_named.is_none_or(|first| positional < first)
            && (positional < written.len() || declared.is_none())
        {
            if let Some(declared) = declared {
                if by_name.is_some() {
                    return Ok(Binding::NoMatch(
                        NamedCall::as_written(written),
                        duplicates_positional_argument(declared, positional),
                    ));
                }
                if matches!(param.name, BuiltinArgumentNameKind::NamedOnly(_)) {
                    return Ok(Binding::NoMatch(
                        NamedCall::as_written(written),
                        requires_argument_name(declared, positional),
                    ));
                }
            }
            if positional < written.len() {
                sources.push(Source::Written(positional));
                positional += 1;
            } else if let Some(default) = param.default {
                sources.push(Source::Default(default));
            }
            continue;
        }
        let Some(index) = by_name else {
            if param.cardinality == ArgumentCardinality::Repeated {
                return Ok(Binding::MissingRepeated(format!(
                    "Call to function {} is missing repeated arguments.",
                    full_name(builtin)
                )));
            }
            if param.cardinality == ArgumentCardinality::Required {
                return Ok(Binding::NoMatch(
                    NamedCall::as_written(written),
                    required_argument_is_not_provided(declared, slot),
                ));
            }
            if let Some(default) = param.default {
                sources.push(Source::Default(default));
            }
            continue;
        };
        sources.push(Source::Written(index));
    }
    Ok(reorder(builtin, written, sources))
}

fn reorder<'a>(
    builtin: BuiltinFunction,
    written: &[Option<WrittenName<'a>>],
    sources: Vec<Source>,
) -> Binding<'a> {
    let mut order = Vec::with_capacity(sources.len());
    let mut fills = Vec::new();
    let mut slots = Vec::with_capacity(sources.len());
    let mut written_slots = vec![usize::MAX; written.len()];
    for (slot, source) in sources.into_iter().enumerate() {
        match source {
            Source::Written(index) => {
                order.push(index);
                written_slots[index] = slot;
                slots.push(written[index]);
            }
            Source::Default(default) => {
                fills.push((slot, default.expr()));
                slots.push(None);
            }
        }
    }
    assert!(
        written_slots.iter().all(|slot| *slot != usize::MAX),
        "`{}`'s binder dropped a written argument",
        builtin.name(),
    );
    Binding::Bound {
        order,
        fills,
        named: NamedCall {
            bound: true,
            slots,
            written_slots,
        },
    }
}

fn undeclared_name<'a>(
    params: &[Param],
    mut names: impl Iterator<Item = &'a str>,
) -> Option<&'a str> {
    names.find(|name| {
        !params.iter().any(|param| {
            param
                .named_argument_name()
                .is_some_and(|declared| declared.eq_ignore_case(name))
        })
    })
}

fn arity_admits(params: &[Param], written: &[Option<WrittenName<'_>>]) -> bool {
    let required = params
        .iter()
        .filter(|param| param.cardinality == ArgumentCardinality::Required)
        .count();
    (required..=params.len()).contains(&written.len())
}

pub(in crate::analyzer) enum Misplaced<'a> {
    RepeatedName(WrittenName<'a>),
    PositionalAfterNamed { last_named: WrittenName<'a> },
}

impl Misplaced<'_> {
    pub(in crate::analyzer) fn rejection(&self, function_name: &str) -> Error {
        match self {
            Misplaced::RepeatedName(entry) => Error::invalid_clause_argument(
                Some(entry.span),
                format!(
                    "Duplicate named argument {} found in call to function {function_name}",
                    entry.name,
                ),
            ),
            Misplaced::PositionalAfterNamed { last_named } => Error::invalid_clause_argument(
                Some(last_named.span),
                format!(
                    "Call to function {function_name} must not specify positional arguments after \
                     named arguments; named arguments must be specified last in the argument list",
                ),
            ),
        }
    }
}

pub(in crate::analyzer) fn misplaced_argument<'a>(
    written: &[Option<WrittenName<'a>>],
) -> Option<Misplaced<'a>> {
    let mut seen = ascii::NameSet::default();
    let mut last_named = None;
    let mut positional_after_named = false;
    for &entry in written {
        match entry {
            Some(entry) => {
                if !seen.insert(entry.name) {
                    return Some(Misplaced::RepeatedName(entry));
                }
                last_named = Some(entry);
            }
            None => positional_after_named |= last_named.is_some(),
        }
    }
    last_named
        .filter(|_| positional_after_named)
        .map(|last_named| Misplaced::PositionalAfterNamed { last_named })
}

pub(in crate::analyzer) fn duplicate_or_trailing_positional(
    function_name: &str,
    written: &[Option<WrittenName<'_>>],
) -> Option<Error> {
    misplaced_argument(written).map(|misplaced| misplaced.rejection(function_name))
}

pub(in crate::analyzer) fn not_found_in_signature(
    function_name: &str,
    entry: WrittenName<'_>,
) -> Error {
    Error::invalid_clause_argument(
        Some(entry.span),
        format!(
            "Named argument {} not found in signature for call to function {function_name}",
            entry.name
        ),
    )
}

pub(in crate::analyzer) fn does_not_exist_in_signature(name: &str) -> String {
    format!("Named argument `{name}` does not exist in signature")
}

pub(in crate::analyzer) fn at_argument(
    declared: Option<&str>,
    slot: usize,
    reason: &str,
) -> String {
    match declared {
        Some(name) => format!("Named argument `{name}`: {reason}"),
        None => format!("Argument {}: {reason}", slot + 1),
    }
}

pub(in crate::analyzer) fn requires_argument_name(name: &str, slot: usize) -> String {
    format!(
        "Positional argument at {} is invalid because argument `{name}` can only be referred to by name",
        slot + 1
    )
}

pub(in crate::analyzer) fn required_argument_is_not_provided(
    declared: Option<&str>,
    slot: usize,
) -> String {
    match declared {
        Some(name) => format!("Required named argument `{name}` is not provided"),
        None => format!(
            "Required positional argument number {} is not provided",
            slot + 1
        ),
    }
}

pub(in crate::analyzer) fn duplicates_positional_argument(declared: &str, slot: usize) -> String {
    format!(
        "Named argument `{declared}` duplicates positional argument {}, which also provides \
         `{declared}`",
        slot + 1
    )
}

fn full_name(builtin: BuiltinFunction) -> String {
    let namespace = match builtin.sql().name.and_then(|name| name.split_once(':')) {
        Some((namespace, _)) if namespace.eq_ignore_case("bigquerygooglesql") => {
            "BigQueryGoogleSQL"
        }
        _ => "GoogleSQL",
    };
    format!("{namespace}:{}", ascii::lower(builtin.name()).as_str())
}

/// A builtin call's resolved arguments, bound to the signature's parameter order.
pub(in crate::analyzer) struct BoundCall<'a> {
    pub(in crate::analyzer) args: Vec<r::Expr>,
    pub(in crate::analyzer) spans: ArgumentSpans<'a>,
    pub(in crate::analyzer) named: Option<NamedCall<'a>>,
}

impl<'a> BoundCall<'a> {
    pub(in crate::analyzer) fn bind(
        self,
        binding: Option<Binding<'a>>,
        builtin: BuiltinFunction,
        written_name: &str,
        written: WrittenArguments<'_>,
        call_span: Span,
        input: CallInput<'_>,
    ) -> Result<Self> {
        let named = match binding {
            None => None,
            Some(Binding::AsWritten(named)) => Some(named),
            Some(Binding::Bound {
                order,
                fills,
                named,
            }) => {
                return Ok(BoundCall {
                    spans: ArgumentSpans::Slots(bound_argument_spans(&order, &fills, |index| {
                        written.get(index).map(ast::Expr::span)
                    })),
                    args: apply(&order, self.args, fills),
                    named: Some(named),
                });
            }
            Some(Binding::NoMatch(named, reason)) => {
                let reasons = vec![reason; builtin.signatures().len()];
                return Err(super::message::no_matching_signature(
                    builtin,
                    written_name,
                    &self.args,
                    &reasons,
                    call_span,
                    input.with_named(&named),
                ));
            }
            Some(Binding::MissingRepeated(message)) => {
                return Err(Error::invalid_clause_argument(Some(call_span), message));
            }
        };
        Ok(BoundCall { named, ..self })
    }

    /// Hands `finish` the call to `function` these arguments make.
    pub(in crate::analyzer) fn resolve<T>(
        self,
        function: BuiltinFunction,
        written_name: &str,
        span: Span,
        env: FoldEnv<'_>,
        input: CallInput<'_>,
        finish: impl FnOnce(super::Call<'_>) -> Result<T>,
    ) -> Result<T> {
        let BoundCall { args, spans, named } = self;
        finish(super::Call {
            function,
            written_name,
            args,
            arg_span: &|index| spans.at(index),
            span,
            env,
            input: input.with_named_opt(&named),
        })
    }
}

fn bound_argument_spans(
    order: &[usize],
    fills: &[(usize, r::Expr)],
    written: impl Fn(usize) -> Option<Span>,
) -> Vec<Option<Span>> {
    let mut slots = vec![None; order.len() + fills.len()];
    let mut supplied = order.iter();
    for (slot, span) in slots.iter_mut().enumerate() {
        if !fills.iter().any(|(filled, _)| *filled == slot) {
            *span = supplied.next().and_then(|index| written(*index));
        }
    }
    slots
}

pub(super) fn apply(
    order: &[usize],
    written: Vec<r::Expr>,
    fills: Vec<(usize, r::Expr)>,
) -> Vec<r::Expr> {
    if fills.is_empty() && order.iter().copied().eq(0..written.len()) {
        return written;
    }
    let mut taken: Vec<Option<r::Expr>> = written.into_iter().map(Some).collect();
    let mut reordered = order.iter().map(|index| {
        taken[*index]
            .take()
            .expect("the binder maps each written argument to exactly one slot")
    });
    let mut out = Vec::with_capacity(order.len() + fills.len());
    for (slot, fill) in fills {
        out.extend(reordered.by_ref().take(slot - out.len()));
        out.push(fill);
    }
    out.extend(reordered);
    out
}

pub(in crate::analyzer) fn named_argument_value(expr: &ast::Expr) -> &ast::Expr {
    match expr.unparenthesized() {
        ast::Expr::NamedArgument { value, .. } => value,
        _ => expr,
    }
}

pub(in crate::analyzer) fn written_argument_name(
    argument: &ast::TvfArgument,
) -> Option<WrittenName<'_>> {
    let ast::TvfArgumentValue::Expr(expr) = &argument.value else {
        return None;
    };
    match expr.unparenthesized() {
        ast::Expr::NamedArgument { name, .. } => Some(WrittenName {
            name: name.as_str(),
            span: name.span,
        }),
        _ => None,
    }
}

pub(in crate::analyzer) fn bind_to_slot_names(
    written: &[Option<WrittenName<'_>>],
    slot_names: &[Option<&str>],
) -> std::result::Result<Vec<usize>, String> {
    let Some(first_named) = written.iter().position(Option::is_some) else {
        return Ok((0..written.len()).collect());
    };
    let mut written_at = vec![usize::MAX; slot_names.len()];
    for (at, entry) in written.iter().enumerate() {
        let Some(entry) = entry else {
            written_at[at] = at;
            continue;
        };
        let slot = slot_of_declared_name(slot_names, entry.name)
            .expect("the caller rejects a name no slot declares before binding");
        if slot < first_named {
            return Err(duplicates_positional_argument(entry.name, slot));
        }
        written_at[slot] = at;
    }
    if let Some(slot) = written_at.iter().position(|at| *at == usize::MAX) {
        return Err(required_argument_is_not_provided(slot_names[slot], slot));
    }
    Ok(written_at)
}

pub(in crate::analyzer) fn slot_of_declared_name(
    slot_names: &[Option<&str>],
    written: &str,
) -> Option<usize> {
    slot_names
        .iter()
        .position(|declared| declared.is_some_and(|declared| declared.eq_ignore_case(written)))
}

pub(in crate::analyzer) fn declared_tvf_slot(
    arguments: &[TableValuedFunctionArgument],
    written: &str,
) -> Option<usize> {
    arguments.iter().position(|argument| {
        argument
            .name
            .as_deref()
            .is_some_and(|declared| declared.eq_ignore_case(written))
    })
}

pub(in crate::analyzer) fn tvf_argument_slots(
    arguments: &[TableValuedFunctionArgument],
    written: &[Option<WrittenName<'_>>],
    implicit_index: Option<usize>,
) -> Vec<usize> {
    let mut positional = (0..).filter(|slot| Some(*slot) != implicit_index);
    written
        .iter()
        .map(|entry| {
            let position = positional
                .next()
                .expect("the positional slots are unbounded");
            entry
                .and_then(|entry| declared_tvf_slot(arguments, entry.name))
                .unwrap_or(position)
        })
        .collect()
}

pub(in crate::analyzer) fn bind_tvf_arguments(
    arguments: &[TableValuedFunctionArgument],
    written: &[Option<WrittenName<'_>>],
    implicit_index: Option<usize>,
) -> std::result::Result<Vec<usize>, String> {
    if let Some(entry) = written
        .iter()
        .flatten()
        .find(|entry| declared_tvf_slot(arguments, entry.name).is_none())
    {
        return Err(does_not_exist_in_signature(entry.name));
    }
    let slots = tvf_argument_slots(arguments, written, implicit_index);
    let mut filled = vec![false; arguments.len()];
    if let Some(index) = implicit_index {
        filled[index] = true;
    }
    let mut mode = None;
    for (entry, &slot) in written.iter().zip(&slots) {
        let argument = &arguments[slot];
        match entry {
            Some(entry) => {
                if filled[slot] {
                    return Err(duplicates_positional_argument(
                        argument.name.as_deref().expect("a named slot has a name"),
                        slot,
                    ));
                }
                if argument.positional_only {
                    mode.get_or_insert_with(|| does_not_exist_in_signature(entry.name));
                }
            }
            None if argument.named_only => {
                mode.get_or_insert_with(|| {
                    requires_argument_name(
                        argument
                            .name
                            .as_deref()
                            .expect("a named-only slot has a name"),
                        slot,
                    )
                });
            }
            None => {}
        }
        filled[slot] = true;
    }
    if let Some(reason) = mode {
        return Err(reason);
    }
    if let Some(slot) =
        (0..arguments.len()).find(|slot| !filled[*slot] && !arguments[*slot].optional)
    {
        return Err(required_argument_is_not_provided(
            arguments[slot].name.as_deref(),
            slot,
        ));
    }
    Ok(slots)
}

#[cfg(test)]
mod tests {
    use super::{BuiltinFunction, DefaultArgument, apply, declared_layout, r};

    #[test]
    fn positional_arguments_reuse_their_buffer() {
        let mut written = Vec::with_capacity(8);
        written.push(DefaultArgument::String("value").expr());
        let pointer = written.as_ptr();
        let capacity = written.capacity();
        let bound = apply(&[0], written, Vec::new());
        assert_eq!(bound.as_ptr(), pointer);
        assert_eq!(bound.capacity(), capacity);
    }

    #[test]
    fn named_arguments_and_defaults_keep_their_declared_slots() {
        for count in 0..=6 {
            for defaults in 0..(1 << count) {
                let mut written = Vec::new();
                let mut fills = Vec::new();
                for slot in 0..count {
                    let expr = DefaultArgument::Int64(slot).expr();
                    if defaults & (1 << slot) == 0 {
                        written.push(expr);
                    } else {
                        fills.push((slot as usize, expr));
                    }
                }
                written.reverse();
                let order: Vec<_> = (0..written.len()).rev().collect();
                let bound = apply(&order, written, fills);
                let values: Vec<_> = bound
                    .iter()
                    .map(|expr| match expr {
                        r::Expr::Literal {
                            value: r::Value::Int64(value),
                            ..
                        } => *value,
                        _ => panic!("the bound argument must retain its literal value"),
                    })
                    .collect();
                assert_eq!(values, (0..count).collect::<Vec<_>>());
            }
        }
    }

    #[test]
    fn inserted_defaults_have_no_span_and_named_slots_keep_written_spans() {
        let written = [super::Span::new(10, 14), super::Span::new(30, 32)];
        let fills = vec![
            (1, DefaultArgument::Int64(1000).expr()),
            (3, DefaultArgument::Int64(1).expr()),
        ];
        assert_eq!(
            super::bound_argument_spans(&[1, 0], &fills, |index| written.get(index).copied()),
            vec![Some(written[1]), None, Some(written[0]), None],
        );
    }

    #[test]
    fn shared_named_layouts_keep_repeated_arguments_positional() {
        for &builtin in BuiltinFunction::ALL {
            let _ = declared_layout(builtin);
        }
    }
}

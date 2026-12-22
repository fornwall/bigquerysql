use crate::ascii::EqIgnoreCase as _;
use std::borrow::Cow;

use super::Call;
use super::signature::BuiltinArgumentNameKind;
use crate::analyzer::expr::CallArguments;
use crate::ascii;
use crate::ast;
use crate::catalog::TableValuedFunctionArgument;
use crate::error::{Error, Result, Span};
use crate::function::{ArgumentCardinality, BuiltinFunction};
use crate::resolved as r;

use super::signature::{
    BIGQUERY_GROUP, DefaultArgument, Param, Signature, accepts_at_most, requires_at_least,
};

/// The name in `name => value`.
#[derive(Clone, Copy)]
pub(in crate::analyzer) struct ArgumentName<'a> {
    pub(in crate::analyzer) name: &'a str,
    pub(in crate::analyzer) span: Span,
}

/// The name each argument of a call has, if any.
pub(in crate::analyzer) struct ArgumentNames<'a> {
    names: Vec<Option<ArgumentName<'a>>>,
    /// The position of each argument the SQL gives, in source order, once the arguments follow
    /// the parameters and include their defaults.
    source_order: Option<Vec<usize>>,
}

impl<'a> ArgumentNames<'a> {
    pub(in crate::analyzer) fn in_source_order(names: Vec<Option<ArgumentName<'a>>>) -> Self {
        ArgumentNames {
            names,
            source_order: None,
        }
    }

    pub(super) fn get(&self, argument: usize) -> Option<ArgumentName<'a>> {
        *self.names.get(argument)?
    }

    /// Whether the arguments already follow the parameters.
    pub(super) fn is_bound(&self) -> bool {
        self.source_order.is_some()
    }

    pub(super) fn any(&self) -> bool {
        self.names.iter().any(Option::is_some)
    }

    /// The position and name of each argument the SQL gives, in source order.
    pub(super) fn iter_source_order(&self) -> impl Iterator<Item = (usize, Option<&'a str>)> + '_ {
        let order = self.source_order.as_ref();
        (0..order.map_or(self.names.len(), Vec::len)).map(move |index| {
            let argument = order.map_or(index, |order| order[index]);
            (argument, self.get(argument).map(|name| name.name))
        })
    }

    /// The first name `params` does not declare.
    pub(super) fn absent_from(&self, params: &[Param]) -> Option<&'a str> {
        undeclared_name(
            params,
            self.iter_source_order().filter_map(|(_, name)| name),
        )
    }
}

fn binding_signatures(builtin: BuiltinFunction) -> impl Iterator<Item = &'static Signature> {
    builtin
        .signatures()
        .iter()
        .chain(builtin.definition().report_signatures)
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
    if signature.repeated() == 0 {
        return Some(Cow::Borrowed(params));
    }
    let (required, rest) = params.split_at(signature.required());
    let (repeated, optional) = rest.split_at(signature.repeated());
    let repeated = repeated.repeat(signature.repetitions(arguments));
    Some(Cow::Owned([required, &repeated, optional].concat()))
}

/// What a call gives a parameter.
#[derive(Clone, Copy)]
enum Source {
    Argument(usize),
    Default(DefaultArgument),
}

impl Call<'_> {
    /// Moves the arguments to the parameters `source` names them for, and gives the parameters it
    /// leaves out their defaults.
    pub(in crate::analyzer) fn bind_names<'a>(
        self,
        source: CallArguments<'a>,
        span: Span,
    ) -> Result<Call<'a>>
    where
        Self: 'a,
    {
        let named = source
            .iter()
            .any(|arg| matches!(arg, ast::Expr::NamedArgument { .. }));
        if !named && declared_layout(self.function).is_none() {
            return Ok(self);
        }
        let names = source.names();
        let Some(sources) = self.parameter_sources(&names, span)? else {
            return Ok(Call {
                names: named.then(|| ArgumentNames::in_source_order(names)),
                ..self
            });
        };
        let mut source_order = vec![usize::MAX; names.len()];
        for (position, from) in sources.iter().enumerate() {
            if let Source::Argument(index) = from {
                source_order[*index] = position;
            }
        }
        assert!(
            !source_order.contains(&usize::MAX),
            "`{}` dropped an argument",
            self.function.name(),
        );
        Ok(Call {
            arg_spans: ArgumentSpans::Each(from_sources(&sources, |index| {
                source.get(index).map(ast::Expr::span)
            })),
            names: Some(ArgumentNames {
                names: from_sources(&sources, |index| names[index]),
                source_order: Some(source_order),
            }),
            args: bind(&sources, self.args),
            ..self
        })
    }

    /// What each parameter takes; `None` leaves the arguments in place for each signature to
    /// match on its own.
    fn parameter_sources(
        &self,
        names: &[Option<ArgumentName<'_>>],
        span: Span,
    ) -> Result<Option<Vec<Source>>> {
        let builtin = self.function;
        let accepts = |params: &[Param]| {
            let given = names.iter().flatten().map(|name| name.name);
            undeclared_name(params, given).is_none() && allows_arity(params, names.len())
        };
        let Some(params) = layout(builtin, names.len()) else {
            return match misplaced_argument(names) {
                Some(misplaced)
                    if binding_signatures(builtin).any(|signature| accepts(signature.params)) =>
                {
                    Err(misplaced.error(&full_name(builtin)))
                }
                _ => Ok(None),
            };
        };
        if !accepts(&params) {
            return Ok(None);
        }
        if let Some(misplaced) = misplaced_argument(names) {
            return Err(misplaced.error(&full_name(builtin)));
        }
        let no_match = |reason: String| {
            Err(super::message::no_matching_signature(
                builtin,
                self.source_name,
                &self.args,
                &vec![reason; builtin.signatures().len()],
                span,
                super::CallInput {
                    chained: self.chained,
                    names: Some(&ArgumentNames::in_source_order(names.to_vec())),
                },
            ))
        };
        let positional = names.iter().take_while(|name| name.is_none()).count();
        let all_positional = positional == names.len();
        let mut sources = Vec::with_capacity(params.len());
        let mut used = 0;
        for (slot, param) in params.iter().enumerate() {
            let declared = param.named_argument_name();
            let by_name = declared.and_then(|declared| {
                position_of_name(
                    names.iter().map(|name| name.map(|name| name.name)),
                    declared,
                )
            });
            if (all_positional || used < positional) && (used < names.len() || declared.is_none()) {
                if let Some(declared) = declared {
                    if by_name.is_some() {
                        return no_match(duplicates_positional_argument(declared, used));
                    }
                    if matches!(param.name, BuiltinArgumentNameKind::NamedOnly(_)) {
                        return no_match(requires_argument_name(declared, used));
                    }
                }
                if used < names.len() {
                    sources.push(Source::Argument(used));
                    used += 1;
                    continue;
                }
            } else if let Some(index) = by_name {
                sources.push(Source::Argument(index));
                continue;
            } else if param.cardinality == ArgumentCardinality::Repeated {
                return Err(Error::invalid_clause_argument(
                    Some(span),
                    format!(
                        "Call to function {} is missing repeated arguments.",
                        full_name(builtin)
                    ),
                ));
            } else if param.cardinality == ArgumentCardinality::Required {
                return no_match(required_argument_is_not_provided(declared, slot));
            }
            sources.extend(param.default.map(Source::Default));
        }
        Ok(Some(sources))
    }
}

fn from_sources<T>(sources: &[Source], argument: impl Fn(usize) -> Option<T>) -> Vec<Option<T>> {
    sources
        .iter()
        .map(|from| match from {
            Source::Argument(index) => argument(*index),
            Source::Default(_) => None,
        })
        .collect()
}

fn bind(sources: &[Source], args: Vec<r::Expr>) -> Vec<r::Expr> {
    let in_place = |(position, from): (usize, &Source)| matches!(from, Source::Argument(index) if *index == position);
    if sources.iter().enumerate().all(in_place) {
        return args;
    }
    let mut args: Vec<Option<r::Expr>> = args.into_iter().map(Some).collect();
    sources
        .iter()
        .map(|from| match from {
            Source::Argument(index) => args[*index]
                .take()
                .expect("an argument is given to one parameter"),
            Source::Default(default) => default.expr(),
        })
        .collect()
}

/// Where each argument of a call is in the SQL.
pub(in crate::analyzer) enum ArgumentSpans<'a> {
    Source(CallArguments<'a>),
    Each(Vec<Option<Span>>),
    With(&'a dyn Fn(usize) -> Option<Span>),
}

impl ArgumentSpans<'_> {
    pub(in crate::analyzer) fn at(&self, index: usize) -> Option<Span> {
        match self {
            ArgumentSpans::Source(args) => args.get(index).map(|arg| argument_value(arg).span()),
            ArgumentSpans::Each(spans) => *spans.get(index)?,
            ArgumentSpans::With(span) => span(index),
        }
    }
}

pub(in crate::analyzer) fn argument_value(arg: &ast::Expr) -> &ast::Expr {
    match arg {
        ast::Expr::NamedArgument { value, .. } => value,
        ast::Expr::ExpressionWithAlias { expr, .. } => expr,
        _ => arg,
    }
}

/// The position of `name` among the names a signature declares.
pub(in crate::analyzer) fn position_of_name<'n>(
    declared: impl IntoIterator<Item = Option<&'n str>>,
    name: &str,
) -> Option<usize> {
    declared
        .into_iter()
        .position(|declared| declared.is_some_and(|declared| declared.eq_ignore_case(name)))
}

fn undeclared_name<'a>(
    params: &[Param],
    mut names: impl Iterator<Item = &'a str>,
) -> Option<&'a str> {
    names.find(|name| {
        position_of_name(params.iter().map(|param| param.named_argument_name()), name).is_none()
    })
}

fn allows_arity(params: &[Param], arguments: usize) -> bool {
    let required = params
        .iter()
        .filter(|param| param.cardinality == ArgumentCardinality::Required)
        .count();
    (required..=params.len()).contains(&arguments)
}

pub(in crate::analyzer) enum Misplaced<'a> {
    RepeatedName(ArgumentName<'a>),
    PositionalAfterNamed { last_named: ArgumentName<'a> },
}

impl Misplaced<'_> {
    pub(in crate::analyzer) fn error(&self, function_name: &str) -> Error {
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
    names: &[Option<ArgumentName<'a>>],
) -> Option<Misplaced<'a>> {
    let mut seen = ascii::NameSet::default();
    let mut last_named = None;
    let mut positional_after_named = false;
    for &name in names {
        match name {
            Some(name) => {
                if !seen.insert(name.name) {
                    return Some(Misplaced::RepeatedName(name));
                }
                last_named = Some(name);
            }
            None => positional_after_named |= last_named.is_some(),
        }
    }
    last_named
        .filter(|_| positional_after_named)
        .map(|last_named| Misplaced::PositionalAfterNamed { last_named })
}

pub(in crate::analyzer) fn not_found_in_signature(
    function_name: &str,
    name: ArgumentName<'_>,
) -> Error {
    Error::invalid_clause_argument(
        Some(name.span),
        format!(
            "Named argument {} not found in signature for call to function {function_name}",
            name.name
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
    let group = match builtin.sql().group {
        Some(BIGQUERY_GROUP) => BIGQUERY_GROUP,
        _ => "GoogleSQL",
    };
    format!("{group}:{}", builtin.name())
}

pub(in crate::analyzer) fn named_argument_value(expr: &ast::Expr) -> &ast::Expr {
    match expr.unparenthesized() {
        ast::Expr::NamedArgument { value, .. } => value,
        _ => expr,
    }
}

pub(in crate::analyzer) fn tvf_argument_name(
    argument: &ast::TvfArgument,
) -> Option<ArgumentName<'_>> {
    let ast::TvfArgumentValue::Expr(expr) = &argument.value else {
        return None;
    };
    match expr.unparenthesized() {
        ast::Expr::NamedArgument { name, .. } => Some(ArgumentName {
            name: name.as_str(),
            span: name.span,
        }),
        _ => None,
    }
}

/// Checks the names and number of a call's arguments against parameters that declare `declared`,
/// the first `required` of which take an argument; any number may fill a repeated last one. The
/// error is why the signature does not match.
pub(in crate::analyzer) fn check_names_and_arity(
    names: &[Option<ArgumentName<'_>>],
    declared: &[Option<&str>],
    required: usize,
    repeated: bool,
) -> std::result::Result<(), String> {
    let undeclared =
        |name: &&ArgumentName<'_>| position_of_name(declared.iter().copied(), name.name).is_none();
    if let Some(name) = names.iter().flatten().find(undeclared) {
        Err(does_not_exist_in_signature(name.name))
    } else if names.len() < required {
        Err(requires_at_least(required, names.len(), ""))
    } else if !repeated && names.len() > declared.len() {
        Err(accepts_at_most(declared.len(), names.len(), ""))
    } else {
        Ok(())
    }
}

/// The argument each of the parameters that declare `declared` takes. The names are declared and
/// follow the arguments given by position.
pub(in crate::analyzer) fn bind_declared_names(
    names: &[Option<ArgumentName<'_>>],
    declared: &[Option<&str>],
) -> std::result::Result<Vec<usize>, String> {
    let Some(first_named) = names.iter().position(Option::is_some) else {
        return Ok((0..names.len()).collect());
    };
    let mut arguments = vec![usize::MAX; declared.len()];
    for (argument, name) in names.iter().enumerate() {
        let Some(name) = name else {
            arguments[argument] = argument;
            continue;
        };
        let slot = position_of_name(declared.iter().copied(), name.name)
            .expect("the caller checked that the name is declared");
        if slot < first_named {
            return Err(duplicates_positional_argument(name.name, slot));
        }
        arguments[slot] = argument;
    }
    if let Some(slot) = arguments
        .iter()
        .position(|argument| *argument == usize::MAX)
    {
        return Err(required_argument_is_not_provided(declared[slot], slot));
    }
    Ok(arguments)
}

pub(in crate::analyzer) fn declared_tvf_slot(
    arguments: &[TableValuedFunctionArgument],
    name: &str,
) -> Option<usize> {
    position_of_name(
        arguments.iter().map(|argument| argument.name.as_deref()),
        name,
    )
}

pub(in crate::analyzer) fn tvf_argument_slots(
    arguments: &[TableValuedFunctionArgument],
    names: &[Option<ArgumentName<'_>>],
    implicit_index: Option<usize>,
) -> Vec<usize> {
    let positional = (0..).filter(|slot| Some(*slot) != implicit_index);
    names
        .iter()
        .zip(positional)
        .map(|(name, position)| {
            name.and_then(|name| declared_tvf_slot(arguments, name.name))
                .unwrap_or(position)
        })
        .collect()
}

pub(in crate::analyzer) fn bind_tvf_arguments(
    arguments: &[TableValuedFunctionArgument],
    names: &[Option<ArgumentName<'_>>],
    implicit_index: Option<usize>,
) -> std::result::Result<Vec<usize>, String> {
    let undeclared = |name: &&ArgumentName<'_>| declared_tvf_slot(arguments, name.name).is_none();
    if let Some(name) = names.iter().flatten().find(undeclared) {
        return Err(does_not_exist_in_signature(name.name));
    }
    let slots = tvf_argument_slots(arguments, names, implicit_index);
    let mut filled = vec![false; arguments.len()];
    if let Some(index) = implicit_index {
        filled[index] = true;
    }
    // A slot filled twice is reported before an argument given the wrong way.
    let mut wrong_way = None;
    for (name, &slot) in names.iter().zip(&slots) {
        let argument = &arguments[slot];
        let declared = argument.name.as_deref();
        if let Some(name) = name {
            if filled[slot] {
                let declared = declared.expect("the name found this slot");
                return Err(duplicates_positional_argument(declared, slot));
            }
            if argument.positional_only {
                wrong_way.get_or_insert_with(|| does_not_exist_in_signature(name.name));
            }
        } else if argument.named_only {
            let declared = declared.expect("a named-only argument has a name");
            wrong_way.get_or_insert_with(|| requires_argument_name(declared, slot));
        }
        filled[slot] = true;
    }
    if let Some(reason) = wrong_way {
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
    use super::*;

    #[test]
    fn positional_arguments_reuse_their_buffer() {
        let mut args = Vec::with_capacity(8);
        args.push(DefaultArgument::String("value").expr());
        let pointer = args.as_ptr();
        let capacity = args.capacity();
        let bound = bind(&[Source::Argument(0)], args);
        assert_eq!(bound.as_ptr(), pointer);
        assert_eq!(bound.capacity(), capacity);
    }

    #[test]
    fn named_arguments_and_defaults_keep_their_declared_slots() {
        for count in 0..=6_i64 {
            for defaults in 0..(1 << count) {
                let is_default = |slot: &i64| defaults & (1 << slot) != 0;
                let mut given: Vec<_> = (0..count).filter(|slot| !is_default(slot)).collect();
                given.reverse();
                let sources: Vec<_> = (0..count)
                    .map(|slot| match given.iter().position(|given| *given == slot) {
                        Some(index) => Source::Argument(index),
                        None => Source::Default(DefaultArgument::Int64(slot)),
                    })
                    .collect();
                let given = given
                    .iter()
                    .map(|slot| DefaultArgument::Int64(*slot).expr());
                let bound = bind(&sources, given.collect());
                let expected: Vec<_> = (0..count)
                    .map(|slot| DefaultArgument::Int64(slot).expr())
                    .collect();
                assert_eq!(bound, expected);
            }
        }
    }

    #[test]
    fn a_default_has_no_span_and_a_reordered_argument_keeps_its_own() {
        let spans = [Span::new(10, 14), Span::new(30, 32)];
        let sources = [
            Source::Argument(1),
            Source::Default(DefaultArgument::Int64(1000)),
            Source::Argument(0),
            Source::Default(DefaultArgument::Int64(1)),
        ];
        assert_eq!(
            from_sources(&sources, |index| spans.get(index).copied()),
            [Some(spans[1]), None, Some(spans[0]), None],
        );
    }

    #[test]
    fn shared_named_layouts_keep_repeated_arguments_positional() {
        for &builtin in BuiltinFunction::ALL {
            let _ = declared_layout(builtin);
        }
    }
}

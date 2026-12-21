use crate::analyzer::types::is_string_literal;
use crate::ascii::AsciiCase as _;
use crate::ascii::EqIgnoreCase as _;
use crate::error::plural;
use crate::function::{ArgumentCardinality, FunctionKind};
use crate::resolved as r;
use crate::stable_sort;
use crate::types::Type;

use super::argument_type::{BuiltinArgumentType, Templated};
use super::constraint::ArgConstraint;
use super::named::NamedCall;
use BuiltinArgumentNameKind::{
    NamedOnly, PositionalOnlyNamed, PositionalOnlyUnnamed, PositionalOrNamed,
};
use std::fmt::Write as _;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum BuiltinArgumentNameKind {
    PositionalOnlyUnnamed,
    PositionalOnlyNamed(&'static str),
    NamedOnly(&'static str),
    PositionalOrNamed(&'static str),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Explain {
    No,
    Yes,
}

impl Explain {
    pub(super) fn say(self, f: impl FnOnce() -> String) -> String {
        match self {
            Explain::Yes => f(),
            Explain::No => String::new(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CallBase {
    Written,
    ChainedBase,
}

#[derive(Clone, Copy)]
pub(in crate::analyzer) struct CallInput<'a> {
    base: CallBase,
    named: Option<&'a NamedCall<'a>>,
}

impl<'a> CallInput<'a> {
    pub(in crate::analyzer) const WRITTEN: CallInput<'static> = CallInput {
        base: CallBase::Written,
        named: None,
    };

    pub(in crate::analyzer) fn of(chained: bool) -> CallInput<'static> {
        CallInput {
            base: if chained {
                CallBase::ChainedBase
            } else {
                CallBase::Written
            },
            named: None,
        }
    }

    pub(in crate::analyzer) fn with_named(self, named: &'a NamedCall<'a>) -> CallInput<'a> {
        CallInput {
            base: self.base,
            named: Some(named),
        }
    }

    pub(in crate::analyzer) fn with_named_opt(
        self,
        named: &'a Option<NamedCall<'a>>,
    ) -> CallInput<'a> {
        CallInput {
            base: self.base,
            named: named.as_ref(),
        }
    }

    pub(super) fn positional(self) -> CallInput<'a> {
        CallInput {
            base: self.base,
            named: None,
        }
    }

    pub(super) fn first_argument_note(self) -> &'static str {
        match self.base {
            CallBase::Written => "",
            CallBase::ChainedBase => " (from chained function call input)",
        }
    }

    pub(super) fn named(self) -> Option<&'a NamedCall<'a>> {
        self.named
    }

    pub(super) fn name_printing_style(self) -> NamePrintingStyle {
        match self.named {
            Some(named) if named.any_written_by_name() => NamePrintingStyle::IfNotPositionalOnly,
            _ => NamePrintingStyle::IfNamedOnly,
        }
    }

    fn argument_count_note(self) -> &'static str {
        match self.base {
            CallBase::Written => "",
            CallBase::ChainedBase => " (including chained function call input)",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum NamePrintingStyle {
    IfNamedOnly,
    IfNotPositionalOnly,
}

pub(super) fn concat_coerces_from(from: &Type) -> bool {
    from.is_numeric()
        || matches!(
            from,
            Type::Bool
                | Type::Timestamp
                | Type::Date
                | Type::Time
                | Type::Datetime
                | Type::Interval
        )
}

#[derive(Clone, Copy)]
pub(super) struct Param {
    pub(super) ty: BuiltinArgumentType,
    pub(super) cardinality: ArgumentCardinality,
    pub(super) name: BuiltinArgumentNameKind,
    pub(super) concat_coercible: bool,
    pub(super) constraint: Option<&'static ArgConstraint>,
    pub(super) default: Option<DefaultArgument>,
}

#[derive(Clone, Copy)]
pub(super) enum DefaultArgument {
    Bool(bool),
    Int64(i64),
    Float64(f64),
    String(&'static str),
}

impl DefaultArgument {
    pub(super) fn expr(self) -> r::Expr {
        let (value, ty) = match self {
            DefaultArgument::Bool(value) => (r::Value::Bool(value), Type::Bool),
            DefaultArgument::Int64(value) => (r::Value::Int64(value), Type::Int64),
            DefaultArgument::Float64(value) => (r::Value::Float64(value), Type::Float64),
            DefaultArgument::String(value) => (r::Value::String(value.to_string()), Type::String),
        };
        crate::analyzer::types::lit(value, ty)
    }
}

impl Param {
    const fn new(
        ty: BuiltinArgumentType,
        cardinality: ArgumentCardinality,
        name: BuiltinArgumentNameKind,
    ) -> Self {
        Param {
            ty,
            cardinality,
            name,
            concat_coercible: false,
            constraint: None,
            default: None,
        }
    }

    pub(super) const fn required(self) -> Self {
        Param {
            cardinality: ArgumentCardinality::Required,
            ..self
        }
    }

    pub(super) const fn constrained(self, constraint: &'static ArgConstraint) -> Self {
        Param {
            constraint: Some(constraint),
            ..self
        }
    }

    pub(super) const fn concat_coercible(self) -> Self {
        Param {
            concat_coercible: true,
            ..self
        }
    }

    pub(super) const fn default(self, default: DefaultArgument) -> Self {
        Param {
            default: Some(default),
            ..self
        }
    }

    pub(super) fn is_repeated(self) -> bool {
        self.cardinality == ArgumentCardinality::Repeated
    }

    pub(super) fn argument_name(self) -> Option<&'static str> {
        match self.name {
            PositionalOnlyUnnamed => None,
            PositionalOnlyNamed(name) | NamedOnly(name) | PositionalOrNamed(name) => Some(name),
        }
    }

    pub(super) fn named_argument_name(self) -> Option<&'static str> {
        match self.name {
            PositionalOnlyUnnamed | PositionalOnlyNamed(_) => None,
            NamedOnly(name) | PositionalOrNamed(name) => Some(name),
        }
    }
}

/// A required parameter.
pub(super) const fn req(ty: BuiltinArgumentType) -> Param {
    Param::new(ty, ArgumentCardinality::Required, PositionalOnlyUnnamed)
}

/// An optional parameter.
pub(super) const fn opt(ty: BuiltinArgumentType) -> Param {
    Param::new(ty, ArgumentCardinality::Optional, PositionalOnlyUnnamed)
}

/// A repeated parameter.
pub(super) const fn rep(ty: BuiltinArgumentType) -> Param {
    Param::new(ty, ArgumentCardinality::Repeated, PositionalOnlyUnnamed)
}

/// An optional parameter a call gives by name only.
pub(super) const fn named_opt(ty: BuiltinArgumentType, name: &'static str) -> Param {
    Param::new(ty, ArgumentCardinality::Optional, NamedOnly(name))
}

/// A required parameter whose name only errors use.
pub(super) const fn pos_named(ty: BuiltinArgumentType, name: &'static str) -> Param {
    Param::new(ty, ArgumentCardinality::Required, PositionalOnlyNamed(name))
}

/// An optional parameter a call gives by position or by name.
pub(super) const fn pos_or_named(ty: BuiltinArgumentType, name: &'static str) -> Param {
    Param::new(ty, ArgumentCardinality::Optional, PositionalOrNamed(name))
}

/// One way to call a builtin: its parameters, required ones first, then repeated, then optional.
#[derive(Clone, Copy)]
pub(super) struct Signature {
    pub(super) params: &'static [Param],
    pub(super) constraint: Option<Constraint>,
    /// The templated types the parameters and result name, one bit each.
    templates: u16,
    pub(super) ret: BuiltinArgumentType,
    required: u8,
    repeated: u8,
    has_named_only: bool,
}

impl Signature {
    pub(super) const fn new(params: &'static [Param], ret: BuiltinArgumentType) -> Self {
        let mut signature = Signature {
            params,
            constraint: None,
            templates: ret.templates(),
            ret,
            required: 0,
            repeated: 0,
            has_named_only: false,
        };
        let mut at = 0;
        while at < params.len() {
            let param = &params[at];
            signature.templates |= param.ty.templates();
            signature.has_named_only |= matches!(param.name, NamedOnly(_));
            match param.cardinality {
                ArgumentCardinality::Required => signature.required += 1,
                ArgumentCardinality::Repeated => signature.repeated += 1,
                ArgumentCardinality::Optional => {}
            }
            let in_order = match param.cardinality {
                ArgumentCardinality::Required => signature.required as usize == at + 1,
                ArgumentCardinality::Repeated => {
                    (signature.required + signature.repeated) as usize == at + 1
                }
                ArgumentCardinality::Optional => true,
            };
            assert!(
                in_order,
                "required parameters precede repeated ones, which precede optional ones"
            );
            assert!(
                param.default.is_none()
                    || matches!(param.cardinality, ArgumentCardinality::Optional),
                "only an optional parameter has a default"
            );
            at += 1;
        }
        signature
    }

    pub(super) const fn constrained(self, constraint: Constraint) -> Self {
        Signature {
            constraint: Some(constraint),
            ..self
        }
    }

    pub(super) fn required(&self) -> usize {
        usize::from(self.required)
    }

    pub(super) fn repeated(&self) -> usize {
        usize::from(self.repeated)
    }

    fn optional(&self) -> usize {
        self.params.len() - self.required() - self.repeated()
    }

    /// Whether a parameter or the result names `kind`, itself or as an array, range or measure
    /// of it.
    pub(super) fn names(&self, kind: Templated) -> bool {
        self.templates & kind.bit() != 0
    }

    pub(super) fn is_templated(&self) -> bool {
        self.templates != 0
    }

    /// How often `arguments` arguments repeat the repeated parameters.
    pub(super) fn repetitions(&self, arguments: usize) -> usize {
        if self.repeated == 0 {
            return 0;
        }
        arguments
            .saturating_sub(self.required() + self.optional())
            .div_ceil(self.repeated())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Constraint {
    FloatingPoint,
    Numeric,
    BigNumeric,
    AllArgumentsNumericOrBigNumeric,
    LastArgumentNumericOrBigNumeric,
    Interval,
    NoStringLiterals,
    /// No string literal or string query parameter at these zero-based argument positions.
    NoLiteralOrParameterStringAt(&'static [usize]),
}

impl Constraint {
    pub(super) fn check(self, args: &[r::Expr], explain: Explain) -> Option<String> {
        let any = |pred: fn(&Type) -> bool| args.iter().any(|a| pred(a.ty()));
        let unless =
            |ok: bool, reason: &'static str| (!ok).then(|| explain.say(|| reason.to_string()));
        match self {
            Constraint::FloatingPoint => unless(
                any(|t| matches!(t, Type::Float32 | Type::Float64)),
                "At least one argument must have a floating point type",
            ),
            Constraint::Numeric => unless(
                any(|t| *t == Type::Numeric),
                "At least one argument must have NUMERIC type",
            ),
            Constraint::BigNumeric => unless(
                any(|t| *t == Type::BigNumeric),
                "At least one argument must have BigNumeric type",
            ),
            Constraint::AllArgumentsNumericOrBigNumeric => unless(
                args.iter()
                    .all(|a| matches!(a.ty(), Type::Numeric | Type::BigNumeric)),
                "All arguments must have NUMERIC or BIGNUMERIC type",
            ),
            Constraint::LastArgumentNumericOrBigNumeric => unless(
                args.last()
                    .is_some_and(|a| matches!(a.ty(), Type::Numeric | Type::BigNumeric)),
                "Last argument must have NUMERIC or BIGNUMERIC type",
            ),
            Constraint::Interval => unless(
                any(|t| *t == Type::Interval),
                "At least one argument must have INTERVAL type",
            ),
            Constraint::NoStringLiterals => args.iter().enumerate().find_map(|(i, a)| {
                is_string_literal(a).then(|| {
                    explain.say(|| format!("Argument {}: no string literal can be provided", i + 1))
                })
            }),
            Constraint::NoLiteralOrParameterStringAt(positions) => {
                no_literal_or_parameter_string(args, positions, explain)
            }
        }
    }
}

fn no_literal_or_parameter_string(
    args: &[r::Expr],
    positions: &[usize],
    explain: Explain,
) -> Option<String> {
    args.iter().enumerate().find_map(|(i, a)| {
        (positions.contains(&i) && (is_string_literal(a) || is_string_parameter(a))).then(|| {
            explain.say(|| {
                format!(
                    "Argument {}: no literal or query parameter string can be provided",
                    i + 1
                )
            })
        })
    })
}

fn is_string_parameter(e: &r::Expr) -> bool {
    matches!(e, r::Expr::Parameter { .. }) && *e.ty() == Type::String
}

/// The parameter each argument of a call fills: the required ones, then each repetition of the
/// repeated ones, then the optional ones, unless `params` says otherwise.
#[derive(Clone)]
pub(super) struct ArgumentLayout {
    pub(super) signature: &'static Signature,
    pub(super) repetitions: usize,
    optionals: usize,
    params: Option<Vec<usize>>,
}

impl ArgumentLayout {
    pub(super) fn param(&self, argument: usize) -> Option<&'static Param> {
        self.signature.params.get(self.param_index(argument)?)
    }

    fn len(&self) -> usize {
        self.repeated_end() + self.optionals
    }

    fn repeated_end(&self) -> usize {
        self.signature.required() + self.signature.repeated() * self.repetitions
    }

    fn param_index(&self, argument: usize) -> Option<usize> {
        if let Some(params) = &self.params {
            return params.get(argument).copied();
        }
        let (required, repeated) = (self.signature.required(), self.signature.repeated());
        if argument < required {
            Some(argument)
        } else if argument < self.repeated_end() {
            Some(required + (argument - required) % repeated)
        } else if argument < self.len() {
            Some(required + repeated + argument - self.repeated_end())
        } else {
            None
        }
    }

    fn param_indices(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.len()).map_while(|argument| self.param_index(argument))
    }

    pub(super) fn first_argument(&self, param: usize) -> Option<usize> {
        self.param_indices().position(|index| index == param)
    }

    /// Finds an argument given by position to a parameter that takes one by name only.
    fn positional_for_named_only(&self) -> Option<(usize, &'static str)> {
        if !self.signature.has_named_only {
            return None;
        }
        self.param_indices()
            .enumerate()
            .find_map(
                |(argument, param)| match self.signature.params[param].name {
                    NamedOnly(name) => Some((argument, name)),
                    _ => None,
                },
            )
    }

    pub(super) fn append_optional(&mut self, param: usize) {
        let mut params: Vec<usize> = self.param_indices().collect();
        params.push(param);
        self.params = Some(params);
        self.optionals += 1;
    }

    /// Reorders the arguments to follow the parameters, returning the position each now holds
    /// came from; `None` when they already do.
    pub(super) fn canonicalize(&mut self) -> Option<Vec<usize>> {
        let params = self.params.as_ref()?;
        let (required, repeated) = (self.signature.required(), self.signature.repeated());
        let mut occurrences = vec![0; repeated];
        let keys: Vec<usize> = params
            .iter()
            .map(|&param| {
                if param < required {
                    param
                } else if let Some(occurrence) = occurrences.get_mut(param - required) {
                    *occurrence += 1;
                    param + (*occurrence - 1) * repeated
                } else {
                    self.repeated_end() + param - required - repeated
                }
            })
            .collect();
        let mut order: Vec<usize> = (0..params.len()).collect();
        stable_sort::sort_by_key(&mut order, |index| keys[*index]);
        if order.is_sorted() {
            return None;
        }
        self.params = Some(order.iter().map(|index| params[*index]).collect());
        Some(order)
    }
}

pub(in crate::analyzer) fn requires_at_least(
    required: usize,
    found: usize,
    counted: &str,
) -> String {
    format!(
        "Signature requires at least {required} argument{}, found {found} argument{}{counted}",
        plural(required),
        plural(found)
    )
}

pub(in crate::analyzer) fn accepts_at_most(accepted: usize, found: usize, counted: &str) -> String {
    format!(
        "Signature accepts at most {accepted} argument{}, found {found} argument{}{counted}",
        plural(accepted),
        plural(found)
    )
}

impl Signature {
    /// Lays `n` arguments out over the parameters; the error says why they do not fit.
    pub(super) fn lay_out(
        &'static self,
        n: usize,
        explain: Explain,
        input: CallInput,
    ) -> std::result::Result<ArgumentLayout, String> {
        let (required, repeated) = (self.required(), self.repeated());
        let counted = input.argument_count_note();
        if required > n {
            return Err(explain.say(|| requires_at_least(required, n, counted)));
        }
        if repeated == 0 && n > self.params.len() {
            return Err(explain.say(|| accepts_at_most(self.params.len(), n, counted)));
        }
        let repetitions = self.repetitions(n);
        let consumed = required + repetitions * repeated;
        if consumed > n {
            let actual = n + repeated * repetitions - consumed;
            return Err(explain.say(|| {
                format!(
                    "Wrong number of repeated arguments provided. Expected a multiple of \
                     {repeated} but got {actual} repeated argument{}",
                    plural(actual)
                )
            }));
        }
        let optionals = n - consumed;
        if optionals > self.optional() {
            let optional = self.optional();
            return Err(explain.say(|| {
                format!(
                    "{optionals} optional argument{} provided while signature has at most \
                     {optional} optional argument{}",
                    plural(optionals),
                    plural(optional)
                )
            }));
        }
        let mut layout = ArgumentLayout {
            signature: self,
            repetitions,
            optionals,
            params: None,
        };
        let Some(named) = input.named().filter(|named| named.any_written_by_name()) else {
            if !input.named().is_some_and(NamedCall::is_bound)
                && let Some((argument, name)) = layout.positional_for_named_only()
            {
                return Err(explain.say(|| super::named::requires_argument_name(name, argument)));
            }
            return Ok(layout);
        };
        let mut params = Vec::with_capacity(n);
        for (index, in_order) in layout.param_indices().enumerate() {
            let written_name = named.slot_name(index);
            let formal = written_name
                .and_then(|name| {
                    self.params.iter().position(|param| {
                        param
                            .named_argument_name()
                            .is_some_and(|declared| declared.eq_ignore_case(name))
                    })
                })
                .unwrap_or(in_order);
            let param = &self.params[formal];
            if !named.is_bound() {
                if written_name.is_none()
                    && let NamedOnly(name) = param.name
                {
                    return Err(explain.say(|| super::named::requires_argument_name(name, index)));
                }
                if let Some(declared) = param.named_argument_name()
                    && written_name.is_some()
                    && params.contains(&formal)
                    && !param.is_repeated()
                {
                    return Err(explain
                        .say(|| super::named::duplicates_positional_argument(declared, formal)));
                }
            }
            params.push(formal);
        }
        if !named.is_bound()
            && let Some(missing) = (0..required).find(|param| !params.contains(param))
        {
            return Err(explain.say(|| {
                super::named::required_argument_is_not_provided(
                    self.params[missing].named_argument_name(),
                    missing,
                )
            }));
        }
        layout.params = Some(params);
        Ok(layout)
    }

    pub(super) fn user_facing_text(
        &self,
        sql: &Sql,
        name: &str,
        style: NamePrintingStyle,
    ) -> String {
        if let Render::Extract(_) = sql.render {
            let raw: Vec<String> = self
                .params
                .iter()
                .map(|p| p.ty.user_facing_name())
                .collect();
            return sql.render.apply(name, &raw);
        }
        let mut args: Vec<String> = Vec::with_capacity(self.params.len());
        let mut params = self.params.iter().peekable();
        while let Some(p) = params.next() {
            let ty = p.ty.user_facing_name();
            if p.cardinality == ArgumentCardinality::Repeated {
                let mut group = vec![ty];
                while params
                    .peek()
                    .is_some_and(|next| next.cardinality == ArgumentCardinality::Repeated)
                {
                    let next = params.next().expect("the peek above found one");
                    group.push(next.ty.user_facing_name());
                }
                args.push(match group.len() {
                    1 => format!("[{}, ...]", group[0]),
                    _ => format!("[[{}], ...]", group.join(", ")),
                });
                continue;
            }
            let named = match p.name {
                PositionalOnlyUnnamed | PositionalOnlyNamed(_) => ty,
                NamedOnly(name) => {
                    format!("{name} => {ty}")
                }
                PositionalOrNamed(name) => match style {
                    NamePrintingStyle::IfNamedOnly => ty,
                    NamePrintingStyle::IfNotPositionalOnly => format!("[{name}=>]{ty}"),
                },
            };
            args.push(match p.cardinality {
                ArgumentCardinality::Required => named,
                ArgumentCardinality::Optional => format!("[{named}]"),
                ArgumentCardinality::Repeated => {
                    unreachable!("a repeated run is grouped above")
                }
            });
        }
        sql.render.apply(name, &args)
    }

    pub(super) fn differential_privacy_text(&self, name: &str) -> String {
        let args = self
            .params
            .iter()
            .map(|param| {
                let ty = param.ty.user_facing_name();
                let named = match param.name {
                    PositionalOnlyUnnamed | PositionalOnlyNamed(_) => ty,
                    NamedOnly(name) | PositionalOrNamed(name) => {
                        format!("{name} => {ty}")
                    }
                };
                match param.cardinality {
                    ArgumentCardinality::Required => named,
                    ArgumentCardinality::Optional => format!("[{named}]"),
                    ArgumentCardinality::Repeated => format!("[{named}, ...]"),
                }
            })
            .collect::<Vec<_>>();
        let call = if name == "COUNT(*)" {
            if args.is_empty() {
                name.to_string()
            } else {
                format!("COUNT(*, {})", args.join(", "))
            }
        } else {
            format!("{name}({})", args.join(", "))
        };
        format!("{call} -> {}", self.ret.user_facing_name())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Render {
    Call,
    Infix,
    PreUnary(&'static str),
    PostUnary(&'static str),
    Extract(Option<&'static str>),
    Between,
    DateAddOrSub,
    GenerateChronoArray,
}

impl Render {
    fn apply(self, name: &str, args: &[String]) -> String {
        match self {
            Render::Call => format!("{name}({})", args.join(", ")),
            Render::Infix => {
                let mut out = String::new();
                for text in args {
                    if !out.is_empty() {
                        let _ = write!(out, " {} ", name.to_upper());
                    }
                    if text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                        out.push_str(text);
                    } else {
                        let _ = write!(out, "({text})");
                    }
                }
                out
            }
            Render::PreUnary(display) => format!("{display}({})", args[0]),
            Render::PostUnary(display) => format!("({}){display}", args[0]),
            Render::Between => format!("({}) BETWEEN ({}) AND ({})", args[0], args[1], args[2]),
            Render::DateAddOrSub => {
                format!("{name}({}, INTERVAL {} {})", args[0], args[1], args[2])
            }
            Render::GenerateChronoArray => {
                let mut out = format!("{name}({}, {}", args[0], args[1]);
                if args.len() == 4 {
                    if let (Some(value), Some(part)) = (
                        args[2].strip_prefix('[').and_then(|s| s.strip_suffix(']')),
                        args[3].strip_prefix('[').and_then(|s| s.strip_suffix(']')),
                    ) {
                        let _ = write!(out, ", [INTERVAL {value} {part}]");
                    } else {
                        let _ = write!(out, ", INTERVAL {} {}", args[2], args[3]);
                    }
                }
                out.push(')');
                out
            }
            Render::Extract(explicit) => {
                format!("EXTRACT({})", extract_argument_text(explicit, args, true))
            }
        }
    }
}

pub(super) fn extract_argument_text(
    explicit: Option<&'static str>,
    names: &[String],
    bracketed: bool,
) -> String {
    if names.is_empty() {
        return "Must provide at least 1 argument".to_string();
    }
    let source = &names[0];
    let (date_part, time_zone) = match explicit {
        None => (names.get(1).cloned().unwrap_or_default(), names.get(2)),
        Some(name) => (name.to_string(), names.get(1)),
    };
    let mut out = format!("{date_part} FROM {source}");
    if let Some(zone) = time_zone {
        let (open, close) = if bracketed { ("[", "]") } else { ("", "") };
        let _ = write!(out, " {open}AT TIME ZONE {zone}{close}");
    }
    out
}

/// How errors print a builtin's name, its signatures, and a call that matches none.
#[derive(Clone, Copy)]
pub(super) struct Sql {
    /// The function group, printed as `GROUP:NAME`.
    pub(super) group: Option<&'static str>,
    /// `None` prints the registered name.
    name: Option<&'static str>,
    operator: bool,
    pub(super) render: Render,
    pub(super) no_match: NoMatch,
}

pub(super) const CALL: Sql = Sql {
    group: None,
    name: None,
    operator: false,
    render: Render::Call,
    no_match: NoMatch::NewLine,
};

pub(super) const BIGQUERY_GROUP: &str = "BigQueryGoogleSQL";

pub(super) const BIGQUERY_CALL: Sql = Sql {
    group: Some(BIGQUERY_GROUP),
    ..CALL
};

pub(super) const DREMEL_CALL: Sql = Sql {
    group: Some("DremelGoogleSQL"),
    ..CALL
};

pub(super) const OPERATOR: Sql = Sql {
    operator: true,
    ..CALL
};

pub(super) const INFIX: Sql = OPERATOR.render(Render::Infix);

pub(super) const DIFFERENTIAL_PRIVACY: Sql = OPERATOR.no_match(NoMatch::DifferentialPrivacy);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum NoMatch {
    NewLine,
    DifferentialPrivacy,
    Inline,
    FirstAgainstTheRest(Option<&'static str>),
    InlineOverAnArray(Option<&'static str>),
    Subscript,
}

impl Sql {
    pub(super) const fn named(self, name: &'static str) -> Self {
        Sql {
            name: Some(name),
            ..self
        }
    }

    pub(super) const fn render(self, render: Render) -> Self {
        Sql { render, ..self }
    }

    pub(super) const fn no_match(self, no_match: NoMatch) -> Self {
        Sql { no_match, ..self }
    }

    pub(super) fn sql_name(&self, registered: &str) -> String {
        let name = self.signature_sql_name(registered);
        match self.group {
            Some(group) => format!("{}:{name}", group.to_upper()),
            None => name,
        }
    }

    /// The name without its group, as the signatures an error lists print it.
    pub(super) fn signature_sql_name(&self, registered: &str) -> String {
        match (self.name, registered.strip_prefix('$')) {
            (Some(name), _) => name.to_upper(),
            (None, Some(internal)) => internal.replace('_', " ").to_upper(),
            (None, None) => registered.to_upper(),
        }
    }

    pub(super) fn qualifier(&self, kind: FunctionKind) -> &'static str {
        match (kind, self.operator) {
            (FunctionKind::Scalar, false) => "function",
            (FunctionKind::Scalar, true) => "operator",
            (FunctionKind::Aggregate, false) => "aggregate function",
            (FunctionKind::Aggregate, true) => "aggregate operator",
            (FunctionKind::Analytic, false) => "analytic function",
            (FunctionKind::Analytic, true) => "analytic operator",
        }
    }
}

/// A signature: `sig!([String, Int64] -> String)` takes two required parameters; otherwise each
/// parameter is a [`Param`], as in `sig!([req(String), opt(Int64)] -> String)`. A
/// [`Constraint`] may follow the result type.
macro_rules! sig {
    ([$($param:ident),+] -> $($rest:tt)*) => { sig!([$(req($param)),+] -> $($rest)*) };
    ([$($param:expr),* $(,)?] -> $ret:ident $(, $constraint:ident $(($($arg:tt)*))?)?) => {{
        use $crate::analyzer::functions::argument_type::BuiltinArgumentType::*;
        Signature::new(const { &[$($param),*] }, $ret)
            $(.constrained(Constraint::$constraint $(($($arg)*))?))?
    }};
}
pub(super) use sig;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::Span;

    #[test]
    fn sparse_named_slots_retain_formal_indices_and_canonical_order() {
        static SIGNATURE: Signature = sig!([
            req(String),
            named_opt(Bool, "first"),
            named_opt(Int64, "second"),
            named_opt(Bytes, "third"),
        ] -> Bool);
        let named = NamedCall::as_written(&[
            None,
            Some(super::super::named::WrittenName {
                name: "third",
                span: Span::new(20, 25),
            }),
            Some(super::super::named::WrittenName {
                name: "second",
                span: Span::new(35, 41),
            }),
        ]);
        let mut slots = SIGNATURE
            .lay_out(3, Explain::Yes, CallInput::WRITTEN.with_named(&named))
            .unwrap();
        assert_eq!(slots.param(1).unwrap().argument_name(), Some("third"));
        assert_eq!(slots.canonicalize(), Some(vec![0, 2, 1]));
        assert_eq!(slots.first_argument(1), None);
        assert_eq!(slots.first_argument(2), Some(1));
        assert_eq!(slots.first_argument(3), Some(2));
    }

    #[test]
    fn each_signature_checks_its_own_required_named_slots() {
        static SIGNATURE: Signature = sig!([
            pos_or_named(String, "input").required(),
            pos_or_named(ArrayString, "categories").required(),
            named_opt(String, "endpoint"),
        ] -> String);
        let named = NamedCall::as_written(&[
            Some(super::super::named::WrittenName {
                name: "input",
                span: Span::new(5, 10),
            }),
            Some(super::super::named::WrittenName {
                name: "endpoint",
                span: Span::new(20, 28),
            }),
        ]);
        let result = SIGNATURE.lay_out(2, Explain::Yes, CallInput::WRITTEN.with_named(&named));
        assert_eq!(
            result.err().as_deref(),
            Some("Required named argument `categories` is not provided")
        );
    }
}

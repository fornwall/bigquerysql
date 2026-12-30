use crate::analyzer::types::is_string_literal;
use crate::ascii::AsciiCase as _;
use crate::error::plural;
use crate::function::{ArgumentCardinality, FunctionKind};
use crate::resolved as r;
use crate::types::Type;

use super::argument_type::{BuiltinArgumentType, Templated};
use super::constraint::ArgConstraint;
use super::named::{ArgumentName, position_of_name};
use std::borrow::Cow;
use std::fmt::Write as _;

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

/// How the SQL gives a call its arguments.
#[derive(Default)]
pub(crate) struct CallInput<'a> {
    /// Whether errors tell that the first argument is the expression a chained call follows.
    pub(crate) chained: bool,
    /// The name of each argument that has one; empty when none does.
    pub(crate) names: Vec<Option<ArgumentName<'a>>>,
}

impl<'a> CallInput<'a> {
    pub(crate) fn name(&self, argument: usize) -> Option<ArgumentName<'a>> {
        *self.names.get(argument)?
    }

    pub(crate) fn argument_count_note(&self) -> &'static str {
        if self.chained {
            " (including chained function call input)"
        } else {
            ""
        }
    }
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
    pub(super) name: Option<&'static str>,
    /// Whether only errors use the name.
    positional_only: bool,
    /// Whether a call must give the name.
    named_only: bool,
    pub(super) concat_coercible: bool,
    pub(super) constraint: Option<&'static ArgConstraint>,
    pub(super) default: Option<&'static DefaultArgument>,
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
        r::Expr::literal(value, ty)
    }
}

impl Param {
    const fn new(
        ty: BuiltinArgumentType,
        cardinality: ArgumentCardinality,
        name: Option<&'static str>,
    ) -> Self {
        Param {
            ty,
            cardinality,
            name,
            positional_only: false,
            named_only: false,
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

    pub(super) const fn default(self, default: &'static DefaultArgument) -> Self {
        Param {
            default: Some(default),
            ..self
        }
    }

    /// The name that a call can give the argument by.
    pub(super) fn callable_name(self) -> Option<&'static str> {
        self.name.filter(|_| !self.positional_only)
    }
}

/// A required parameter.
pub(super) const fn req(ty: BuiltinArgumentType) -> Param {
    Param::new(ty, ArgumentCardinality::Required, None)
}

/// An optional parameter.
pub(super) const fn opt(ty: BuiltinArgumentType) -> Param {
    Param::new(ty, ArgumentCardinality::Optional, None)
}

/// A repeated parameter.
pub(super) const fn rep(ty: BuiltinArgumentType) -> Param {
    Param::new(ty, ArgumentCardinality::Repeated, None)
}

/// An optional parameter a call gives by name only.
pub(super) const fn named_opt(ty: BuiltinArgumentType, name: &'static str) -> Param {
    Param {
        named_only: true,
        ..Param::new(ty, ArgumentCardinality::Optional, Some(name))
    }
}

/// A required parameter whose name only errors use.
pub(super) const fn pos_named(ty: BuiltinArgumentType, name: &'static str) -> Param {
    Param {
        positional_only: true,
        ..Param::new(ty, ArgumentCardinality::Required, Some(name))
    }
}

/// An optional parameter a call gives by position or by name.
pub(super) const fn pos_or_named(ty: BuiltinArgumentType, name: &'static str) -> Param {
    Param::new(ty, ArgumentCardinality::Optional, Some(name))
}

/// One way to call a builtin: its parameters, the repeated ones together and the optional ones last.
#[derive(Clone, Copy)]
pub(super) struct Signature {
    pub(super) params: &'static [Param],
    pub(super) constraint: Option<SignatureConstraint>,
    /// The templated types the parameters and result name, one bit each.
    templates: u16,
    pub(super) ret: BuiltinArgumentType,
    required: u8,
    repeated: u8,
    /// How many parameters precede the repeated ones.
    leading: u8,
}

impl Signature {
    /// A signature with a `NUMERIC` or `BIGNUMERIC` parameter takes only calls with an argument of
    /// that type, unless [`constrained`](Self::constrained) says otherwise.
    pub(super) const fn new(params: &'static [Param], ret: BuiltinArgumentType) -> Self {
        let mut signature = Signature {
            params,
            constraint: None,
            templates: ret.templates(),
            ret,
            required: 0,
            repeated: 0,
            leading: 0,
        };
        let mut at = 0;
        while at < params.len() {
            let param = &params[at];
            signature.templates |= param.ty.templates();
            match param.ty {
                BuiltinArgumentType::Numeric => {
                    signature.constraint = Some(SignatureConstraint::Numeric);
                }
                BuiltinArgumentType::BigNumeric => {
                    signature.constraint = Some(SignatureConstraint::BigNumeric);
                }
                _ => {}
            }
            let in_order = match param.cardinality {
                ArgumentCardinality::Required => {
                    signature.required += 1;
                    if signature.repeated == 0 {
                        signature.leading += 1;
                    }
                    (signature.required + signature.repeated) as usize == at + 1
                }
                ArgumentCardinality::Repeated => {
                    signature.repeated += 1;
                    (signature.leading + signature.repeated) as usize == at + 1
                }
                ArgumentCardinality::Optional => true,
            };
            assert!(
                in_order,
                "repeated parameters are together and optional ones are last"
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

    pub(super) const fn constrained(self, constraint: SignatureConstraint) -> Self {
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

    /// The kinds that a parameter or the result names, itself or as an array, range or measure
    /// of it, each after the element it is built from.
    pub(super) fn templated_kinds(&self) -> impl Iterator<Item = Templated> {
        Templated::of_bits(self.templates)
    }

    pub(super) fn is_templated(&self) -> bool {
        self.templates != 0
    }

    /// How often `arguments` arguments repeat the repeated parameters.
    fn repetitions(&self, arguments: usize) -> usize {
        if self.repeated == 0 {
            return 0;
        }
        arguments
            .saturating_sub(self.required() + self.optional())
            .div_ceil(self.repeated())
    }

    /// How many of `arguments` arguments the required and the repeated parameters take.
    pub(super) fn repeated_end(&self, arguments: usize) -> usize {
        self.required() + self.repeated() * self.repetitions(arguments)
    }

    /// Whether the number of required, repeated and optional parameters allows for `arguments`
    /// arguments.
    pub(super) fn takes(&self, arguments: usize) -> bool {
        (self.required()..=self.repeated_end(arguments) + self.optional()).contains(&arguments)
    }
}

/// What a signature requires of its arguments together, besides their types.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SignatureConstraint {
    FloatingPoint,
    Numeric,
    BigNumeric,
    AllArgumentsNumericOrBigNumeric,
    LastArgumentNumericOrBigNumeric,
    Interval,
    NoStringLiterals,
    /// No string literal or string query parameter for a parameter of another type.
    NoStringCoercion,
}

impl SignatureConstraint {
    /// Checks the arguments; the error is why they do not match the signature.
    pub(super) fn check(
        self,
        layout: &ArgumentLayout,
        args: &[r::Expr],
        explain: Explain,
    ) -> std::result::Result<(), String> {
        let any = |ty: Type| args.iter().any(|arg| *arg.ty() == ty);
        let is_decimal = |arg: &r::Expr| matches!(arg.ty(), Type::Numeric | Type::BigNumeric);
        let no_string =
            |what: &str, refuses: &dyn Fn(&Param, &r::Expr) -> bool| {
                let refused = |(index, param, arg)| refuses(param, arg).then_some(index);
                match layout.arguments(args).find_map(refused) {
                    Some(index) => Err(explain
                        .say(|| format!("Argument {}: no {what} can be provided", index + 1))),
                    None => Ok(()),
                }
            };
        let (holds, reason) = match self {
            SignatureConstraint::FloatingPoint => (
                any(Type::Float64),
                "At least one argument must have a floating point type",
            ),
            SignatureConstraint::Numeric => (
                any(Type::Numeric),
                "At least one argument must have NUMERIC type",
            ),
            SignatureConstraint::BigNumeric => (
                any(Type::BigNumeric),
                "At least one argument must have BigNumeric type",
            ),
            SignatureConstraint::AllArgumentsNumericOrBigNumeric => (
                args.iter().all(is_decimal),
                "All arguments must have NUMERIC or BIGNUMERIC type",
            ),
            SignatureConstraint::LastArgumentNumericOrBigNumeric => (
                args.last().is_some_and(is_decimal),
                "Last argument must have NUMERIC or BIGNUMERIC type",
            ),
            SignatureConstraint::Interval => (
                any(Type::Interval),
                "At least one argument must have INTERVAL type",
            ),
            SignatureConstraint::NoStringLiterals => {
                return no_string("string literal", &|_, arg| is_string_literal(arg));
            }
            SignatureConstraint::NoStringCoercion => {
                return no_string("literal or query parameter string", &|param, arg| {
                    let is_parameter = matches!(arg, r::Expr::Parameter { .. });
                    param.ty != BuiltinArgumentType::String
                        && *arg.ty() == Type::String
                        && (is_parameter || is_string_literal(arg))
                });
            }
        };
        if holds {
            Ok(())
        } else {
            Err(explain.say(|| reason.to_owned()))
        }
    }
}

/// What each parameter of a call takes.
pub(super) struct ArgumentLayout {
    pub(super) signature: &'static Signature,
    /// The parameter in each place, in the order of the parameters, with the position in the SQL
    /// of the argument it takes; `None` is for its default.
    places: Cow<'static, [(usize, Option<usize>)]>,
}

/// The places of arguments that follow the order of the parameters, one for each.
const IN_ORDER: [(usize, Option<usize>); 4] =
    [(0, Some(0)), (1, Some(1)), (2, Some(2)), (3, Some(3))];

impl ArgumentLayout {
    pub(super) fn param(&self, place: usize) -> Option<&'static Param> {
        Some(&self.signature.params[self.places.get(place)?.0])
    }

    /// The position, in the SQL, of the argument in `place`; `None` for a default.
    pub(super) fn argument(&self, place: usize) -> Option<usize> {
        self.places.get(place)?.1
    }

    /// The places of the parameter at `param`, of which one that repeats can have several.
    pub(super) fn places_of(&self, param: usize) -> impl Iterator<Item = usize> + Clone {
        let places = self.places.iter().enumerate();
        places.filter_map(move |(place, (filled, _))| (*filled == param).then_some(place))
    }

    /// The arguments of `args` with their positions there and their parameters.
    pub(super) fn arguments<'a>(
        &'a self,
        args: &'a [r::Expr],
    ) -> impl Iterator<Item = (usize, &'static Param, &'a r::Expr)> + Clone {
        self.places.iter().filter_map(|&(param, argument)| {
            let argument = argument?;
            Some((argument, &self.signature.params[param], &args[argument]))
        })
    }

    /// Gives a place to each default of a parameter the call leaves out.
    pub(super) fn add_defaults(&mut self) {
        for (index, param) in self.signature.params.iter().enumerate() {
            if param.default.is_some() && self.places_of(index).next().is_none() {
                let place = self.places.partition_point(|(filled, _)| *filled < index);
                self.places.to_mut().insert(place, (index, None));
            }
        }
    }

    /// The expression in each place, `args` in the order of the SQL.
    pub(super) fn bind(&self, args: Vec<r::Expr>) -> Vec<r::Expr> {
        let mut places = self.places.iter().enumerate();
        if places.all(|(place, (_, argument))| *argument == Some(place)) {
            return args;
        }
        let mut args: Vec<_> = args.into_iter().map(Some).collect();
        let default = |param: usize| self.signature.params[param].default;
        (self.places.iter())
            .map(|(param, argument)| match argument {
                Some(argument) => args[*argument]
                    .take()
                    .expect("a place has its own argument"),
                None => default(*param).expect("the place takes a default").expr(),
            })
            .collect()
    }
}

pub(crate) fn requires_at_least(required: usize, found: usize, counted: &str) -> String {
    format!(
        "Signature requires at least {required} argument{}, found {found} argument{}{counted}",
        plural(required),
        plural(found)
    )
}

pub(crate) fn accepts_at_most(accepted: usize, found: usize, counted: &str) -> String {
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
        input: &CallInput<'_>,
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
        let one_for_each = n == self.params.len() && repetitions * repeated == repeated;
        if one_for_each
            && let Some(places) = IN_ORDER.get(..n)
            && input.names.is_empty()
            && !self.params.iter().any(|param| param.named_only)
        {
            return Ok(ArgumentLayout {
                signature: self,
                places: Cow::Borrowed(places),
            });
        }
        // Arguments before this position have no names, and those after it do.
        let positional = input.names.iter().position(Option::is_some).unwrap_or(n);
        let run = usize::from(self.leading)..usize::from(self.leading) + repeated;
        let params = (0..run.start)
            .chain((0..repetitions).flat_map(|_| run.clone()))
            .chain(run.end..self.params.len());
        let mut places = Vec::with_capacity(n);
        for (place, index) in params.enumerate() {
            let param = &self.params[index];
            let declared = param.callable_name();
            let by_name = declared.and_then(|declared| {
                let names = input.names.iter().map(|name| name.map(|name| name.name));
                position_of_name(names, declared)
            });
            if place < positional {
                if let Some(declared) = declared
                    && by_name.is_some()
                {
                    return Err(explain
                        .say(|| super::named::duplicates_positional_argument(declared, place)));
                }
                if let Some(name) = declared.filter(|_| param.named_only) {
                    return Err(explain.say(|| super::named::requires_argument_name(name, place)));
                }
                places.push((index, Some(place)));
            } else if by_name.is_some() {
                places.push((index, by_name));
            } else if param.cardinality == ArgumentCardinality::Required {
                return Err(explain
                    .say(|| super::named::required_argument_is_not_provided(param.name, place)));
            }
        }
        debug_assert_eq!(places.len(), n, "every argument has a place");
        Ok(ArgumentLayout {
            signature: self,
            places: Cow::Owned(places),
        })
    }

    /// The first parameter that takes no expression.
    pub(super) fn special_argument(&self) -> Option<(usize, SpecialArgument)> {
        use BuiltinArgumentType::{DatePart, Int64, NormalizeMode};
        let takes_none = |param: &Param| matches!(param.ty, DatePart | NormalizeMode);
        let at = self.params.iter().position(takes_none)?;
        Some(match self.params[at].ty {
            NormalizeMode => (at, SpecialArgument::NormalizeMode),
            _ if at > 0 && self.params[at - 1].ty == Int64 => (at - 1, SpecialArgument::Interval),
            _ => (at, SpecialArgument::DatePart),
        })
    }

    /// The signature as errors list it; `by_name` shows the names a call may give arguments by.
    pub(super) fn user_facing_text(&self, sql: &Sql, name: &str, by_name: bool) -> String {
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
            let mut ty = p.ty.user_facing_name();
            if p.ty == BuiltinArgumentType::Int64
                && let Some(part) = params.next_if(|next| next.ty == BuiltinArgumentType::DatePart)
            {
                ty = format!("INTERVAL {ty} {}", part.ty.user_facing_name());
            }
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
                Some(name) if p.named_only => format!("{name} => {ty}"),
                Some(name) if by_name && !p.positional_only => format!("[{name}=>]{ty}"),
                _ => ty,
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
                let named = match param.callable_name() {
                    Some(name) => format!("{name} => {ty}"),
                    None => ty,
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

/// An argument that is not an expression.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SpecialArgument {
    DatePart,
    /// `INTERVAL value part`, which fills two parameters.
    Interval,
    NormalizeMode,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Render {
    Call,
    Infix,
    PreUnary(&'static str),
    PostUnary(&'static str),
    Extract(Option<&'static str>),
    Between,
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

pub(super) const BIGQUERY_CALL: Sql = Sql {
    group: Some("BigQueryGoogleSQL"),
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
    Case,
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

/// Signatures, as in `signatures!([String, opt(Int64)] -> String; [Bytes] -> Bytes)`: a type
/// alone is a required parameter, and any other parameter calls a function that makes a [`Param`].
/// A [`SignatureConstraint`] may follow the result type. A name stands for a list of signatures.
macro_rules! signatures {
    ($shared:ident) => { $shared };
    ($params:ident -> $ret:ident) => { &[Signature::new($params, BuiltinArgumentType::$ret)] };
    ($([$(
        $param:ident $(($($arg:tt)*) $(.$modifier:ident($($value:tt)*))*)?
    ),* $(,)?] -> $ret:ident $(, $constraint:ident)?);*) => {{
        #[allow(unused_imports, reason = "a list of no signatures names no type")]
        use $crate::analyzer::functions::argument_type::BuiltinArgumentType::*;
        &[$(
            Signature::new(
                const { &[$(signatures!(
                    @param $param $(($($arg)*) $(.$modifier($($value)*))*)?
                )),*] },
                $ret,
            )
            $(.constrained($crate::analyzer::functions::signature::SignatureConstraint::$constraint))?
        ),*]
    }};
    (@param $ty:ident) => { req($ty) };
    (@param $($param:tt)*) => { $($param)* };
}
pub(super) use signatures;

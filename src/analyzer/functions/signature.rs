use crate::analyzer::types::is_string_literal;
use crate::error::plural;
use crate::function::{
    ArgumentCardinality, BuiltinArgumentNameKind, BuiltinArgumentType, FunctionKind,
};
use crate::resolved as r;
use crate::types::Type;

use super::constraint::ArgConstraint;
use super::named::NamedCall;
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
    pub(super) slot: BuiltinArgumentType,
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
    pub(super) fn is_optional(self) -> bool {
        self.cardinality == ArgumentCardinality::Optional
    }

    pub(super) fn is_repeated(self) -> bool {
        self.cardinality == ArgumentCardinality::Repeated
    }

    pub(super) fn argument_name(self) -> Option<&'static str> {
        match self.name {
            BuiltinArgumentNameKind::PositionalOnlyUnnamed => None,
            BuiltinArgumentNameKind::PositionalOnlyNamed(name)
            | BuiltinArgumentNameKind::NamedOnly(name)
            | BuiltinArgumentNameKind::PositionalOrNamed(name) => Some(name),
        }
    }

    pub(super) fn named_argument_name(self) -> Option<&'static str> {
        match self.name {
            BuiltinArgumentNameKind::PositionalOnlyUnnamed
            | BuiltinArgumentNameKind::PositionalOnlyNamed(_) => None,
            BuiltinArgumentNameKind::NamedOnly(name)
            | BuiltinArgumentNameKind::PositionalOrNamed(name) => Some(name),
        }
    }
}

pub(super) const fn constrained(p: Param, constraint: &'static ArgConstraint) -> Param {
    Param {
        constraint: Some(constraint),
        ..p
    }
}

pub(super) const fn concat_coercible(p: Param) -> Param {
    Param {
        concat_coercible: true,
        ..p
    }
}

#[derive(Clone, Copy)]
pub(super) struct Signature {
    pub(super) params: &'static [Param],
    pub(super) ret: BuiltinArgumentType,
    pub(super) constraint: Option<Constraint>,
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
    NoLiteralOrParameterStringAtSecond,
    NoLiteralOrParameterStringAtFirst,
    NoLiteralOrParameterStringAtFirstOrSecond,
    NoLiteralOrParameterStringAtFirstOrThird,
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
            Constraint::NoLiteralOrParameterStringAtSecond => {
                no_literal_or_parameter_string(args, &[1], explain)
            }
            Constraint::NoLiteralOrParameterStringAtFirst => {
                no_literal_or_parameter_string(args, &[0], explain)
            }
            Constraint::NoLiteralOrParameterStringAtFirstOrSecond => {
                no_literal_or_parameter_string(args, &[0, 1], explain)
            }
            Constraint::NoLiteralOrParameterStringAtFirstOrThird => {
                no_literal_or_parameter_string(args, &[0, 2], explain)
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

#[derive(Clone, Copy)]
pub(super) struct Arity {
    pub(super) required: usize,
    pub(super) repeated: usize,
    pub(super) optional: usize,
}

impl Arity {
    pub(super) fn repetitions(self, arguments: usize) -> usize {
        if self.repeated == 0 {
            return 0;
        }
        arguments
            .saturating_sub(self.required + self.optional)
            .div_ceil(self.repeated)
    }
}

#[derive(Clone)]
pub(super) struct ExpandedSlots {
    required: usize,
    repeated: usize,
    repetitions: usize,
    optionals: usize,
    named_indices: Option<Vec<usize>>,
}

impl ExpandedSlots {
    pub(super) fn get(&self, signature: &'static Signature, index: usize) -> Option<Param> {
        signature.params.get(self.source_index(index)?).copied()
    }

    fn source_index(&self, index: usize) -> Option<usize> {
        if let Some(indices) = &self.named_indices {
            return indices.get(index).copied();
        }
        let repeated_end = self.required + self.repeated * self.repetitions;
        let source = if index < self.required {
            index
        } else if index < repeated_end {
            self.required + (index - self.required) % self.repeated
        } else if index < repeated_end + self.optionals {
            self.required + self.repeated + index - repeated_end
        } else {
            return None;
        };
        Some(source)
    }

    pub(super) fn first_argument(&self, param: usize) -> Option<usize> {
        (0..self.required + self.repeated * self.repetitions + self.optionals)
            .find(|index| self.source_index(*index) == Some(param))
    }

    pub(super) fn repetitions(&self) -> usize {
        self.repetitions
    }

    pub(super) fn validate_positional(
        &self,
        signature: &'static Signature,
        explain: Explain,
    ) -> std::result::Result<(), String> {
        for index in 0..self.required + self.repeated * self.repetitions + self.optionals {
            let param = self
                .get(signature, index)
                .expect("each argument has a formal slot");
            if let BuiltinArgumentNameKind::NamedOnly(name) = param.name {
                return Err(explain.say(|| super::named::requires_argument_name(name, index)));
            }
        }
        Ok(())
    }

    pub(super) fn append_optional(&mut self, formal: usize) {
        let count = self.required + self.repeated * self.repetitions + self.optionals;
        if self.named_indices.is_none() {
            self.named_indices = Some(
                (0..count)
                    .map(|index| self.source_index(index).unwrap())
                    .collect(),
            );
        }
        self.named_indices.as_mut().unwrap().push(formal);
        self.optionals += 1;
    }

    pub(super) fn canonicalize(&mut self) -> Option<Vec<usize>> {
        self.named_indices.as_ref()?;
        let count = self.required + self.repeated * self.repetitions + self.optionals;
        let mut occurrences = vec![0; self.required + self.repeated + self.optionals];
        let mut keys = Vec::with_capacity(count);
        for index in 0..count {
            let param = self
                .source_index(index)
                .expect("every argument has a formal slot");
            let key = if param < self.required {
                param
            } else if param < self.required + self.repeated {
                let occurrence = &mut occurrences[param];
                let key = self.required + *occurrence * self.repeated + param - self.required;
                *occurrence += 1;
                key
            } else {
                self.required + self.repeated * self.repetitions + param
                    - self.required
                    - self.repeated
            };
            keys.push(key);
        }
        let mut order = (0..count).collect::<Vec<_>>();
        order.sort_by_key(|index| keys[*index]);
        if order.iter().copied().eq(0..count) {
            return None;
        }
        let indices = order
            .iter()
            .map(|index| self.source_index(*index).unwrap())
            .collect();
        self.named_indices = Some(indices);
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
    pub(super) fn arity(&self) -> Arity {
        let count =
            |c: ArgumentCardinality| self.params.iter().filter(|p| p.cardinality == c).count();
        Arity {
            required: count(ArgumentCardinality::Required),
            repeated: count(ArgumentCardinality::Repeated),
            optional: count(ArgumentCardinality::Optional),
        }
    }

    pub(super) fn expand(
        &'static self,
        n: usize,
        explain: Explain,
        input: CallInput,
    ) -> std::result::Result<ExpandedSlots, String> {
        let arity = self.arity();
        let Arity {
            required,
            repeated,
            optional,
        } = arity;
        let counted = input.argument_count_note();
        let repetitions = arity.repetitions(n);
        if required != n {
            if required > n {
                return Err(explain.say(|| requires_at_least(required, n, counted)));
            }
            if repeated == 0 && n > self.params.len() {
                return Err(explain.say(|| accepts_at_most(self.params.len(), n, counted)));
            }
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
            let remainder = n - consumed;
            if remainder > optional {
                return Err(explain.say(|| {
                    format!(
                        "{remainder} optional argument{} provided while signature has at most \
                         {optional} optional argument{}",
                        plural(remainder),
                        plural(optional)
                    )
                }));
            }
        }
        let optionals = n - required - repetitions * repeated;
        let mut slots = ExpandedSlots {
            required,
            repeated,
            repetitions,
            optionals,
            named_indices: None,
        };
        let Some(named) = input.named().filter(|named| named.any_written_by_name()) else {
            return Ok(slots);
        };
        let mut mapped = Vec::with_capacity(n);
        for index in 0..n {
            let written_name = named.slot_name(index);
            let formal = written_name
                .and_then(|name| {
                    self.params.iter().position(|param| {
                        param
                            .named_argument_name()
                            .is_some_and(|declared| declared.eq_ignore_ascii_case(name))
                    })
                })
                .unwrap_or_else(|| {
                    slots
                        .source_index(index)
                        .expect("an expanded slot covers every argument")
                });
            let param = self.params[formal];
            if !named.is_bound() {
                if written_name.is_none()
                    && let BuiltinArgumentNameKind::NamedOnly(name) = param.name
                {
                    return Err(explain.say(|| super::named::requires_argument_name(name, index)));
                }
                if written_name.is_some() && mapped.contains(&formal) && !param.is_repeated() {
                    return Err(explain.say(|| {
                        super::named::duplicates_positional_argument(
                            param
                                .named_argument_name()
                                .expect("a named argument has a declared name"),
                            formal,
                        )
                    }));
                }
            }
            mapped.push(formal);
        }
        if !named.is_bound() {
            for (index, param) in self.params.iter().enumerate() {
                if param.cardinality == ArgumentCardinality::Required && !mapped.contains(&index) {
                    return Err(explain.say(|| {
                        super::named::required_argument_is_not_provided(
                            param.named_argument_name(),
                            index,
                        )
                    }));
                }
            }
        }
        slots.named_indices = Some(mapped);
        Ok(slots)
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
                .map(|p| p.slot.user_facing_name())
                .collect();
            return sql.render.apply(name, &raw);
        }
        let mut args: Vec<String> = Vec::with_capacity(self.params.len());
        let mut params = self.params.iter().peekable();
        while let Some(p) = params.next() {
            let ty = p.slot.user_facing_name();
            if p.cardinality == ArgumentCardinality::Repeated {
                let mut group = vec![ty];
                while params
                    .peek()
                    .is_some_and(|next| next.cardinality == ArgumentCardinality::Repeated)
                {
                    let next = params.next().expect("the peek above found one");
                    group.push(next.slot.user_facing_name());
                }
                args.push(match group.len() {
                    1 => format!("[{}, ...]", group[0]),
                    _ => format!("[[{}], ...]", group.join(", ")),
                });
                continue;
            }
            let named = match p.name {
                BuiltinArgumentNameKind::PositionalOnlyUnnamed
                | BuiltinArgumentNameKind::PositionalOnlyNamed(_) => ty,
                BuiltinArgumentNameKind::NamedOnly(name) => {
                    format!("{name} => {ty}")
                }
                BuiltinArgumentNameKind::PositionalOrNamed(name) => match style {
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
                let ty = param.slot.user_facing_name();
                let named = match param.name {
                    BuiltinArgumentNameKind::PositionalOnlyUnnamed
                    | BuiltinArgumentNameKind::PositionalOnlyNamed(_) => ty,
                    BuiltinArgumentNameKind::NamedOnly(name)
                    | BuiltinArgumentNameKind::PositionalOrNamed(name) => {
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

    pub(super) fn disabled(&self) -> bool {
        !self.ret.is_supported() || self.params.iter().any(|p| !p.slot.is_supported())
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
                        let _ = write!(out, " {} ", name.to_ascii_uppercase());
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

#[derive(Clone, Copy)]
pub(super) struct Sql {
    pub(super) name: Option<&'static str>,
    pub(super) operator: bool,
    pub(super) render: Render,
    pub(super) no_match: NoMatch,
    pub(super) hide_signatures: bool,
}

pub(super) const CALL: Sql = Sql {
    name: None,
    operator: false,
    render: Render::Call,
    no_match: NoMatch::NewLine,
    hide_signatures: false,
};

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
    pub(super) fn sql_name(&self, registered: &str) -> String {
        let mut name = match self.name {
            Some(name) => name.to_string(),
            None => match registered.strip_prefix('$') {
                Some(internal) => internal.replace('_', " "),
                None => registered.to_string(),
            },
        };
        name.make_ascii_uppercase();
        name
    }

    pub(super) fn signature_sql_name(&self, registered: &str) -> String {
        let qualified = self.sql_name(registered);
        match qualified.rsplit_once(':') {
            Some((_, unqualified)) => unqualified.to_string(),
            None => qualified,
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

macro_rules! sig {
    ([$($p:expr),* $(,)?] -> $ret:ident) => {
        Signature {
            params: const { &[$($p),*] },
            ret: BuiltinArgumentType::$ret,
            constraint: None,
        }
    };
    ([$($p:expr),* $(,)?] -> $ret:ident, $c:ident) => {
        Signature {
            params: const { &[$($p),*] },
            ret: BuiltinArgumentType::$ret,
            constraint: Some(Constraint::$c),
        }
    };
}

macro_rules! positional_unnamed_param {
    ($slot:ident, $cardinality:ident) => {
        Param {
            slot: BuiltinArgumentType::$slot,
            cardinality: ArgumentCardinality::$cardinality,
            name: BuiltinArgumentNameKind::PositionalOnlyUnnamed,
            concat_coercible: false,
            constraint: None,
            default: None,
        }
    };
}

macro_rules! req {
    ($slot:ident) => {
        $crate::analyzer::functions::signature::positional_unnamed_param!($slot, Required)
    };
}

macro_rules! opt {
    ($slot:ident = $default:expr) => {
        Param {
            default: Some(DefaultArgument::$slot($default)),
            ..$crate::analyzer::functions::signature::opt!($slot)
        }
    };
    ($slot:ident) => {
        $crate::analyzer::functions::signature::positional_unnamed_param!($slot, Optional)
    };
}

macro_rules! rep {
    ($slot:ident) => {
        $crate::analyzer::functions::signature::positional_unnamed_param!($slot, Repeated)
    };
}

macro_rules! named_opt {
    ($slot:ident, $name:literal = $default:expr) => {
        Param {
            default: Some(DefaultArgument::$slot($default)),
            ..$crate::analyzer::functions::signature::named_opt!($slot, $name)
        }
    };
    ($slot:ident, $name:literal) => {
        Param {
            slot: BuiltinArgumentType::$slot,
            cardinality: ArgumentCardinality::Optional,
            name: BuiltinArgumentNameKind::NamedOnly($name),
            concat_coercible: false,
            constraint: None,
            default: None,
        }
    };
}

macro_rules! pos_named {
    ($slot:ident, $name:literal) => {
        Param {
            slot: BuiltinArgumentType::$slot,
            cardinality: ArgumentCardinality::Required,
            name: BuiltinArgumentNameKind::PositionalOnlyNamed($name),
            concat_coercible: false,
            constraint: None,
            default: None,
        }
    };
}

macro_rules! pos_or_named {
    ($slot:ident, $name:literal = $default:expr) => {
        Param {
            default: Some(DefaultArgument::$slot($default)),
            ..$crate::analyzer::functions::signature::pos_or_named!($slot, $name)
        }
    };
    ($slot:ident, $name:literal) => {
        Param {
            slot: BuiltinArgumentType::$slot,
            cardinality: ArgumentCardinality::Optional,
            name: BuiltinArgumentNameKind::PositionalOrNamed($name),
            concat_coercible: false,
            constraint: None,
            default: None,
        }
    };
}

pub(super) use {named_opt, opt, pos_named, pos_or_named, positional_unnamed_param, rep, req, sig};

#[cfg(test)]
mod tests {
    use super::super::slot::SlotKind;
    use super::*;
    use crate::error::Span;
    use crate::function::BuiltinFunction;
    use std::sync::Arc;

    #[test]
    fn sparse_named_slots_retain_formal_indices_and_canonical_order() {
        static SIGNATURE: Signature = sig!([
            req!(String),
            named_opt!(Bool, "first"),
            named_opt!(Int64, "second"),
            named_opt!(Bytes, "third"),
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
            .expand(3, Explain::Yes, CallInput::WRITTEN.with_named(&named))
            .unwrap();
        assert_eq!(
            slots.get(&SIGNATURE, 1).unwrap().argument_name(),
            Some("third")
        );
        assert_eq!(slots.canonicalize(), Some(vec![0, 2, 1]));
        assert_eq!(slots.first_argument(1), None);
        assert_eq!(slots.first_argument(2), Some(1));
        assert_eq!(slots.first_argument(3), Some(2));
    }

    #[test]
    fn each_signature_checks_its_own_required_named_slots() {
        static SIGNATURE: Signature = sig!([
            Param { cardinality: ArgumentCardinality::Required, ..pos_or_named!(String, "input") },
            Param { cardinality: ArgumentCardinality::Required, ..pos_or_named!(ArrayString, "categories") },
            named_opt!(String, "endpoint"),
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
        let result = SIGNATURE.expand(2, Explain::Yes, CallInput::WRITTEN.with_named(&named));
        assert_eq!(
            result.err().as_deref(),
            Some("Required named argument `categories` is not provided")
        );
    }

    fn cardinalities_are_ordered(params: &[Param]) -> bool {
        let rank = |cardinality| match cardinality {
            ArgumentCardinality::Required => 0,
            ArgumentCardinality::Repeated => 1,
            ArgumentCardinality::Optional => 2,
        };
        params
            .windows(2)
            .all(|pair| rank(pair[0].cardinality) <= rank(pair[1].cardinality))
    }

    #[test]
    fn required_then_repeated_then_optional_is_the_supported_cardinality_order() {
        assert!(cardinalities_are_ordered(&[]));
        assert!(cardinalities_are_ordered(&[
            req!(Int64),
            req!(String),
            rep!(Bool),
            rep!(Bytes),
            opt!(Date),
            opt!(Timestamp),
        ]));
        assert!(cardinalities_are_ordered(&[req!(Int64), opt!(String)]));
        assert!(cardinalities_are_ordered(&[
            rep!(Int64),
            rep!(Int64),
            opt!(String)
        ]));
        assert!(!cardinalities_are_ordered(&[rep!(Int64), req!(String)]));
        assert!(!cardinalities_are_ordered(&[opt!(Int64), req!(String)]));
        assert!(!cardinalities_are_ordered(&[opt!(Int64), rep!(String)]));
    }

    #[test]
    fn every_builtin_signature_uses_the_matchers_cardinality_order() {
        for builtin in BuiltinFunction::ALL {
            for (index, signature) in builtin.signatures().iter().enumerate() {
                let cardinalities: Vec<_> = signature
                    .params
                    .iter()
                    .map(|param| param.cardinality)
                    .collect();
                assert!(
                    cardinalities_are_ordered(signature.params),
                    "{} signature {index} declares {cardinalities:?}; argument binding requires \
                     every required slot before every repeated slot and every repeated slot \
                     before every optional slot",
                    builtin.name(),
                );
            }
        }
    }

    #[test]
    fn only_an_optional_parameter_declares_a_default() {
        for builtin in BuiltinFunction::ALL {
            for signature in builtin.signatures() {
                for param in signature.params {
                    if param.default.is_some() {
                        assert_eq!(
                            param.cardinality,
                            ArgumentCardinality::Optional,
                            "{}",
                            builtin.name()
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn concrete_composite_slots_reuse_their_type_payload() {
        for slot in [
            BuiltinArgumentType::ArrayGeography,
            BuiltinArgumentType::GeographyBoundingBox,
            BuiltinArgumentType::GeographyRegionStats,
            BuiltinArgumentType::StructKeysetChain,
            BuiltinArgumentType::StructDlpKeyChain,
            BuiltinArgumentType::ArrayTermCount,
            BuiltinArgumentType::ArrayIndexValue,
            BuiltinArgumentType::MlImageFloat64,
            BuiltinArgumentType::MlImageInt64,
            BuiltinArgumentType::ObjectRef,
            BuiltinArgumentType::ArrayObjectRef,
            BuiltinArgumentType::ArrayTfdvThreshold,
            BuiltinArgumentType::MlSparse,
            BuiltinArgumentType::AiGenerateString,
            BuiltinArgumentType::AiGenerateBool,
            BuiltinArgumentType::AiGenerateFloat64,
            BuiltinArgumentType::AiGenerateInt64,
            BuiltinArgumentType::AiTokenCount,
            BuiltinArgumentType::ObjectReadUrl,
            BuiltinArgumentType::ArrayObjectReadUrl,
            BuiltinArgumentType::AiEmbedding,
            BuiltinArgumentType::AiTranslateDetails,
            BuiltinArgumentType::ArrayString,
            BuiltinArgumentType::ArrayBytes,
            BuiltinArgumentType::ArrayInt64,
            BuiltinArgumentType::ArrayUint64,
            BuiltinArgumentType::ArrayFloat64,
            BuiltinArgumentType::ArrayNumeric,
            BuiltinArgumentType::ArrayBigNumeric,
            BuiltinArgumentType::ArrayJson,
            BuiltinArgumentType::ArrayDate,
            BuiltinArgumentType::ArrayTimestamp,
            BuiltinArgumentType::ArrayInterval,
            BuiltinArgumentType::ArraySparseInt64,
            BuiltinArgumentType::ArraySparseString,
            BuiltinArgumentType::StructInt64Pair,
            BuiltinArgumentType::StructUint64Pair,
            BuiltinArgumentType::StructFloat64Pair,
            BuiltinArgumentType::StructNumericPair,
            BuiltinArgumentType::DifferentialPrivacyCountDistinctContributionBoundingStrategy,
        ] {
            let (SlotKind::Concrete(first), SlotKind::Concrete(second)) =
                (slot.kind(), slot.kind())
            else {
                panic!("{slot:?} is a concrete composite slot")
            };
            let shared = match (&first, &second) {
                (Type::Array(first), Type::Array(second)) => Arc::ptr_eq(first, second),
                (Type::Struct(first), Type::Struct(second)) => Arc::ptr_eq(first, second),
                (Type::Enum(first), Type::Enum(second)) => Arc::ptr_eq(first, second),
                _ => false,
            };
            assert!(
                shared,
                "{slot:?} rebuilt its Arc-backed type payload on every signature match"
            );
        }
    }
}

use super::*;
use crate::encoding::literal::start_escaped;
use crate::encoding::temporal::{
    self, MICROS, MICROS_IN_DAY, MICROS_IN_SECOND, civil_seconds, normalized_zone_offset,
    render_date, render_datetime, render_time, render_timestamp,
};
use crate::encoding::{decimal, double, int64, interval, range};
use crate::resolved::Value as V;
use std::result::Result;

pub(super) fn literal_debug_string(value: &r::Value, ty: &Type) -> String {
    match value {
        V::Int64(value) => value.to_string(),
        V::Float64(value) => literal_double_debug_string(*value),
        V::Decimal(value) | V::Json(value) => value.clone(),
        V::Bool(value) => value.to_string(),
        V::String(value) => crate::encoding::literal::to_string_literal(value),
        V::Bytes(value) | V::Geography(value) => crate::encoding::literal::to_bytes_literal(value),
        V::Null => "NULL".to_owned(),
        V::Array(values) => {
            let Type::Array(element) = ty else {
                unreachable!("an array value carries its array type")
            };
            let values: Vec<_> = values
                .iter()
                .map(|value| literal_debug_string(value, element))
                .collect();
            format!("[{}]", values.join(", "))
        }
        V::Struct(values) => {
            let Type::Struct(fields) = ty else {
                unreachable!("a struct value carries its struct type")
            };
            let values: Vec<_> = values
                .iter()
                .zip(fields.iter())
                .map(|(value, field)| {
                    let value = literal_debug_string(value, &field.ty);
                    match &field.name {
                        Some(name) => format!("{name}:{value}"),
                        None => value,
                    }
                })
                .collect();
            format!("{{{}}}", values.join(", "))
        }
        V::Date(days) => render_date(*days),
        V::Timestamp(micros) | V::Datetime(micros) => render_datetime(*micros, ' '),
        V::Time(micros) => render_time(*micros),
        V::Interval(interval) => interval.to_string(),
        V::Range(range) => range.sql_text(0, 0),
        V::DatePart(part) => part.name().to_owned(),
        V::Enum(value) => match ty {
            Type::Enum(ty) => ty
                .find_name(*value)
                .map_or_else(|| value.to_string(), str::to_owned),
            _ => value.to_string(),
        },
    }
}

fn literal_double_debug_string(value: f64) -> String {
    if !value.is_finite() {
        return double::render(value);
    }
    if value == 0.0 || (1e-4..1e17).contains(&value.abs()) {
        return value.to_string();
    }
    let scientific = format!("{value:e}");
    let (mantissa, exponent) = scientific
        .split_once('e')
        .expect("scientific notation carries an exponent");
    let (sign, digits) = match exponent.strip_prefix('-') {
        Some(digits) => ('-', digits),
        None => ('+', exponent),
    };
    format!("{mantissa}e{sign}{digits:0>2}")
}

/// What converting a literal reads besides its value.
#[derive(Clone, Copy)]
pub(super) struct FoldEnv<'a> {
    default_time_zone: &'a crate::TimeZone,
    time_zone_offsets: Option<&'a dyn crate::TimeZoneOffsets>,
    undeclared: Option<&'a undeclared::UndeclaredParameterLog>,
    float_literals: Option<(&'a str, &'a float_literals::FloatLiterals)>,
    struct_field_spans: Option<&'a HashMap<usize, Vec<Span>>>,
}

impl<'a> FoldEnv<'a> {
    pub(super) fn new(
        default_time_zone: &'a crate::TimeZone,
        time_zone_offsets: Option<&'a dyn crate::TimeZoneOffsets>,
        undeclared: Option<&'a undeclared::UndeclaredParameterLog>,
        float_literals: Option<(&'a str, &'a float_literals::FloatLiterals)>,
    ) -> Self {
        FoldEnv {
            default_time_zone,
            time_zone_offsets,
            undeclared,
            float_literals,
            struct_field_spans: None,
        }
    }

    pub(super) fn with_struct_field_spans(self, spans: &'a HashMap<usize, Vec<Span>>) -> Self {
        FoldEnv {
            struct_field_spans: Some(spans),
            ..self
        }
    }

    pub(super) fn without_struct_field_spans(self) -> Self {
        FoldEnv {
            struct_field_spans: None,
            ..self
        }
    }

    pub(super) fn struct_field_span(self, at: Option<Span>, index: usize) -> Option<Span> {
        let at = at?;
        self.struct_field_spans
            .and_then(|spans| spans.get(&at.start)?.get(index).copied())
            .or(Some(at))
    }

    /// The source text of the float literal `id` names, with its sign.
    pub(super) fn float_literal_text(self, id: r::FloatLiteralId) -> Option<Cow<'a, str>> {
        let (sql, literals) = self.float_literals?;
        literals.text(sql, id)
    }

    pub(super) fn infer_undeclared_parameter(
        self,
        expr: &r::Expr,
        target: &Type,
    ) -> Option<r::Expr> {
        if expr.ty().equals(target) {
            return None;
        }
        self.assign_undeclared_parameter(expr, target)
    }

    pub(super) fn assign_undeclared_parameter(
        self,
        expr: &r::Expr,
        target: &Type,
    ) -> Option<r::Expr> {
        self.undeclared?.assign(expr, target)
    }

    fn offset(self, zone: &crate::TimeZone, moment: Moment) -> Result<i32, CastFailure> {
        let name = match zone {
            crate::TimeZone::Fixed(offset) => return Ok(*offset),
            crate::TimeZone::Named(name) => name,
        };
        let Some(offsets) = self.time_zone_offsets else {
            return Err(CastFailure::NeedsZoneOffsets(name.to_owned()));
        };
        let offset = match moment {
            Moment::Instant(seconds) => offsets.offset_at_instant(name, seconds),
            Moment::Civil(seconds) => offsets.pre_transition_offset_at_civil_second(name, seconds),
        };
        offset.ok_or(CastFailure::Invalid)
    }

    /// The default time zone's offset at a `TIMESTAMP`.
    fn default_offset(self, micros: i64) -> Result<i32, CastFailure> {
        let seconds = micros.div_euclid(MICROS_IN_SECOND);
        self.offset(self.default_time_zone, Moment::Instant(seconds))
    }
}

/// When to look up a zone's offset, in seconds since the epoch.
#[derive(Clone, Copy)]
enum Moment {
    Instant(i64),
    /// A date and time in the zone.
    Civil(i64),
}

/// Why converting a literal gives no value.
#[derive(Debug, PartialEq)]
pub(super) enum CastFailure {
    /// `CAST` fails, and `SAFE_CAST` gives NULL.
    Invalid,
    /// `CAST` fails, and `SAFE_CAST` gives this `STRUCT`, with NULL for each field that does
    /// not convert.
    InvalidFields(r::Value),
    /// This crate does not evaluate the conversion.
    Unfoldable,
    /// The conversion needs this named time zone's offsets, which the caller did not supply.
    NeedsZoneOffsets(String),
}

pub(super) fn cast_needs_zone_offsets(zone: &str, to: &Type) -> Error {
    needs_zone_offsets(&format!("a constant `CAST` to {to}"), zone)
}

pub(super) fn needs_zone_offsets(what: &str, zone: &str) -> Error {
    Error::unsupported(format!(
        "{what} in the time zone `{zone}` (a named zone needs time zone offsets from the caller, \
         and none were supplied; `UTC` and every fixed offset need none)"
    ))
}

pub(super) fn fold_cast(
    literal: &r::Expr,
    to: &Type,
    env: FoldEnv<'_>,
) -> Result<r::Value, CastFailure> {
    let r::Expr::Literal {
        value, ty: from, ..
    } = literal
    else {
        panic!("fold_cast requires a literal expression");
    };
    fold_value(value, from, to, env)
}

fn fold_value(
    value: &r::Value,
    from: &Type,
    to: &Type,
    env: FoldEnv<'_>,
) -> Result<r::Value, CastFailure> {
    use CastFailure::{Invalid, Unfoldable};

    if matches!(value, V::Null) || from.equivalent(to) {
        return Ok(value.clone());
    }
    Ok(match (value, to) {
        (V::Struct(values), Type::Struct(to)) if values.len() == to.len() => {
            return fold_struct(values, from, to, env);
        }
        (_, Type::String) => V::String(to_text(value, env)?),
        (V::String(text), _) => return parse_text(text, to, env),
        (V::Int64(v), Type::Bool) => V::Bool(*v != 0),
        (V::Int64(v), Type::Float64) => V::Float64(*v as f64),
        (V::Int64(v), Type::Numeric | Type::BigNumeric) => V::Decimal(v.to_string()),
        (V::Bool(v), Type::Int64) => V::Int64(i64::from(*v)),
        (V::Decimal(digits), Type::BigNumeric) => V::Decimal(digits.clone()),
        (V::Decimal(digits), Type::Numeric) => {
            V::Decimal(decimal::bignumeric_to_numeric(digits).ok_or(Invalid)?)
        }
        (V::Decimal(digits), Type::Float64) => V::Float64(digits.parse().map_err(|_| Invalid)?),
        (V::Decimal(digits), Type::Int64) => {
            V::Int64(decimal::to_int64(digits, decimal_kind(from)).ok_or(Invalid)?)
        }
        (V::Float64(v), Type::Numeric | Type::BigNumeric) => {
            V::Decimal(decimal::from_double(*v, decimal_kind(to)).ok_or(Invalid)?)
        }
        (V::Float64(v), Type::Int64) => {
            let rounded = v.round();
            if !(-9_223_372_036_854_775_808.0..9_223_372_036_854_775_808.0).contains(&rounded) {
                return Err(Invalid);
            }
            V::Int64(rounded as i64)
        }
        (V::Date(days), Type::Datetime) => V::Datetime(i64::from(*days) * MICROS_IN_DAY),
        (V::Date(days), Type::Timestamp) => {
            civil_to_timestamp(i64::from(*days) * MICROS_IN_DAY, env)?
        }
        (V::Datetime(micros), Type::Timestamp) => civil_to_timestamp(*micros, env)?,
        (V::Datetime(micros), Type::Date) => V::Date(micros.div_euclid(MICROS_IN_DAY) as i32),
        (V::Datetime(micros), Type::Time) => V::Time(micros.rem_euclid(MICROS_IN_DAY)),
        (V::Timestamp(micros), Type::Date | Type::Datetime | Type::Time) => {
            let local = micros + i64::from(env.default_offset(*micros)?) * MICROS_IN_SECOND;
            match to {
                Type::Time => V::Time(local.rem_euclid(MICROS_IN_DAY)),
                _ if !MICROS.contains(&local) => return Err(Invalid),
                Type::Date => V::Date(local.div_euclid(MICROS_IN_DAY) as i32),
                _ => V::Datetime(local),
            }
        }
        _ => return Err(Unfoldable),
    })
}

fn fold_struct(
    values: &[r::Value],
    from: &Type,
    to: &[StructField],
    env: FoldEnv<'_>,
) -> Result<r::Value, CastFailure> {
    let Type::Struct(from) = from else {
        unreachable!("a struct value's literal carries a STRUCT type")
    };
    assert_eq!(values.len(), from.len(), "a struct has one value per field");
    let mut valid = true;
    let mut folded = Vec::with_capacity(values.len());
    for ((value, from), to) in values.iter().zip(from.iter()).zip(to) {
        folded.push(match fold_value(value, &from.ty, &to.ty, env) {
            Ok(value) => value,
            Err(CastFailure::Invalid) => {
                valid = false;
                V::Null
            }
            Err(CastFailure::InvalidFields(value)) => {
                valid = false;
                value
            }
            Err(other) => return Err(other),
        });
    }
    let value = V::Struct(folded);
    if valid {
        Ok(value)
    } else {
        Err(CastFailure::InvalidFields(value))
    }
}

fn to_text(value: &r::Value, env: FoldEnv<'_>) -> Result<String, CastFailure> {
    Ok(match value {
        V::Bool(v) => v.to_string(),
        V::Int64(v) => v.to_string(),
        V::Decimal(digits) => digits.clone(),
        // BigQuery writes negative zero without its sign.
        V::Float64(v) => double::render(if *v == 0.0 { 0.0 } else { *v }),
        V::Bytes(v) => String::from_utf8(v.clone()).map_err(|_| CastFailure::Invalid)?,
        V::Interval(interval) => interval.to_string(),
        V::Date(days) => render_date(*days),
        V::Time(micros) => render_time(*micros),
        V::Datetime(micros) => render_datetime(*micros, ' '),
        V::Timestamp(micros) => render_timestamp(*micros, env.default_offset(*micros)?),
        V::Range(value) => {
            let offset = |endpoint: Option<i64>| match endpoint {
                Some(micros) if value.element == range::RangeElement::Timestamp => {
                    env.default_offset(micros).map(normalized_zone_offset)
                }
                _ => Ok(0),
            };
            value.sql_text(offset(value.start)?, offset(value.end)?)
        }
        _ => return Err(CastFailure::Unfoldable),
    })
}

fn parse_text(text: &str, to: &Type, env: FoldEnv<'_>) -> Result<r::Value, CastFailure> {
    let value = match to {
        Type::Enum(ty) => ty.find_number(text).map(V::Enum),
        Type::Bool if text.eq_ignore_case("true") => Some(V::Bool(true)),
        Type::Bool if text.eq_ignore_case("false") => Some(V::Bool(false)),
        Type::Bool => None,
        Type::Int64 => int64::parse(text).ok().map(V::Int64),
        Type::Float64 => double::parse(text).map(V::Float64),
        Type::Numeric | Type::BigNumeric => decimal_value(text, to),
        Type::Bytes => Some(V::Bytes(text.as_bytes().to_vec())),
        Type::Date => parse_date(text).map(V::Date),
        Type::Time => temporal::time_micros(text).map(V::Time),
        Type::Datetime => temporal::datetime_micros(text).map(V::Datetime),
        Type::Timestamp => Some(V::Timestamp(parse_timestamp(text, env)?)),
        Type::Interval => interval::parse(text).ok().map(V::Interval),
        Type::Range(element) => {
            let element = types::range_element(element).ok_or(CastFailure::Unfoldable)?;
            Some(V::Range(parse_range(text, element, env)?))
        }
        _ => return Err(CastFailure::Unfoldable),
    };
    value.ok_or(CastFailure::Invalid)
}

/// The instant of the date and time `civil` microseconds after 1970-01-01 00:00:00 in the
/// default time zone.
fn civil_to_timestamp(civil: i64, env: FoldEnv<'_>) -> Result<r::Value, CastFailure> {
    let seconds = civil.div_euclid(MICROS_IN_SECOND);
    let offset = env.offset(env.default_time_zone, Moment::Civil(seconds))?;
    let micros = civil - i64::from(offset) * MICROS_IN_SECOND;
    if !MICROS.contains(&micros) {
        return Err(CastFailure::Invalid);
    }
    Ok(V::Timestamp(micros))
}

fn decimal_kind(ty: &Type) -> decimal::DecimalKind {
    match ty {
        Type::Numeric => decimal::DecimalKind::Numeric,
        Type::BigNumeric => decimal::DecimalKind::BigNumeric,
        _ => panic!("a decimal fold converts to or from NUMERIC or BIGNUMERIC, not {ty}"),
    }
}

/// The `NUMERIC` or `BIGNUMERIC` that `text` denotes.
pub(super) fn decimal_value(text: &str, to: &Type) -> Option<r::Value> {
    decimal::from_string(text, decimal_kind(to)).map(V::Decimal)
}

/// A chain of casts over a literal that this crate cannot fold into a literal.
pub(super) struct UnfoldableCast {
    /// Whether the cast that cannot be folded, or one enclosing it, is a `SAFE_CAST`, so the
    /// value may be NULL.
    pub(super) null_possible: bool,
}

/// Whether `arg` is a chain of casts over a literal that this crate cannot fold. A chain whose
/// fold fails is not: it errors, or gives NULL, as BigQuery's does.
pub(super) fn unfoldable_cast_over_literal(
    arg: &r::Expr,
    env: FoldEnv<'_>,
) -> crate::error::Result<Option<UnfoldableCast>> {
    let mut casts: Vec<(&Type, bool)> = Vec::new();
    let mut expr = arg;
    while let r::Expr::Cast {
        expr: inner,
        ty,
        return_null_on_error,
        ..
    } = expr
    {
        casts.push((ty, *return_null_on_error));
        expr = inner;
    }
    let r::Expr::Literal { value, ty, .. } = expr else {
        return Ok(None);
    };
    let (mut value, mut from) = (value.clone(), ty);
    while let Some(&(to, _)) = casts.last() {
        match fold_value(&value, from, to, env) {
            Ok(folded) => (value, from) = (folded, to),
            Err(CastFailure::Invalid | CastFailure::InvalidFields(_)) => return Ok(None),
            Err(CastFailure::Unfoldable) => {
                return Ok(Some(UnfoldableCast {
                    null_possible: casts.iter().any(|&(_, safe)| safe),
                }));
            }
            Err(CastFailure::NeedsZoneOffsets(zone)) => {
                return Err(cast_needs_zone_offsets(&zone, to));
            }
        }
        casts.pop();
    }
    Ok(None)
}

pub(super) fn parse_date(text: &str) -> Option<i32> {
    temporal::epoch_day(temporal::parse_date(text)?)
}

/// `CAST(text AS TIMESTAMP)`.
pub(super) fn parse_timestamp(text: &str, env: FoldEnv<'_>) -> Result<i64, TextFailure> {
    let parts = temporal::scan_timestamp(text)
        .ok_or_else(|| format!("Invalid timestamp: '{}'", start_escaped(text, 50)))?;
    let invalid_zone = || format!("Invalid time zone: {}", parts.zone.unwrap_or_default());
    let written_zone = parts
        .zone
        .map(|zone| crate::TimeZone::parse(zone).ok_or_else(invalid_zone))
        .transpose()?;
    let no_such_time = || format!("Invalid timestamp string \"{}\"", start_escaped(text, 50));
    if !temporal::timestamp_fields_in_range(parts) {
        return Err(no_such_time().into());
    }
    let civil = civil_seconds(parts.date, parts.time);
    let zone = written_zone.as_ref().unwrap_or(env.default_time_zone);
    let offset = match env.offset(zone, Moment::Civil(civil)) {
        Ok(offset) => offset,
        Err(CastFailure::NeedsZoneOffsets(zone)) => {
            return Err(TextFailure::NeedsZoneOffsets(zone));
        }
        Err(_) => return Err(invalid_zone().into()),
    };
    let micros = (civil - i64::from(offset)) * MICROS_IN_SECOND + parts.time.subsecond_micros;
    if !MICROS.contains(&micros) {
        return Err(no_such_time().into());
    }
    Ok(micros)
}

/// Why a text is not a `TIMESTAMP` or `RANGE` value.
pub(super) enum TextFailure {
    /// BigQuery refuses it with this message.
    Invalid(String),
    /// It needs this named time zone's offsets, which the caller did not supply.
    NeedsZoneOffsets(String),
}

impl From<String> for TextFailure {
    fn from(message: String) -> Self {
        TextFailure::Invalid(message)
    }
}

impl From<TextFailure> for CastFailure {
    fn from(failure: TextFailure) -> Self {
        match failure {
            TextFailure::Invalid(_) => CastFailure::Invalid,
            TextFailure::NeedsZoneOffsets(zone) => CastFailure::NeedsZoneOffsets(zone),
        }
    }
}

pub(super) fn parse_range(
    text: &str,
    element: range::RangeElement,
    env: FoldEnv<'_>,
) -> Result<range::RangeValue, TextFailure> {
    range::parse(text, element, |endpoint| parse_timestamp(endpoint, env))
}

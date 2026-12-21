use crate::ascii::EqIgnoreCase as _;
use crate::encoding::temporal::{
    self, NANOS_PER_DAY, PICOS_PER_SECOND, TIMESTAMP_PICOS, civil_nanos_epoch_day, civil_seconds,
    nanos_of_day, normalized_zone_offset, render_civil_picos, render_date, render_datetime,
    render_time, render_timestamp, subsecond_nanos,
};
use crate::encoding::{decimal, double, int64, interval, range};
use crate::error::Error;
use crate::resolved as r;
use crate::resolved::Value as V;
use crate::types::Type;

pub(super) fn literal_debug_string(value: &r::Value, ty: &Type) -> String {
    match value {
        V::Int64(value) => value.to_string(),
        V::Float64(value) => literal_double_debug_string(*value),
        V::Decimal(value) | V::Json(value) => value.clone(),
        V::Bool(value) => value.to_string(),
        V::String(value) => crate::encoding::literal::to_string_literal(value),
        V::Bytes(value) => crate::encoding::literal::to_bytes_literal(value),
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
        V::Timestamp(picos) => render_civil_picos(*picos, ' '),
        V::Time(nanos) => render_time(*nanos),
        V::Datetime { days, nanos } => render_datetime(*days, *nanos, ' '),
        V::Interval {
            months,
            days,
            nanos,
        } => interval::render(*months, *days, *nanos),
        V::Range(range) => range.sql_text(0, 0),
        V::Geography(value) => value.clone().to_text(),
        V::DatePart(part) => part.name().to_owned(),
        V::NormalizeMode(mode) => mode.to_sql().to_owned(),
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
    undeclared: Option<&'a super::undeclared::UndeclaredParameterLog>,
    float_literals: Option<(&'a str, &'a super::float_literals::FloatLiterals)>,
    struct_field_spans: Option<&'a std::collections::BTreeMap<usize, Vec<crate::Span>>>,
}

impl<'a> FoldEnv<'a> {
    pub(super) fn new(
        default_time_zone: &'a crate::TimeZone,
        time_zone_offsets: Option<&'a dyn crate::TimeZoneOffsets>,
        undeclared: Option<&'a super::undeclared::UndeclaredParameterLog>,
        float_literals: Option<(&'a str, &'a super::float_literals::FloatLiterals)>,
    ) -> Self {
        FoldEnv {
            default_time_zone,
            time_zone_offsets,
            undeclared,
            float_literals,
            struct_field_spans: None,
        }
    }

    pub(super) fn with_struct_field_spans(
        self,
        spans: &'a std::collections::BTreeMap<usize, Vec<crate::Span>>,
    ) -> Self {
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

    pub(super) fn struct_field_span(
        self,
        at: Option<crate::Span>,
        index: usize,
    ) -> Option<crate::Span> {
        let at = at?;
        self.struct_field_spans
            .and_then(|spans| spans.get(&at.start)?.get(index).copied())
            .or(Some(at))
    }

    /// The source text of the float literal `id` names, with its sign.
    pub(super) fn float_literal_text(
        self,
        id: r::FloatLiteralId,
    ) -> Option<std::borrow::Cow<'a, str>> {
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
        if let Some(offset) = zone.fixed_offset_seconds() {
            return Ok(offset);
        }
        let name = zone.name().expect("a zone with no offset is a named one");
        let Some(offsets) = self.time_zone_offsets else {
            return Err(CastFailure::NeedsZoneOffsets(name.to_owned()));
        };
        match match moment {
            Moment::Instant(seconds) => offsets.offset_at_instant(name, seconds),
            Moment::Civil(seconds) => offsets.pre_transition_offset_at_civil_second(name, seconds),
        } {
            crate::ZoneOffset::SecondsEastOfUtc(offset) => Ok(offset),
            crate::ZoneOffset::NoSuchZone => Err(CastFailure::Invalid),
        }
    }

    /// The default time zone's offset at a `TIMESTAMP`.
    fn default_offset(self, picos: i128) -> Result<i32, CastFailure> {
        let seconds = i64::try_from(picos.div_euclid(PICOS_PER_SECOND))
            .expect("a TIMESTAMP is inside the years 1 to 9999");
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

pub(super) fn zone_offsets_unsupported(zone: &str, to: &Type) -> Error {
    Error::unsupported(format!(
        "a constant `CAST` to {to} in the time zone `{zone}` (a named zone needs time zone \
         offsets from the caller, and none were supplied; `UTC` and every fixed offset fold)"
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
        (V::Int64(number), Type::Enum(ty)) => i32::try_from(*number)
            .ok()
            .filter(|number| ty.find_name(*number).is_some())
            .map(V::Enum)
            .ok_or(Invalid)?,
        (V::Int64(v), Type::Bool) => V::Bool(*v != 0),
        (V::Int64(v), Type::Float64) => V::Float64(*v as f64),
        (V::Int64(v), Type::Numeric | Type::BigNumeric) => V::Decimal(v.to_string()),
        (V::Bool(v), Type::Int64) => V::Int64(i64::from(*v)),
        (V::Decimal(digits), Type::BigNumeric) => V::Decimal(digits.clone()),
        (V::Decimal(digits), Type::Numeric) => {
            V::Decimal(decimal::bignumeric_image_to_numeric(digits).ok_or(Invalid)?)
        }
        (V::Decimal(digits), Type::Float64) => V::Float64(digits.parse().map_err(|_| Invalid)?),
        (V::Decimal(digits), Type::Int64) => {
            V::Int64(decimal::image_to_int64(digits, decimal_kind(from)).ok_or(Invalid)?)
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
        (V::Date(days), Type::Datetime) => V::Datetime {
            days: *days,
            nanos: 0,
        },
        (V::Date(days), Type::Timestamp) => civil_to_timestamp(*days, 0, env)?,
        (V::Datetime { days, nanos }, Type::Timestamp) => civil_to_timestamp(*days, *nanos, env)?,
        (V::Datetime { days, .. }, Type::Date) => V::Date(*days),
        (V::Datetime { nanos, .. }, Type::Time) => V::Time(*nanos),
        (V::Timestamp(picos), Type::Date | Type::Datetime | Type::Time) => {
            let local =
                picos.div_euclid(1_000) + i128::from(env.default_offset(*picos)?) * 1_000_000_000;
            let nanos = nanos_of_day(local);
            if *to == Type::Time {
                return Ok(V::Time(nanos));
            }
            let days = civil_nanos_epoch_day(local).ok_or(Invalid)?;
            if *to == Type::Date {
                V::Date(days)
            } else {
                V::Datetime { days, nanos }
            }
        }
        _ => return Err(Unfoldable),
    })
}

fn fold_struct(
    values: &[r::Value],
    from: &Type,
    to: &[crate::types::StructField],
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
        V::Interval {
            months,
            days,
            nanos,
        } => interval::render(*months, *days, *nanos),
        V::Date(days) => render_date(*days),
        V::Time(nanos) => render_time(*nanos),
        V::Datetime { days, nanos } => render_datetime(*days, *nanos, ' '),
        V::Timestamp(picos) => render_timestamp(*picos, env.default_offset(*picos)?),
        V::Range(value) => {
            let offset = |endpoint: Option<i128>| match endpoint {
                Some(picos) if value.element == range::RangeElement::Timestamp => {
                    env.default_offset(picos).map(normalized_zone_offset)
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
        Type::Time => parse_time(text).map(V::Time),
        Type::Datetime => parse_datetime(text).map(|(days, nanos)| V::Datetime { days, nanos }),
        Type::Timestamp => match parse_timestamp(text, env) {
            range::Decoded::To(picos) => Some(V::Timestamp(picos)),
            range::Decoded::Invalid | range::Decoded::OutOfRange => None,
            range::Decoded::Undecidable(zone) => return Err(CastFailure::NeedsZoneOffsets(zone)),
        },
        Type::Interval => interval::parse(text).ok().map(|v| V::Interval {
            months: v.months,
            days: v.days,
            nanos: v.nanos,
        }),
        Type::Range(element) => {
            let element = super::types::range_element(element).ok_or(CastFailure::Unfoldable)?;
            match parse_range(text, element, env) {
                Ok(value) => Some(V::Range(value)),
                Err(range::ParseFailure::Invalid(_)) => None,
                Err(range::ParseFailure::Undecidable(zone)) => {
                    return Err(CastFailure::NeedsZoneOffsets(zone));
                }
            }
        }
        _ => return Err(CastFailure::Unfoldable),
    };
    value.ok_or(CastFailure::Invalid)
}

fn civil_to_timestamp(days: i32, nanos: u64, env: FoldEnv<'_>) -> Result<r::Value, CastFailure> {
    let civil = i128::from(days) * NANOS_PER_DAY + i128::from(nanos);
    let seconds = i64::from(days) * 86_400 + (nanos / 1_000_000_000) as i64;
    let offset = env.offset(env.default_time_zone, Moment::Civil(seconds))?;
    let picos = (civil - i128::from(offset) * 1_000_000_000) * 1_000;
    if !TIMESTAMP_PICOS.contains(&picos) {
        return Err(CastFailure::Invalid);
    }
    Ok(V::Timestamp(picos))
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
                return Err(zone_offsets_unsupported(&zone, to));
            }
        }
        casts.pop();
    }
    Ok(None)
}

pub(super) fn parse_date(text: &str) -> Option<i32> {
    temporal::epoch_day(temporal::parse_date(text)?)
}

pub(super) fn parse_time(text: &str) -> Option<u64> {
    let time = temporal::parse_time(text)?;
    let seconds = temporal::seconds_of_day(time).rem_euclid(86_400);
    u64::try_from(seconds * 1_000_000_000 + subsecond_nanos(time)).ok()
}

pub(super) fn parse_datetime(text: &str) -> Option<(i32, u64)> {
    temporal::datetime_civil_nanos(text).map(temporal::civil_nanos_parts)
}

pub(super) fn parse_timestamp(text: &str, env: FoldEnv<'_>) -> range::Decoded {
    let Some(parts) = temporal::parse_timestamp(text) else {
        return range::Decoded::Invalid;
    };
    let parsed;
    let zone = match parts.zone {
        Some(text) => {
            parsed = crate::TimeZone::parse(text);
            let Some(zone) = &parsed else {
                return range::Decoded::Invalid;
            };
            zone
        }
        None => env.default_time_zone,
    };
    let civil = civil_seconds(parts.date, parts.time);
    let offset = match env.offset(zone, Moment::Civil(civil)) {
        Ok(offset) => offset,
        Err(CastFailure::NeedsZoneOffsets(zone)) => return range::Decoded::Undecidable(zone),
        Err(_) => return range::Decoded::Invalid,
    };
    let picos = i128::from(civil - i64::from(offset)) * PICOS_PER_SECOND
        + i128::from(parts.time.subsecond_micros) * 1_000_000;
    if TIMESTAMP_PICOS.contains(&picos) {
        range::Decoded::To(picos)
    } else {
        range::Decoded::OutOfRange
    }
}

pub(super) fn parse_range(
    text: &str,
    element: range::RangeElement,
    env: FoldEnv<'_>,
) -> Result<range::RangeValue, range::ParseFailure> {
    range::parse(text, element, &mut |endpoint| {
        parse_timestamp(endpoint, env)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{TimeZone, TimeZoneOffsets, ZoneOffset};

    const NANOS: u64 = 1_000_000_000;
    const PICOS: i128 = 1_000_000_000_000;
    const NEW_YEAR_2020: i128 = 1_577_836_800 * PICOS;

    fn zone(text: &str) -> TimeZone {
        TimeZone::parse(text).expect("a legal time zone setting")
    }

    fn type_of(value: &r::Value) -> Type {
        match value {
            V::Null | V::Int64(_) => Type::Int64,
            V::Bool(_) => Type::Bool,
            V::Float64(_) => Type::Float64,
            V::Decimal(_) => Type::Numeric,
            V::String(_) => Type::String,
            V::Bytes(_) => Type::Bytes,
            V::Date(_) => Type::Date,
            V::Time(_) => Type::Time,
            V::Datetime { .. } => Type::Datetime,
            V::Timestamp(_) => Type::Timestamp,
            V::Interval { .. } => Type::Interval,
            other => panic!("no test converts {other:?}"),
        }
    }

    fn convert(value: &r::Value, to: &Type, env: FoldEnv<'_>) -> Result<r::Value, CastFailure> {
        fold_value(value, &type_of(value), to, env)
    }

    /// Converts each value and compares the text of the result.
    #[track_caller]
    fn check(env: FoldEnv<'_>, cases: impl IntoIterator<Item = (r::Value, Type, &'static str)>) {
        for (value, to, want) in cases {
            let got = match convert(&value, &to, env) {
                Ok(V::String(text)) => text,
                Ok(value) => literal_debug_string(&value, &to),
                Err(CastFailure::Invalid) => "invalid".to_owned(),
                Err(CastFailure::NeedsZoneOffsets(zone)) => format!("needs offsets of {zone}"),
                Err(other) => format!("{other:?}"),
            };
            assert_eq!(got, want, "{value:?} to {to}");
        }
    }

    /// [`check`] without time zone offsets, for values that do not depend on the zone's name.
    #[track_caller]
    fn check_in(
        default_zone: &str,
        cases: impl IntoIterator<Item = (r::Value, Type, &'static str)>,
    ) {
        check(FoldEnv::new(&zone(default_zone), None, None, None), cases);
    }

    fn s(text: &str) -> r::Value {
        V::String(text.to_owned())
    }

    fn typed(text: &str, ty: &Type) -> r::Value {
        convert(
            &s(text),
            ty,
            FoldEnv::new(&TimeZone::utc(), None, None, None),
        )
        .unwrap_or_else(|failure| panic!("{text} is not a {ty}: {failure:?}"))
    }

    fn date(text: &str) -> r::Value {
        typed(text, &Type::Date)
    }

    fn datetime(text: &str) -> r::Value {
        typed(text, &Type::Datetime)
    }

    fn timestamp(text: &str) -> r::Value {
        typed(text, &Type::Timestamp)
    }

    fn interval(months: i64, days: i64, nanos: i128) -> r::Value {
        V::Interval {
            months,
            days,
            nanos,
        }
    }

    #[test]
    fn scalars_convert_as_bigquery_converts_them() {
        check_in(
            "UTC",
            [
                (V::Null, Type::Timestamp, "NULL"),
                (V::Int64(1), Type::Int64, "1"),
                (V::Float64(2.5), Type::Int64, "3"),
                (V::Float64(3.5), Type::Int64, "4"),
                (V::Float64(-2.5), Type::Int64, "-3"),
                (V::Float64(-0.5), Type::Int64, "-1"),
                (V::Float64(0.4), Type::Int64, "0"),
                (V::Float64(f64::NAN), Type::Int64, "invalid"),
                (V::Float64(f64::INFINITY), Type::Int64, "invalid"),
                (V::Float64(1e300), Type::Int64, "invalid"),
                (V::Float64(-1e300), Type::Int64, "invalid"),
                (s("  12"), Type::Int64, "12"),
                (s("0x10"), Type::Int64, "16"),
                (s("-0X1f"), Type::Int64, "-31"),
                (s("+7"), Type::Int64, "7"),
                (s("1.5"), Type::Int64, "invalid"),
                (s("\t0x10"), Type::Int64, "invalid"),
                (s("1.5555555555"), Type::Numeric, "1.555555556"),
                (s("abc"), Type::Numeric, "invalid"),
                (V::Decimal("0.5".to_owned()), Type::Float64, "0.5"),
                (V::Bytes(Vec::new()), Type::Int64, "Unfoldable"),
                (V::Float64(-0.0), Type::String, "0"),
                (V::Float64(0.0), Type::String, "0"),
                (V::Float64(1e15), Type::String, "1e+15"),
                (V::Float64(5e-324), Type::String, "4.94065645841247e-324"),
                (V::Float64(f64::NEG_INFINITY), Type::String, "-inf"),
                (V::Float64(f64::NAN), Type::String, "nan"),
            ],
        );
        assert_eq!(double::render(-0.0), "-0");
    }

    #[test]
    fn text_parses_into_each_temporal_type() {
        assert_eq!(
            timestamp("2020-01-01 00:00:00+00"),
            V::Timestamp(NEW_YEAR_2020)
        );
        assert_eq!(date("2020-01-01"), V::Date(18_262));
        let nanos = (12 * 3600 + 34 * 60 + 56) * NANOS;
        assert_eq!(
            datetime("2020-01-01 12:34:56"),
            V::Datetime {
                days: 18_262,
                nanos
            }
        );
        assert_eq!(typed("12:34:56", &Type::Time), V::Time(nanos));
        assert_eq!(parse_time("00:00:00.1"), Some(100_000_000));
        assert_eq!(parse_time("00:00:00.123456"), Some(123_456_000));
        // BigQuery has microseconds only: neither TIMESTAMP_NANOS nor TIMESTAMP_PICOS.
        check_in(
            "UTC",
            [
                (s("abc"), Type::Timestamp, "invalid"),
                (s("10000-01-01 00:00:00+00"), Type::Timestamp, "invalid"),
                (s("2020-13-01"), Type::Timestamp, "invalid"),
                (s("abc"), Type::Datetime, "invalid"),
                (s("abc"), Type::Time, "invalid"),
                (s("00:00:00."), Type::Time, "invalid"),
                (
                    s("2020-01-01 00:00:00.123456+00"),
                    Type::Timestamp,
                    "2020-01-01 00:00:00.123456",
                ),
                (
                    s("2020-01-01 00:00:00.123456"),
                    Type::Timestamp,
                    "2020-01-01 00:00:00.123456",
                ),
                (
                    s("2020-01-01 00:00:00.1234567+00"),
                    Type::Timestamp,
                    "invalid",
                ),
                (s("2020-01-01 00:00:00.1234567"), Type::Timestamp, "invalid"),
                (
                    s("2020-01-01 00:00:00.123456"),
                    Type::Datetime,
                    "2020-01-01 00:00:00.123456",
                ),
                (s("2020-01-01 00:00:00.1234567"), Type::Datetime, "invalid"),
                (s("00:00:00.123456"), Type::Time, "00:00:00.123456"),
                (s("00:00:00.1234567"), Type::Time, "invalid"),
            ],
        );
    }

    #[test]
    fn each_temporal_type_renders_as_text() {
        let noon = (12 * 3600 + 34 * 60 + 56) * NANOS;
        let datetime = |days, nanos| V::Datetime { days, nanos };
        let cases = [
            (V::Date(18_262), "2020-01-01"),
            (V::Date(-719_162), "0001-01-01"),
            (V::Date(2_932_896), "9999-12-31"),
            (V::Time(noon), "12:34:56"),
            (V::Time(noon + 123_000_000), "12:34:56.123"),
            (V::Time(noon + 123_456_000), "12:34:56.123456"),
            (V::Time(0), "00:00:00"),
            // Microseconds are the only scale BigQuery has.
            (V::Time(86_400 * NANOS - 1), "23:59:59.999999"),
            (V::Time(1), "00:00:00"),
            (datetime(13_150, noon), "2006-01-02 12:34:56"),
            (datetime(18_262, noon), "2020-01-01 12:34:56"),
            (
                datetime(18_262, noon + 123_000_000),
                "2020-01-01 12:34:56.123",
            ),
            (datetime(18_262, 0), "2020-01-01 00:00:00"),
            (datetime(-719_162, 1), "0001-01-01 00:00:00"),
            (V::Timestamp(NEW_YEAR_2020), "2020-01-01 00:00:00+00"),
            (
                V::Timestamp(NEW_YEAR_2020 + 123_000_000_000),
                "2020-01-01 00:00:00.123+00",
            ),
            (
                V::Timestamp(NEW_YEAR_2020 + 123_456_000_000),
                "2020-01-01 00:00:00.123456+00",
            ),
            (
                V::Timestamp(NEW_YEAR_2020 + 123_456_789_000),
                "2020-01-01 00:00:00.123456789+00",
            ),
            (
                V::Timestamp(NEW_YEAR_2020 + 123_456_789_012),
                "2020-01-01 00:00:00.123456789012+00",
            ),
            (V::Timestamp(-1), "1969-12-31 23:59:59.999999999999+00"),
            (
                V::Timestamp(-2_208_988_800 * PICOS),
                "1900-01-01 00:00:00+00",
            ),
            (
                V::Timestamp(-62_135_596_800 * PICOS),
                "0001-01-01 00:00:00+00",
            ),
            (
                V::Timestamp(253_402_300_800 * PICOS - 1),
                "9999-12-31 23:59:59.999999999999+00",
            ),
        ];
        check_in(
            "UTC",
            cases.map(|(value, want)| (value, Type::String, want)),
        );
        for (default_zone, picos, want) in [
            ("-08:00", NEW_YEAR_2020, "2019-12-31 16:00:00-08"),
            (
                "-07:52",
                -62_135_596_800 * PICOS,
                "0000-12-31 16:08:00-07:52",
            ),
            (
                "+14:00",
                253_402_300_800 * PICOS - 1,
                "10000-01-01 13:59:59.999999999999+14",
            ),
            ("+05:30", NEW_YEAR_2020, "2020-01-01 05:30:00+05:30"),
            (
                "America/Los_Angeles",
                0,
                "needs offsets of America/Los_Angeles",
            ),
        ] {
            check_in(default_zone, [(V::Timestamp(picos), Type::String, want)]);
        }
    }

    #[test]
    fn intervals_convert_to_and_from_text() {
        assert_eq!(
            typed("1-2 3 4:5:6.789", &Type::Interval),
            interval(14, 3, 14_706_789_000_000)
        );
        for text in [
            "abc",
            "10",
            "1 2",
            "1:2",
            "  1-2  ",
            "99999999999999999999-0",
            "10001-0",
            "0:0:0.0000000001",
            "P",
            "PT1.S",
            "P1Y2M<3D",
        ] {
            check_in("UTC", [(s(text), Type::Interval, "invalid")]);
        }
        check_in(
            "America/Los_Angeles",
            [
                (s("1-2 3 4:5:6.789"), Type::Interval, "1-2 3 4:5:6.789"),
                (s("P1Y2M3DT4H5M6.789S"), Type::Interval, "1-2 3 4:5:6.789"),
                (s("10000-0"), Type::Interval, "10000-0 0 0:0:0"),
                (
                    s("0:0:0.000000001"),
                    Type::Interval,
                    "0-0 0 0:0:0.000000001",
                ),
                (s("0:0:0.0000001"), Type::Interval, "0-0 0 0:0:0.000000100"),
                (interval(12, 0, 0), Type::String, "1-0 0 0:0:0"),
                (interval(-1, 0, 0), Type::String, "-0-1 0 0:0:0"),
                (
                    interval(14, 3, 14_706_789_000_000),
                    Type::String,
                    "1-2 3 4:5:6.789",
                ),
                (interval(0, 0, 1), Type::String, "0-0 0 0:0:0.000000001"),
                (
                    interval(123, -4567, 1_000),
                    Type::String,
                    "10-3 -4567 0:0:0.000001",
                ),
            ],
        );
    }

    #[test]
    fn temporal_types_convert_in_the_default_zone() {
        let ts = || timestamp("2020-01-01 00:00:00+00");
        let dt = || datetime("2006-01-02 03:04:05.123456");
        for (default_zone, [from_date, to_date, to_datetime, to_time, from_datetime]) in [
            (
                "+00",
                [
                    "2020-01-01 00:00:00",
                    "2020-01-01",
                    "2020-01-01 00:00:00",
                    "00:00:00",
                    "2006-01-02 03:04:05.123456",
                ],
            ),
            (
                "-08:00",
                [
                    "2020-01-01 08:00:00",
                    "2019-12-31",
                    "2019-12-31 16:00:00",
                    "16:00:00",
                    "2006-01-02 11:04:05.123456",
                ],
            ),
            (
                "+05:30",
                [
                    "2019-12-31 18:30:00",
                    "2020-01-01",
                    "2020-01-01 05:30:00",
                    "05:30:00",
                    "2006-01-01 21:34:05.123456",
                ],
            ),
            (
                "+14:00",
                [
                    "2019-12-31 10:00:00",
                    "2020-01-01",
                    "2020-01-01 14:00:00",
                    "14:00:00",
                    "2006-01-01 13:04:05.123456",
                ],
            ),
            (
                "-12:00",
                [
                    "2020-01-01 12:00:00",
                    "2019-12-31",
                    "2019-12-31 12:00:00",
                    "12:00:00",
                    "2006-01-02 15:04:05.123456",
                ],
            ),
            (
                "America/Los_Angeles",
                ["needs offsets of America/Los_Angeles"; 5],
            ),
        ] {
            check_in(
                default_zone,
                [
                    (date("2020-01-01"), Type::Timestamp, from_date),
                    (ts(), Type::Date, to_date),
                    (ts(), Type::Datetime, to_datetime),
                    (ts(), Type::Time, to_time),
                    (dt(), Type::Timestamp, from_datetime),
                    // These read no zone.
                    (dt(), Type::Date, "2006-01-02"),
                    (dt(), Type::Time, "03:04:05.123456"),
                    (date("2020-01-01"), Type::Datetime, "2020-01-01 00:00:00"),
                    (date("2020-01-01"), Type::String, "2020-01-01"),
                    (V::Time(0), Type::String, "00:00:00"),
                    (dt(), Type::String, "2006-01-02 03:04:05.123456"),
                    (
                        s("2020-01-01 00:00:00Z"),
                        Type::Timestamp,
                        "2020-01-01 00:00:00",
                    ),
                    (s("garbage"), Type::Timestamp, "invalid"),
                    (
                        s("2020-01-01 00:00:00 Europe/Berlin"),
                        Type::Timestamp,
                        "needs offsets of Europe/Berlin",
                    ),
                    (
                        s("2020-01-01 00:00:00 utc"),
                        Type::Timestamp,
                        "needs offsets of utc",
                    ),
                    (
                        s("2020-01-01 00:00:00 Europe/Berlin"),
                        Type::Datetime,
                        "invalid",
                    ),
                    (s("12:34:56 Europe/Berlin"), Type::Time, "invalid"),
                ],
            );
        }
        check_in(
            "America/Los_Angeles",
            [(
                s("2020-01-01"),
                Type::Timestamp,
                "needs offsets of America/Los_Angeles",
            )],
        );
    }

    #[test]
    fn an_instant_before_the_epoch_is_on_the_earlier_day() {
        let end_of_day = |nanos| V::Datetime { days: -1, nanos };
        for (default_zone, value, to, want) in [
            ("+00", V::Timestamp(-1_000_000), Type::Date, V::Date(-1)),
            (
                "+00",
                V::Timestamp(-1_000_000),
                Type::Datetime,
                end_of_day(86_399_999_999_000),
            ),
            (
                "+00",
                V::Timestamp(-1_000_000),
                Type::Time,
                V::Time(86_399_999_999_000),
            ),
            ("+05:30", V::Timestamp(-1_000_000), Type::Date, V::Date(0)),
            (
                "+05:30",
                V::Timestamp(-1_000_000),
                Type::Datetime,
                V::Datetime {
                    days: 0,
                    nanos: 19_799_999_999_000,
                },
            ),
            (
                "+00",
                end_of_day(86_399_999_999_000),
                Type::Timestamp,
                V::Timestamp(-1_000_000),
            ),
            (
                "+00",
                V::Timestamp(-1),
                Type::Time,
                V::Time(86_399_999_999_999),
            ),
            (
                "+00",
                V::Timestamp(-1),
                Type::Datetime,
                end_of_day(86_399_999_999_999),
            ),
        ] {
            let default_zone = zone(default_zone);
            let env = FoldEnv::new(&default_zone, None, None, None);
            assert_eq!(convert(&value, &to, env), Ok(want), "{value:?} to {to}");
        }
    }

    #[test]
    fn a_conversion_past_the_supported_years_is_invalid() {
        let min_date = || date("0001-01-01");
        let max_date = || date("9999-12-31");
        let min_ts = || timestamp("0001-01-01 00:00:00+00");
        let max_ts = || timestamp("9999-12-31 23:59:59.999999+00");
        let min_dt = || datetime("0001-01-01 00:00:00");
        let max_dt = || datetime("9999-12-31 23:59:59.999999");
        for east in ["+05:30", "+14:00"] {
            check_in(
                east,
                [
                    (min_date(), Type::Timestamp, "invalid"),
                    (max_ts(), Type::Date, "invalid"),
                    (max_ts(), Type::Datetime, "invalid"),
                    (min_dt(), Type::Timestamp, "invalid"),
                ],
            );
        }
        for west in ["-08:00", "-12:00"] {
            check_in(
                west,
                [
                    (min_ts(), Type::Date, "invalid"),
                    (min_ts(), Type::Datetime, "invalid"),
                    (max_dt(), Type::Timestamp, "invalid"),
                ],
            );
        }
        for (default_zone, value, to, want) in [
            ("+00", max_date(), Type::Timestamp, "9999-12-31 00:00:00"),
            ("-08:00", max_date(), Type::Timestamp, "9999-12-31 08:00:00"),
            ("-12:00", max_date(), Type::Timestamp, "9999-12-31 12:00:00"),
            ("+14:00", max_date(), Type::Timestamp, "9999-12-30 10:00:00"),
            ("+05:30", max_ts(), Type::Time, "05:29:59.999999"),
            ("+14:00", max_ts(), Type::Time, "13:59:59.999999"),
            ("-08:00", min_ts(), Type::Time, "16:00:00"),
            ("-12:00", min_ts(), Type::Time, "12:00:00"),
            ("+14:00", min_dt(), Type::Date, "0001-01-01"),
            ("+14:00", min_dt(), Type::Time, "00:00:00"),
            ("+14:00", max_dt(), Type::Date, "9999-12-31"),
            ("+14:00", max_dt(), Type::Time, "23:59:59.999999"),
            ("+14:00", min_date(), Type::Datetime, "0001-01-01 00:00:00"),
            ("+14:00", max_date(), Type::Datetime, "9999-12-31 00:00:00"),
        ] {
            check_in(default_zone, [(value, to, want)]);
        }
        let utc = TimeZone::utc();
        for nanos in [86_399_999_999_000, 86_399_999_999_001, 86_399_999_999_999] {
            let last_day = V::Datetime {
                days: 2_932_896,
                nanos,
            };
            let picos = 253_402_214_400 * PICOS + i128::from(nanos) * 1_000;
            assert_eq!(
                convert(
                    &last_day,
                    &Type::Timestamp,
                    FoldEnv::new(&utc, None, None, None)
                ),
                Ok(V::Timestamp(picos))
            );
        }
    }

    const PACIFIC_STANDARD: i32 = -8 * 3600;
    const PACIFIC_DAYLIGHT: i32 = -7 * 3600;
    const PACIFIC_LOCAL_MEAN_TIME: i32 = -(7 * 3600 + 52 * 60 + 58);

    /// Los Angeles until 2024, with the daylight saving time of 2024 only.
    #[derive(Debug, Default)]
    struct LosAngeles {
        questions: std::sync::Mutex<Vec<String>>,
    }

    impl LosAngeles {
        fn answer(&self, zone: &str, seconds: i64, civil: bool) -> ZoneOffset {
            let kind = if civil { "civil" } else { "instant" };
            let mut questions = self.questions.lock().expect("no test panics here");
            questions.push(format!("{kind} {zone} {seconds}"));
            if zone != "America/Los_Angeles" {
                return ZoneOffset::NoSuchZone;
            }
            let mut offset = PACIFIC_LOCAL_MEAN_TIME;
            for (began, next) in [
                (-2_717_640_000, PACIFIC_STANDARD),
                (1_710_064_800, PACIFIC_DAYLIGHT),
                (1_730_624_400, PACIFIC_STANDARD),
            ] {
                // A skipped or repeated civil second takes the offset before the transition.
                if seconds
                    >= began
                        + if civil {
                            i64::from(offset.max(next))
                        } else {
                            0
                        }
                {
                    offset = next;
                }
            }
            ZoneOffset::SecondsEastOfUtc(offset)
        }

        fn questions(&self) -> Vec<String> {
            std::mem::take(&mut self.questions.lock().expect("no test panics here"))
        }
    }

    impl TimeZoneOffsets for LosAngeles {
        fn offset_at_instant(&self, zone: &str, seconds: i64) -> ZoneOffset {
            self.answer(zone, seconds, false)
        }

        fn pre_transition_offset_at_civil_second(&self, zone: &str, seconds: i64) -> ZoneOffset {
            self.answer(zone, seconds, true)
        }
    }

    #[test]
    fn supplied_offsets_convert_in_a_named_zone() {
        let offsets = LosAngeles::default();
        let los_angeles = zone("America/Los_Angeles");
        let env = FoldEnv::new(&los_angeles, Some(&offsets), None, None);
        let winter = || timestamp("2024-01-05 17:30:00+00");
        let summer = || timestamp("2024-07-01 19:00:00+00");
        let local_mean_time = || timestamp("1883-11-18 19:00:00+00");
        check(
            env,
            [
                (winter(), Type::String, "2024-01-05 09:30:00-08"),
                (winter(), Type::Date, "2024-01-05"),
                (winter(), Type::Datetime, "2024-01-05 09:30:00"),
                (winter(), Type::Time, "09:30:00"),
                (summer(), Type::String, "2024-07-01 12:00:00-07"),
                (summer(), Type::Date, "2024-07-01"),
                (summer(), Type::Datetime, "2024-07-01 12:00:00"),
                (summer(), Type::Time, "12:00:00"),
                (date("2024-01-05"), Type::Timestamp, "2024-01-05 08:00:00"),
                (date("2024-07-01"), Type::Timestamp, "2024-07-01 07:00:00"),
                // BigQuery documents this result.
                (
                    s("2008-12-25 15:30:00"),
                    Type::Timestamp,
                    "2008-12-25 23:30:00",
                ),
                // Text writes the offset -07:52:58 as -07:52 and reads the time through that;
                // the other types use the exact offset. BigQuery gave these four results on
                // 2026-08-05.
                (local_mean_time(), Type::String, "1883-11-18 11:08:00-07:52"),
                (local_mean_time(), Type::Datetime, "1883-11-18 11:07:02"),
                (local_mean_time(), Type::Time, "11:07:02"),
                (local_mean_time(), Type::Date, "1883-11-18"),
                // 02:30 is skipped, so it is read with the offset before the transition, and is
                // the same instant as 03:30.
                (
                    datetime("2024-03-10 02:30:00"),
                    Type::Timestamp,
                    "2024-03-10 10:30:00",
                ),
                (
                    datetime("2024-03-10 03:30:00"),
                    Type::Timestamp,
                    "2024-03-10 10:30:00",
                ),
                // 01:30 happens twice, and the first is meant.
                (
                    datetime("2024-11-03 01:30:00"),
                    Type::Timestamp,
                    "2024-11-03 08:30:00",
                ),
                (
                    datetime("2024-11-03 02:30:00"),
                    Type::Timestamp,
                    "2024-11-03 10:30:00",
                ),
            ],
        );
        let in_text = "2024-07-01 12:00:00 America/Los_Angeles";
        let utc = TimeZone::utc();
        let utc_env = FoldEnv::new(&utc, Some(&offsets), None, None);
        check(
            utc_env,
            [
                (s(in_text), Type::Timestamp, "2024-07-01 19:00:00"),
                (
                    s("2024-01-05 09:30:00 Bad/Zone"),
                    Type::Timestamp,
                    "invalid",
                ),
            ],
        );
        check_in(
            "UTC",
            [(
                s(in_text),
                Type::Timestamp,
                "needs offsets of America/Los_Angeles",
            )],
        );
        let unknown = zone("Bogus/Zone");
        check(
            FoldEnv::new(&unknown, Some(&offsets), None, None),
            [
                (s("2020-01-01"), Type::Timestamp, "invalid"),
                (V::Timestamp(0), Type::String, "invalid"),
                (date("2024-01-05"), Type::Timestamp, "invalid"),
            ],
        );
    }

    /// Asking for an instant's offset at the local time it renders as would read the wrong side
    /// of a transition less than one offset away.
    #[test]
    fn an_offset_is_asked_for_at_the_instant_or_the_civil_time_the_value_holds() {
        let offsets = LosAngeles::default();
        let los_angeles = zone("America/Los_Angeles");
        let env = FoldEnv::new(&los_angeles, Some(&offsets), None, None);
        let winter = || timestamp("2024-01-05 17:30:00+00");
        let midnight = || datetime("2024-01-05 00:00:00");
        for (value, to, want) in [
            (
                winter(),
                Type::String,
                "instant America/Los_Angeles 1704475800",
            ),
            (
                winter(),
                Type::Date,
                "instant America/Los_Angeles 1704475800",
            ),
            (
                winter(),
                Type::Datetime,
                "instant America/Los_Angeles 1704475800",
            ),
            (
                winter(),
                Type::Time,
                "instant America/Los_Angeles 1704475800",
            ),
            (
                V::Timestamp(-1),
                Type::Date,
                "instant America/Los_Angeles -1",
            ),
            (
                date("2024-01-05"),
                Type::Timestamp,
                "civil America/Los_Angeles 1704412800",
            ),
            (
                datetime("2024-01-05 09:30:00"),
                Type::Timestamp,
                "civil America/Los_Angeles 1704447000",
            ),
            (
                s("2024-01-05 09:30:00"),
                Type::Timestamp,
                "civil America/Los_Angeles 1704447000",
            ),
            (
                s("2024-01-05 09:30:00 Europe/Berlin"),
                Type::Timestamp,
                "civil Europe/Berlin 1704447000",
            ),
            (date("2024-01-05"), Type::Datetime, ""),
            (midnight(), Type::Date, ""),
            (midnight(), Type::Time, ""),
            (date("2024-01-05"), Type::String, ""),
            (V::Time(0), Type::String, ""),
            (s("2024-01-05 09:30:00"), Type::Datetime, ""),
            (s("2024-01-05 09:30:00Z"), Type::Timestamp, ""),
        ] {
            let _ = convert(&value, &to, env);
            assert_eq!(offsets.questions().join(", "), want, "{value:?} to {to}");
        }
    }
}

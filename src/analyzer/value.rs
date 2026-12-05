use crate::encoding::temporal::{
    self, NANOS_PER_DAY, PICOS_PER_SECOND, TIMESTAMP_PICOS, civil_nanos_epoch_day, civil_seconds,
    nanos_of_day, normalized_zone_offset, render_civil_picos, render_date, render_datetime,
    render_time, render_timestamp, subsecond_nanos,
};
use crate::encoding::{decimal, range};
use crate::error::Error;
use crate::resolved as r;
use crate::types::Type;

pub(super) fn literal_debug_string(value: &r::Value, ty: &Type) -> String {
    match value {
        r::Value::Int64(value) => value.to_string(),
        r::Value::Float64(value) => literal_double_debug_string(*value),
        r::Value::Decimal(value) | r::Value::Json(value) => value.clone(),
        r::Value::Bool(value) => value.to_string(),
        r::Value::String(value) => crate::encoding::literal::to_string_literal(value),
        r::Value::Bytes(value) => crate::encoding::literal::to_bytes_literal(value),
        r::Value::Null => "NULL".to_owned(),
        r::Value::Array(values) => {
            let Type::Array(element) = ty else {
                unreachable!("an array value carries its array type")
            };
            format!(
                "[{}]",
                values
                    .iter()
                    .map(|value| literal_debug_string(value, element))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        }
        r::Value::Struct(values) => {
            let Type::Struct(fields) = ty else {
                unreachable!("a struct value carries its struct type")
            };
            format!(
                "{{{}}}",
                values
                    .iter()
                    .zip(fields.iter())
                    .map(|(value, field)| {
                        let value = literal_debug_string(value, &field.ty);
                        match &field.name {
                            Some(name) => format!("{name}:{value}"),
                            None => value,
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        }
        r::Value::Date(days) => render_date(*days),
        r::Value::Timestamp(picos) => render_civil_picos(*picos, ' '),
        r::Value::Time(nanos) => render_time(*nanos),
        r::Value::Datetime { days, nanos } => render_datetime(*days, *nanos, ' '),
        r::Value::Interval {
            months,
            days,
            nanos,
        } => crate::encoding::interval::render(*months, *days, *nanos),
        r::Value::Range(range) => range.sql_text(0, 0),
        r::Value::Geography(value) => value.clone().to_text(),
        r::Value::DatePart(part) => part.name().to_owned(),
        r::Value::NormalizeMode(mode) => mode.to_sql().to_owned(),
        r::Value::Enum(value) => match ty {
            Type::Enum(ty) => ty
                .find_name(*value)
                .map_or_else(|| value.to_string(), str::to_owned),
            _ => value.to_string(),
        },
    }
}

fn literal_double_debug_string(value: f64) -> String {
    if !value.is_finite() {
        return crate::encoding::double::render(value);
    }
    if value != 0.0 && !(1e-4..1e17).contains(&value.abs()) {
        let scientific = format!("{value:e}");
        let (mantissa, exponent) = scientific
            .split_once('e')
            .expect("scientific notation carries an exponent");
        let (sign, digits) = match exponent.strip_prefix('-') {
            Some(digits) => ('-', digits),
            None => ('+', exponent),
        };
        return format!("{mantissa}e{sign}{digits:0>2}");
    }
    value.to_string()
}

#[derive(Clone, Copy)]
pub(super) struct FoldEnv<'a> {
    default_time_zone: &'a crate::TimeZone,
    time_zone_offsets: Option<&'a dyn crate::TimeZoneOffsets>,
    undeclared: Option<&'a super::undeclared::UndeclaredParameterLog>,
    written_floats: Option<super::float_images::WrittenFloats<'a>>,
    struct_field_spans: Option<&'a std::collections::BTreeMap<usize, Vec<crate::Span>>>,
}

impl<'a> FoldEnv<'a> {
    pub(super) fn new(
        default_time_zone: &'a crate::TimeZone,
        time_zone_offsets: Option<&'a dyn crate::TimeZoneOffsets>,
        undeclared: Option<&'a super::undeclared::UndeclaredParameterLog>,
        written_floats: Option<super::float_images::WrittenFloats<'a>>,
    ) -> Self {
        FoldEnv {
            default_time_zone,
            time_zone_offsets,
            undeclared,
            written_floats,
            struct_field_spans: None,
        }
    }

    pub(super) fn with_struct_field_spans(
        mut self,
        spans: &'a std::collections::BTreeMap<usize, Vec<crate::Span>>,
    ) -> Self {
        self.struct_field_spans = Some(spans);
        self
    }

    pub(super) fn struct_field_span(
        self,
        at: Option<crate::Span>,
        index: usize,
    ) -> Option<crate::Span> {
        let at = at?;
        self.struct_field_spans
            .and_then(|spans| spans.get(&at.start))
            .and_then(|spans| spans.get(index))
            .copied()
            .or(Some(at))
    }

    pub(super) fn without_struct_field_spans(mut self) -> Self {
        self.struct_field_spans = None;
        self
    }

    pub(super) fn float_literal_spelling(
        self,
        id: r::FloatLiteralId,
    ) -> Option<std::borrow::Cow<'a, str>> {
        self.written_floats.and_then(|floats| floats.spelling(id))
    }

    pub(super) fn default_time_zone(self) -> &'a crate::TimeZone {
        self.default_time_zone
    }

    pub(super) fn infer_undeclared_parameter(
        self,
        expr: &crate::resolved::Expr,
        target: &Type,
    ) -> Option<crate::resolved::Expr> {
        if expr.ty().equals(target) {
            return None;
        }
        self.assign_undeclared_parameter(expr, target)
    }

    pub(super) fn assign_undeclared_parameter(
        self,
        expr: &crate::resolved::Expr,
        target: &Type,
    ) -> Option<crate::resolved::Expr> {
        self.undeclared?.assign(expr, target)
    }
}

pub(super) enum Folded {
    To(r::Value),
    FailedFieldsNulled(r::Value),
    Failed,
    Unmodelled,
    NeedsZoneDatabase(String),
}

pub(super) fn zone_database_unsupported(zone: &str, to: &Type) -> Error {
    Error::unsupported(format!(
        "a constant `CAST` to {to} in the time zone `{zone}` (a named zone's offsets are the IANA \
         database's, which this emulator ships none of; `UTC` and every fixed offset fold)"
    ))
}

pub(super) fn fold_cast(lit: &r::Expr, to: &Type, env: FoldEnv<'_>) -> Folded {
    let r::Expr::Literal {
        value, ty: from, ..
    } = lit
    else {
        panic!("fold_cast requires a literal expression");
    };
    fold_value(value, from, to, env)
}

fn fold_struct_value(
    values: &[r::Value],
    from: &Type,
    target_fields: &[crate::types::StructField],
    env: FoldEnv<'_>,
) -> Folded {
    let Type::Struct(source_fields) = from else {
        unreachable!("a struct value's literal carries a STRUCT type")
    };
    assert_eq!(
        values.len(),
        source_fields.len(),
        "a struct literal holds one value per field of its own type, so `{from}` cannot describe \
         {} value(s)",
        values.len(),
    );
    let mut folded: Vec<r::Value> = Vec::with_capacity(values.len());
    let mut a_field_failed = false;
    for ((value, source), target) in values
        .iter()
        .zip(source_fields.iter())
        .zip(target_fields.iter())
    {
        match fold_value(value, &source.ty, &target.ty, env) {
            Folded::To(v) => folded.push(v),
            Folded::FailedFieldsNulled(v) => {
                folded.push(v);
                a_field_failed = true;
            }
            Folded::Failed => {
                folded.push(r::Value::Null);
                a_field_failed = true;
            }
            Folded::Unmodelled => return Folded::Unmodelled,
            Folded::NeedsZoneDatabase(zone) => return Folded::NeedsZoneDatabase(zone),
        }
    }
    let value = r::Value::Struct(folded);
    if a_field_failed {
        Folded::FailedFieldsNulled(value)
    } else {
        Folded::To(value)
    }
}

fn fold_value(value: &r::Value, from: &Type, to: &Type, env: FoldEnv<'_>) -> Folded {
    use Folded::{Failed, NeedsZoneDatabase, To, Unmodelled};
    if from.equivalent(to) {
        return To(value.clone());
    }
    if matches!(value, r::Value::Null) {
        return To(r::Value::Null);
    }
    match (value, to) {
        (r::Value::Struct(values), Type::Struct(target_fields))
            if values.len() == target_fields.len() =>
        {
            fold_struct_value(values, from, target_fields, env)
        }
        (r::Value::String(name), Type::Enum(enum_type)) => enum_type
            .find_number(name)
            .map_or(Failed, |number| To(r::Value::Enum(number))),
        (r::Value::Int64(number), Type::Enum(enum_type)) => {
            let Ok(number) = i32::try_from(*number) else {
                return Failed;
            };
            if enum_type.find_name(number).is_some() {
                To(r::Value::Enum(number))
            } else {
                Failed
            }
        }
        (r::Value::Int64(v), Type::Float64) => To(r::Value::Float64(*v as f64)),
        (r::Value::Int64(v), Type::Numeric | Type::BigNumeric) => {
            To(r::Value::Decimal(v.to_string()))
        }
        (r::Value::Decimal(image), Type::BigNumeric) => To(r::Value::Decimal(image.clone())),
        (r::Value::Decimal(image), Type::Numeric) => {
            decimal::bignumeric_image_to_numeric(image).map_or(Failed, |v| To(r::Value::Decimal(v)))
        }
        (r::Value::Decimal(image), Type::Float64) => {
            decimal::image_to_double(image, decimal_kind(from))
                .map_or(Failed, |v| To(r::Value::Float64(v)))
        }
        (r::Value::Decimal(image), Type::String) => To(r::Value::String(image.clone())),
        (r::Value::Decimal(image), Type::Int64) => {
            decimal::image_to_int64(image, decimal_kind(from))
                .map_or(Failed, |v| To(r::Value::Int64(v)))
        }
        (r::Value::Float64(f), Type::String) => {
            let canonicalized = if *f == 0.0 { 0.0 } else { *f };
            To(r::Value::String(crate::encoding::double::render(
                canonicalized,
            )))
        }
        (r::Value::Float64(f), Type::Numeric | Type::BigNumeric) => {
            decimal::from_double(*f, decimal_kind(to)).map_or(Failed, |v| To(r::Value::Decimal(v)))
        }
        (r::Value::Int64(v), Type::String) => To(r::Value::String(v.to_string())),
        (r::Value::Int64(v), Type::Bool) => To(r::Value::Bool(*v != 0)),
        (r::Value::Bool(b), Type::Int64) => To(r::Value::Int64(i64::from(*b))),
        (r::Value::Bool(b), Type::String) => To(r::Value::String(
            if *b { "true" } else { "false" }.to_string(),
        )),
        (r::Value::Float64(f), Type::Int64) => {
            if !f.is_finite() {
                return Failed;
            }
            let rounded = f.round();
            if !(-9_223_372_036_854_775_808.0..9_223_372_036_854_775_808.0).contains(&rounded) {
                return Failed;
            }
            To(r::Value::Int64(rounded as i64))
        }
        (r::Value::String(s), Type::Bool) => {
            if s.eq_ignore_ascii_case("true") {
                To(r::Value::Bool(true))
            } else if s.eq_ignore_ascii_case("false") {
                To(r::Value::Bool(false))
            } else {
                Failed
            }
        }
        (r::Value::String(s), Type::Int64) => {
            crate::encoding::int64::parse(s).map_or(Failed, |v| To(r::Value::Int64(v)))
        }
        (r::Value::String(s), Type::Float64) => {
            crate::encoding::double::parse(s).map_or(Failed, |v| To(r::Value::Float64(v)))
        }
        (r::Value::String(s), Type::Numeric | Type::BigNumeric) => {
            decimal::from_string(s, decimal_kind(to)).map_or(Failed, |v| To(r::Value::Decimal(v)))
        }
        (r::Value::String(s), Type::Bytes) => To(r::Value::Bytes(s.clone().into_bytes())),
        (r::Value::Bytes(b), Type::String) => {
            String::from_utf8(b.clone()).map_or(Failed, |s| To(r::Value::String(s)))
        }
        (r::Value::String(s), Type::Date) => {
            parse_date(s).map_or(Failed, |days| To(r::Value::Date(days)))
        }
        (r::Value::String(s), Type::Interval) => {
            crate::encoding::interval::parse(s).map_or(Failed, |v| {
                To(r::Value::Interval {
                    months: v.months,
                    days: v.days,
                    nanos: v.nanos,
                })
            })
        }
        (
            r::Value::Interval {
                months,
                days,
                nanos,
            },
            Type::String,
        ) => To(r::Value::String(crate::encoding::interval::render(
            *months, *days, *nanos,
        ))),
        (r::Value::String(s), Type::Timestamp) => match parse_timestamp(s, env) {
            TimestampParse::To(picos) => To(r::Value::Timestamp(picos)),
            TimestampParse::Invalid | TimestampParse::OutOfRange => Failed,
            TimestampParse::NeedsZoneDatabase(zone) => NeedsZoneDatabase(zone),
        },
        (r::Value::String(s), Type::Datetime) => parse_datetime(s)
            .map_or(Failed, |(days, nanos)| {
                To(r::Value::Datetime { days, nanos })
            }),
        (r::Value::String(s), Type::Time) => {
            parse_time(s).map_or(Failed, |nanos| To(r::Value::Time(nanos)))
        }
        (r::Value::Date(days), Type::String) => To(r::Value::String(render_date(*days))),
        (r::Value::Time(nanos), Type::String) => To(r::Value::String(render_time(*nanos))),
        (r::Value::Datetime { days, nanos }, Type::String) => {
            To(r::Value::String(render_datetime(*days, *nanos, ' ')))
        }
        (r::Value::Timestamp(picos), Type::String) => {
            in_the_default_zones_offset(env, instant_reading(*picos), |offset| {
                To(r::Value::String(render_timestamp(
                    *picos,
                    normalized_zone_offset(offset),
                )))
            })
        }
        (r::Value::Date(days), Type::Timestamp) => in_the_default_zones_offset(
            env,
            ZoneReading::CivilSecond(i64::from(*days) * 86_400),
            |offset| {
                date_to_timestamp(*days, offset)
                    .map_or(Failed, |picos| To(r::Value::Timestamp(picos)))
            },
        ),
        (r::Value::Timestamp(picos), Type::Date) => {
            in_the_default_zones_offset(env, instant_reading(*picos), |offset| {
                timestamp_to_date(*picos, offset).map_or(Failed, |days| To(r::Value::Date(days)))
            })
        }
        (r::Value::Timestamp(picos), Type::Datetime) => {
            in_the_default_zones_offset(env, instant_reading(*picos), |offset| {
                timestamp_to_datetime(*picos, offset).map_or(Failed, |(days, nanos)| {
                    To(r::Value::Datetime { days, nanos })
                })
            })
        }
        (r::Value::Timestamp(picos), Type::Time) => {
            in_the_default_zones_offset(env, instant_reading(*picos), |offset| {
                To(r::Value::Time(timestamp_to_time(*picos, offset)))
            })
        }
        (r::Value::Datetime { days, nanos }, Type::Timestamp) => in_the_default_zones_offset(
            env,
            ZoneReading::CivilSecond(i64::from(*days) * 86_400 + (*nanos / 1_000_000_000) as i64),
            |offset| {
                datetime_to_timestamp(*days, *nanos, offset)
                    .map_or(Failed, |picos| To(r::Value::Timestamp(picos)))
            },
        ),
        (r::Value::Datetime { days, .. }, Type::Date) => To(r::Value::Date(*days)),
        (r::Value::Datetime { nanos, .. }, Type::Time) => To(r::Value::Time(*nanos)),
        (r::Value::Date(days), Type::Datetime) => To(r::Value::Datetime {
            days: *days,
            nanos: 0,
        }),
        (r::Value::Range(value), Type::String) => range_to_string(value, env),
        (r::Value::String(text), Type::Range(element)) => string_to_range(text, element, env),
        _ => Unmodelled,
    }
}

fn range_to_string(value: &range::RangeValue, env: FoldEnv<'_>) -> Folded {
    let mut offsets = [0_i32; 2];
    if value.element == range::RangeElement::Timestamp {
        for (slot, endpoint) in offsets.iter_mut().zip([value.start, value.end]) {
            let Some(picos) = endpoint else { continue };
            match the_default_zones_offset(env, instant_reading(picos)) {
                Ok(offset) => *slot = normalized_zone_offset(offset),
                Err(unfolded) => return unfolded,
            }
        }
    }
    Folded::To(r::Value::String(value.sql_text(offsets[0], offsets[1])))
}

pub(super) fn parse_range(
    text: &str,
    element: range::RangeElement,
    env: FoldEnv<'_>,
) -> Result<range::RangeValue, range::ParseFailure> {
    range::parse(
        text,
        element,
        &mut |endpoint| match parse_timestamp(endpoint, env) {
            TimestampParse::To(picos) => range::Decoded::To(picos),
            TimestampParse::Invalid => range::Decoded::Invalid,
            TimestampParse::OutOfRange => range::Decoded::OutOfRange,
            TimestampParse::NeedsZoneDatabase(zone) => range::Decoded::Undecidable(zone),
        },
    )
}

fn string_to_range(text: &str, element: &Type, env: FoldEnv<'_>) -> Folded {
    let Some(element) = super::types::range_element(element) else {
        return Folded::Unmodelled;
    };
    match parse_range(text, element, env) {
        Ok(value) => Folded::To(r::Value::Range(value)),
        Err(range::ParseFailure::Refused(_)) => Folded::Failed,
        Err(range::ParseFailure::Undecidable(zone)) => Folded::NeedsZoneDatabase(zone),
    }
}

#[derive(Clone, Copy)]
enum ZoneReading {
    Instant(i64),
    CivilSecond(i64),
}

enum OffsetLookup<'z> {
    SecondsEastOfUtc(i32),
    NoSuchZone,
    NoZoneDatabase(&'z str),
}

fn instant_reading(picos: i128) -> ZoneReading {
    ZoneReading::Instant(
        i64::try_from(picos.div_euclid(PICOS_PER_SECOND))
            .expect("a TIMESTAMP value's second count is inside the year 1..=9999 range"),
    )
}

fn offset_of<'z>(
    env: FoldEnv<'_>,
    zone: &'z crate::TimeZone,
    reading: ZoneReading,
) -> OffsetLookup<'z> {
    if let Some(offset) = zone.fixed_offset_seconds() {
        return OffsetLookup::SecondsEastOfUtc(offset);
    }
    let name = zone.name().expect("a zone with no offset is a named one");
    let Some(offsets) = env.time_zone_offsets else {
        return OffsetLookup::NoZoneDatabase(name);
    };
    let answered = match reading {
        ZoneReading::Instant(seconds) => offsets.offset_at_instant(name, seconds),
        ZoneReading::CivilSecond(seconds) => {
            offsets.pre_transition_offset_at_civil_second(name, seconds)
        }
    };
    match answered {
        crate::ZoneOffset::SecondsEastOfUtc(offset) => OffsetLookup::SecondsEastOfUtc(offset),
        crate::ZoneOffset::NoSuchZone => OffsetLookup::NoSuchZone,
    }
}

fn the_default_zones_offset(env: FoldEnv<'_>, reading: ZoneReading) -> Result<i32, Folded> {
    match offset_of(env, env.default_time_zone(), reading) {
        OffsetLookup::SecondsEastOfUtc(offset) => Ok(offset),
        OffsetLookup::NoSuchZone => Err(Folded::Failed),
        OffsetLookup::NoZoneDatabase(zone) => Err(Folded::NeedsZoneDatabase(zone.to_owned())),
    }
}

fn in_the_default_zones_offset(
    env: FoldEnv<'_>,
    reading: ZoneReading,
    fold: impl FnOnce(i32) -> Folded,
) -> Folded {
    match the_default_zones_offset(env, reading) {
        Ok(offset) => fold(offset),
        Err(unfolded) => unfolded,
    }
}

fn decimal_kind(ty: &Type) -> decimal::DecimalKind {
    match ty {
        Type::Numeric => decimal::DecimalKind::Numeric,
        Type::BigNumeric => decimal::DecimalKind::BigNumeric,
        _ => panic!(
            "a decimal fold names its width by a NUMERIC or BIGNUMERIC type -- the target it \
             converts to, or, when the value is already a decimal, the source type deciding which \
             coefficient the image spells -- never {ty}"
        ),
    }
}

pub(super) fn fold_float_image_to_decimal(image: &str, to: &Type) -> Option<r::Value> {
    decimal::from_string(image, decimal_kind(to)).map(r::Value::Decimal)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Declined {
    Nothing,
    Fold { null_possible: bool },
}

pub(super) fn declined_fold_over_literal(
    arg: &r::Expr,
    env: FoldEnv<'_>,
) -> crate::error::Result<Declined> {
    let mut levels: Vec<(&Type, bool)> = Vec::new();
    let mut expr = arg;
    while let r::Expr::Cast {
        collation: _,
        expr: inner,
        ty,
        return_null_on_error,
        format: _,
    } = expr
    {
        levels.push((ty, *return_null_on_error));
        expr = inner;
    }
    let r::Expr::Literal { value, ty, .. } = expr else {
        return Ok(Declined::Nothing);
    };
    let (mut value, mut from) = (value.clone(), ty);
    for (level, &(to, _)) in levels.iter().enumerate().rev() {
        match fold_value(&value, from, to, env) {
            Folded::To(v) => {
                value = v;
                from = to;
            }
            Folded::FailedFieldsNulled(_) | Folded::Failed => return Ok(Declined::Nothing),
            Folded::Unmodelled => {
                return Ok(Declined::Fold {
                    null_possible: levels[..=level].iter().any(|&(_, safe)| safe),
                });
            }
            Folded::NeedsZoneDatabase(zone) => return Err(zone_database_unsupported(&zone, to)),
        }
    }
    Ok(Declined::Nothing)
}

pub(super) fn parse_date(s: &str) -> Option<i32> {
    temporal::epoch_day(temporal::parse_date(s)?)
}

pub(super) fn parse_time(s: &str) -> Option<u64> {
    let time = temporal::parse_time(s)?;
    let seconds = temporal::seconds_of_day(time).rem_euclid(86_400);
    u64::try_from(seconds * 1_000_000_000 + subsecond_nanos(time)).ok()
}

pub(super) fn parse_datetime(s: &str) -> Option<(i32, u64)> {
    Some(temporal::civil_nanos_parts(temporal::datetime_civil_nanos(
        s,
    )?))
}

pub(super) enum TimestampParse {
    To(i128),
    Invalid,
    OutOfRange,
    NeedsZoneDatabase(String),
}

pub(super) fn parse_timestamp(s: &str, env: FoldEnv<'_>) -> TimestampParse {
    use TimestampParse::{Invalid, NeedsZoneDatabase, To};

    let Some(parts) = temporal::parse_timestamp(s) else {
        return Invalid;
    };
    let civil = civil_seconds(parts.date, parts.time);
    let parsed;
    let written = match parts.zone {
        Some(text) => match crate::TimeZone::parse(text) {
            Some(zone) => {
                parsed = zone;
                &parsed
            }
            None => return Invalid,
        },
        None => env.default_time_zone(),
    };
    let offset = match offset_of(env, written, ZoneReading::CivilSecond(civil)) {
        OffsetLookup::SecondsEastOfUtc(offset) => offset,
        OffsetLookup::NoSuchZone => return Invalid,
        OffsetLookup::NoZoneDatabase(zone) => return NeedsZoneDatabase(zone.to_owned()),
    };
    let picos = i128::from(civil - i64::from(offset)) * PICOS_PER_SECOND
        + i128::from(parts.time.subsecond_micros) * PICOS_PER_SUBSECOND_UNIT;
    within_the_timestamp_range(picos).map_or(TimestampParse::OutOfRange, To)
}

const PICOS_PER_SUBSECOND_UNIT: i128 = 1_000_000;

fn within_the_timestamp_range(picos: i128) -> Option<i128> {
    TIMESTAMP_PICOS.contains(&picos).then_some(picos)
}

fn date_to_timestamp(days: i32, offset_seconds: i32) -> Option<i128> {
    within_the_timestamp_range(
        (i128::from(days) * 86_400 - i128::from(offset_seconds)) * PICOS_PER_SECOND,
    )
}

fn timestamp_local_nanos(picos: i128, offset_seconds: i32) -> i128 {
    picos.div_euclid(1_000) + i128::from(offset_seconds) * 1_000_000_000
}

fn timestamp_to_date(picos: i128, offset_seconds: i32) -> Option<i32> {
    civil_nanos_epoch_day(timestamp_local_nanos(picos, offset_seconds))
}

fn timestamp_to_datetime(picos: i128, offset_seconds: i32) -> Option<(i32, u64)> {
    let local = timestamp_local_nanos(picos, offset_seconds);
    Some((civil_nanos_epoch_day(local)?, nanos_of_day(local)))
}

fn timestamp_to_time(picos: i128, offset_seconds: i32) -> u64 {
    nanos_of_day(timestamp_local_nanos(picos, offset_seconds))
}

fn datetime_to_timestamp(days: i32, nanos: u64, offset_seconds: i32) -> Option<i128> {
    let utc_nanos = i128::from(days) * NANOS_PER_DAY + i128::from(nanos)
        - i128::from(offset_seconds) * 1_000_000_000;
    within_the_timestamp_range(utc_nanos * 1_000)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(zone: &crate::TimeZone) -> FoldEnv<'_> {
        FoldEnv::new(zone, None, None, None)
    }

    fn env_resolving<'a>(
        zone: &'a crate::TimeZone,
        offsets: &'a dyn crate::TimeZoneOffsets,
    ) -> FoldEnv<'a> {
        FoldEnv::new(zone, Some(offsets), None, None)
    }

    const PACIFIC_STANDARD: i32 = -8 * 3600;
    const PACIFIC_DAYLIGHT: i32 = -7 * 3600;
    const PACIFIC_LOCAL_MEAN_TIME: i32 = -(7 * 3600 + 52 * 60 + 58);
    const STANDARD_TIME_BEGAN_1883: i64 = -2_717_640_000;
    const DAYLIGHT_BEGAN_2024: i64 = 1_710_064_800;
    const DAYLIGHT_ENDED_2024: i64 = 1_730_624_400;

    #[derive(Debug)]
    struct LosAngeles;

    impl crate::TimeZoneOffsets for LosAngeles {
        fn offset_at_instant(&self, zone: &str, seconds_since_epoch: i64) -> crate::ZoneOffset {
            if zone != "America/Los_Angeles" {
                return crate::ZoneOffset::NoSuchZone;
            }
            crate::ZoneOffset::SecondsEastOfUtc(if seconds_since_epoch < STANDARD_TIME_BEGAN_1883 {
                PACIFIC_LOCAL_MEAN_TIME
            } else if (DAYLIGHT_BEGAN_2024..DAYLIGHT_ENDED_2024).contains(&seconds_since_epoch) {
                PACIFIC_DAYLIGHT
            } else {
                PACIFIC_STANDARD
            })
        }

        fn pre_transition_offset_at_civil_second(
            &self,
            zone: &str,
            civil_seconds_since_epoch: i64,
        ) -> crate::ZoneOffset {
            if zone != "America/Los_Angeles" {
                return crate::ZoneOffset::NoSuchZone;
            }
            let daylight_side = i64::from(PACIFIC_DAYLIGHT);
            crate::ZoneOffset::SecondsEastOfUtc(
                if civil_seconds_since_epoch
                    < STANDARD_TIME_BEGAN_1883 + i64::from(PACIFIC_LOCAL_MEAN_TIME)
                {
                    PACIFIC_LOCAL_MEAN_TIME
                } else if ((DAYLIGHT_BEGAN_2024 + daylight_side)
                    ..(DAYLIGHT_ENDED_2024 + daylight_side))
                    .contains(&civil_seconds_since_epoch)
                {
                    PACIFIC_DAYLIGHT
                } else {
                    PACIFIC_STANDARD
                },
            )
        }
    }

    #[derive(Debug, Default)]
    struct AskedQuestions(std::sync::Mutex<Vec<String>>);

    impl AskedQuestions {
        fn drain(&self) -> Vec<String> {
            std::mem::take(
                &mut *self
                    .0
                    .lock()
                    .expect("no test panics while holding this lock"),
            )
        }
    }

    impl crate::TimeZoneOffsets for AskedQuestions {
        fn offset_at_instant(&self, zone: &str, seconds_since_epoch: i64) -> crate::ZoneOffset {
            self.0
                .lock()
                .expect("no test panics while holding this lock")
                .push(format!("instant {zone} {seconds_since_epoch}"));
            crate::ZoneOffset::SecondsEastOfUtc(0)
        }

        fn pre_transition_offset_at_civil_second(
            &self,
            zone: &str,
            civil_seconds_since_epoch: i64,
        ) -> crate::ZoneOffset {
            self.0
                .lock()
                .expect("no test panics while holding this lock")
                .push(format!("civil {zone} {civil_seconds_since_epoch}"));
            crate::ZoneOffset::SecondsEastOfUtc(0)
        }
    }

    fn folded(value: r::Value, from: &Type, to: &Type, e: FoldEnv<'_>) -> Folded {
        fold_cast(
            &r::Expr::Literal {
                value,
                ty: from.clone(),
                has_explicit_type: true,
                float_literal_id: crate::resolved::FloatLiteralId::default(),
            },
            to,
            e,
        )
    }

    fn folded_untyped(value: r::Value, from: &Type, to: &Type, e: FoldEnv<'_>) -> Folded {
        fold_cast(
            &r::Expr::Literal {
                value,
                ty: from.clone(),
                has_explicit_type: false,
                float_literal_id: crate::resolved::FloatLiteralId::default(),
            },
            to,
            e,
        )
    }

    fn fold(value: r::Value, from: &Type, to: &Type) -> Option<Option<r::Value>> {
        let utc = crate::TimeZone::utc();
        let lit = r::Expr::Literal {
            value,
            ty: from.clone(),
            has_explicit_type: false,
            float_literal_id: crate::resolved::FloatLiteralId::default(),
        };
        match fold_cast(&lit, to, env(&utc)) {
            Folded::To(v) => Some(Some(v)),
            Folded::Failed => Some(None),
            Folded::FailedFieldsNulled(_) | Folded::Unmodelled | Folded::NeedsZoneDatabase(_) => {
                None
            }
        }
    }

    #[test]
    fn double_to_int64_rounds_half_away_from_zero() {
        for (input, want) in [(2.5, 3), (3.5, 4), (-2.5, -3), (-0.5, -1), (0.4, 0)] {
            assert_eq!(
                fold(r::Value::Float64(input), &Type::Float64, &Type::Int64),
                Some(Some(r::Value::Int64(want))),
                "{input}"
            );
        }
        for input in [f64::NAN, f64::INFINITY, 1e300, -1e300] {
            assert_eq!(
                fold(r::Value::Float64(input), &Type::Float64, &Type::Int64),
                Some(None),
                "{input}"
            );
        }
    }

    #[test]
    fn a_string_to_int64_cast_folds_through_the_shared_encoder() {
        for (image, want) in [
            ("  12", Some(12)),
            ("0x10", Some(16)),
            ("-0X1f", Some(-31)),
            ("+7", Some(7)),
            ("1.5", None),
            ("\t0x10", None),
        ] {
            assert_eq!(
                fold(
                    r::Value::String(image.to_owned()),
                    &Type::String,
                    &Type::Int64
                ),
                Some(want.map(r::Value::Int64)),
                "{image:?} is `crate::encoding::int64::parse`'s answer, which \
                 `smallquery-engine`'s CAST(<column> AS INT64) is the same call to"
            );
        }
    }

    #[test]
    fn a_null_and_an_identity_cast_both_fold_rather_than_being_no_ops() {
        assert_eq!(
            fold(r::Value::Null, &Type::Int64, &Type::Timestamp),
            Some(Some(r::Value::Null))
        );
        assert_eq!(
            fold(r::Value::Int64(1), &Type::Int64, &Type::Int64),
            Some(Some(r::Value::Int64(1)))
        );
    }

    #[test]
    fn only_a_pair_no_cast_reaches_is_left_unmodelled() {
        assert_eq!(
            fold(r::Value::Bytes(Vec::new()), &Type::Bytes, &Type::Int64),
            None,
            "BYTES → INT64 is not a cast GoogleSQL has, so it reaches the `Unmodelled` arm \
             `declined_fold_over_literal` turns into an `Unsupported`. Every pair a written \
             CAST can reach folds"
        );
        #[rustfmt::skip]
        let cases = [
            (r::Value::Date(0), Type::Date, Type::Timestamp),
            (r::Value::Date(0), Type::Date, Type::Datetime),
            (r::Value::Timestamp(0), Type::Timestamp, Type::Date),
            (r::Value::Timestamp(0), Type::Timestamp, Type::Datetime),
            (r::Value::Timestamp(0), Type::Timestamp, Type::Time),
            (r::Value::Datetime { days: 0, nanos: 0 }, Type::Datetime, Type::Date),
            (r::Value::Datetime { days: 0, nanos: 0 }, Type::Datetime, Type::Timestamp),
            (r::Value::Datetime { days: 0, nanos: 0 }, Type::Datetime, Type::Time),
        ];
        for (value, from, to) in cases {
            assert!(fold(value, &from, &to).is_some(), "{from} → {to}");
        }
    }

    #[test]
    fn a_date_to_datetime_fold_answers_the_service() {
        assert_eq!(
            fold(r::Value::Date(18262), &Type::Date, &Type::Datetime),
            Some(Some(r::Value::Datetime {
                days: 18262,
                nanos: 0
            })),
            "CAST(DATE '2020-01-01' AS DATETIME) is 2020-01-01T00:00:00 at the service"
        );
        assert_ne!(
            fold(r::Value::Date(18262), &Type::Date, &Type::Datetime),
            Some(Some(r::Value::Datetime { days: 0, nanos: 0 }))
        );
        for days in [-719_162, 2_932_896] {
            assert_eq!(
                fold(r::Value::Date(days), &Type::Date, &Type::Datetime),
                Some(Some(r::Value::Datetime { days, nanos: 0 }))
            );
        }
    }

    #[test]
    fn a_string_folds_into_each_of_the_three_temporal_types() {
        let ts = |text: &str| {
            fold(
                r::Value::String(text.into()),
                &Type::String,
                &Type::Timestamp,
            )
        };
        let dt = |text: &str| {
            fold(
                r::Value::String(text.into()),
                &Type::String,
                &Type::Datetime,
            )
        };
        let t = |text: &str| fold(r::Value::String(text.into()), &Type::String, &Type::Time);
        assert_eq!(
            ts("2020-01-01 00:00:00+00"),
            Some(Some(r::Value::Timestamp(1_577_836_800 * 1_000_000_000_000)))
        );
        assert_eq!(
            dt("2020-01-01 12:34:56"),
            Some(Some(r::Value::Datetime {
                days: 18262,
                nanos: (12 * 3600 + 34 * 60 + 56) * 1_000_000_000,
            }))
        );
        assert_eq!(
            t("12:34:56"),
            Some(Some(r::Value::Time(
                (12 * 3600 + 34 * 60 + 56) * 1_000_000_000
            )))
        );
        for text in ["abc", "10000-01-01 00:00:00+00"] {
            assert_eq!(ts(text), Some(None), "{text}");
        }
        assert_eq!(dt("abc"), Some(None));
        assert_eq!(t("abc"), Some(None));
    }

    #[test]
    fn each_temporal_type_renders_into_a_string() {
        let utc = crate::TimeZone::utc();
        let render = |value: r::Value, from: &Type, e: FoldEnv<'_>| match folded(
            value,
            from,
            &Type::String,
            e,
        ) {
            Folded::To(r::Value::String(s)) => s,
            _ => panic!("every temporal type folds into a STRING"),
        };
        let date = |days: i32| render(r::Value::Date(days), &Type::Date, env(&utc));
        let time = |nanos_of_day: u64| render(r::Value::Time(nanos_of_day), &Type::Time, env(&utc));
        let datetime = |days: i32, nanos_of_day: u64| {
            render(
                r::Value::Datetime {
                    days,
                    nanos: nanos_of_day,
                },
                &Type::Datetime,
                env(&utc),
            )
        };
        let timestamp =
            |picos: i128| render(r::Value::Timestamp(picos), &Type::Timestamp, env(&utc));

        assert_eq!(date(18_262), "2020-01-01");
        assert_eq!(date(-719_162), "0001-01-01");
        assert_eq!(date(2_932_896), "9999-12-31");

        const NS: u64 = 1_000_000_000;
        let noon = (12 * 3600 + 34 * 60 + 56) * NS;
        assert_eq!(time(noon), "12:34:56");
        assert_eq!(time(noon + 123_000_000), "12:34:56.123");
        assert_eq!(time(noon + 123_456_000), "12:34:56.123456");
        assert_eq!(time(0), "00:00:00");
        assert_eq!(
            time(86_400 * NS - 1),
            "23:59:59.999999",
            "a civil-time value renders to microseconds, the only scale BigQuery has"
        );
        assert_eq!(time(1), "00:00:00");

        assert_eq!(
            datetime(13_150, noon),
            "2006-01-02 12:34:56",
            "the corpus recording's own date, month ≠ day"
        );
        assert_eq!(datetime(18_262, noon), "2020-01-01 12:34:56");
        assert_eq!(
            datetime(18_262, noon + 123_000_000),
            "2020-01-01 12:34:56.123"
        );
        assert_eq!(datetime(18_262, 0), "2020-01-01 00:00:00");
        assert_eq!(datetime(-719_162, 1), "0001-01-01 00:00:00");

        const PS: i128 = 1_000_000_000_000;
        const NEW_YEAR_2020: i128 = 1_577_836_800 * PS;
        #[rustfmt::skip]
        let cases = [
            (NEW_YEAR_2020, "2020-01-01 00:00:00+00"),
            (NEW_YEAR_2020 + 123 * 1_000_000_000, "2020-01-01 00:00:00.123+00"),
            (NEW_YEAR_2020 + 123_456 * 1_000_000, "2020-01-01 00:00:00.123456+00"),
            (NEW_YEAR_2020 + 123_456_789 * 1_000, "2020-01-01 00:00:00.123456789+00"),
            (NEW_YEAR_2020 + 123_456_789_012, "2020-01-01 00:00:00.123456789012+00"),
            (-1, "1969-12-31 23:59:59.999999999999+00"),
            (-2_208_988_800 * PS, "1900-01-01 00:00:00+00"),
            (-62_135_596_800 * PS, "0001-01-01 00:00:00+00"),
            (253_402_300_800 * PS - 1, "9999-12-31 23:59:59.999999999999+00"),
        ];
        for (picos, want) in cases {
            assert_eq!(timestamp(picos), want, "{picos}");
        }
    }

    #[test]
    fn a_rendered_timestamp_is_in_the_default_zone() {
        const PS: i128 = 1_000_000_000_000;
        let render = |picos: i128, zone: &crate::TimeZone| match folded(
            r::Value::Timestamp(picos),
            &Type::Timestamp,
            &Type::String,
            env(zone),
        ) {
            Folded::To(r::Value::String(s)) => Ok(s),
            Folded::NeedsZoneDatabase(zone) => Err(zone),
            _ => panic!("a TIMESTAMP renders or names its zone, never anything else"),
        };
        let fixed = |text: &str| crate::TimeZone::parse(text).expect("a legal setting");

        assert_eq!(
            render(1_577_836_800 * PS, &fixed("-08:00")),
            Ok("2019-12-31 16:00:00-08".to_string())
        );
        assert_eq!(
            render(-62_135_596_800 * PS, &fixed("-07:52")),
            Ok("0000-12-31 16:08:00-07:52".to_string())
        );
        assert_eq!(
            render(253_402_300_800 * PS - 1, &fixed("+14:00")),
            Ok("10000-01-01 13:59:59.999999999999+14".to_string())
        );
        assert_eq!(
            render(1_577_836_800 * PS, &fixed("+05:30")),
            Ok("2020-01-01 05:30:00+05:30".to_string())
        );

        assert_eq!(
            render(0, &fixed("America/Los_Angeles")),
            Err("America/Los_Angeles".to_string())
        );
        let named = fixed("America/Los_Angeles");
        for (value, from) in [
            (r::Value::Date(18_262), Type::Date),
            (r::Value::Time(0), Type::Time),
            (r::Value::Datetime { days: 0, nanos: 0 }, Type::Datetime),
        ] {
            assert!(
                matches!(
                    folded(value, &from, &Type::String, env(&named)),
                    Folded::To(_)
                ),
                "{from} → STRING must not read the zone"
            );
        }
    }

    #[test]
    fn a_string_folds_into_an_interval_and_back() {
        let interval = |months, days, nanos| {
            Some(Some(r::Value::Interval {
                months,
                days,
                nanos,
            }))
        };
        for image in ["1-2 3 4:5:6.789", "P1Y2M3DT4H5M6.789S"] {
            assert_eq!(
                fold(
                    r::Value::String(image.into()),
                    &Type::String,
                    &Type::Interval
                ),
                interval(14, 3, 14_706_789_000_000),
                "{image}"
            );
        }
        for image in [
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
            assert_eq!(
                fold(
                    r::Value::String(image.into()),
                    &Type::String,
                    &Type::Interval
                ),
                Some(None),
                "{image}"
            );
        }
        assert_eq!(
            fold(
                r::Value::String("10000-0".into()),
                &Type::String,
                &Type::Interval
            ),
            interval(120_000, 0, 0)
        );
        assert_eq!(
            fold(
                r::Value::String("0:0:0.000000001".into()),
                &Type::String,
                &Type::Interval
            ),
            interval(0, 0, 1)
        );

        let render = |months, days, nanos| {
            fold(
                r::Value::Interval {
                    months,
                    days,
                    nanos,
                },
                &Type::Interval,
                &Type::String,
            )
        };
        for (months, days, nanos, want) in [
            (12, 0, 0, "1-0 0 0:0:0"),
            (-1, 0, 0, "-0-1 0 0:0:0"),
            (14, 3, 14_706_789_000_000, "1-2 3 4:5:6.789"),
            (0, 0, 1, "0-0 0 0:0:0.000000001"),
            (123, -4567, 1_000, "10-3 -4567 0:0:0.000001"),
        ] {
            assert_eq!(
                render(months, days, nanos),
                Some(Some(r::Value::String(want.into()))),
                "{months} {days} {nanos}"
            );
        }

        let named = crate::TimeZone::parse("America/Los_Angeles").expect("a legal setting");
        for (value, from, to) in [
            (
                r::Value::String("1-2 3 4:5:6.789".into()),
                Type::String,
                Type::Interval,
            ),
            (
                r::Value::Interval {
                    months: 14,
                    days: 3,
                    nanos: 14_706_789_000_000,
                },
                Type::Interval,
                Type::String,
            ),
        ] {
            assert!(
                matches!(folded(value, &from, &to, env(&named)), Folded::To(_)),
                "{from} → {to} must not read the zone"
            );
        }
    }

    #[test]
    fn a_string_to_interval_cast_takes_nine_fractional_digits() {
        let utc = crate::TimeZone::utc();
        assert!(matches!(
            folded_untyped(
                r::Value::String("0:0:0.0000001".into()),
                &Type::String,
                &Type::Interval,
                env(&utc),
            ),
            Folded::To(_)
        ));
    }

    #[test]
    fn every_temporal_scale_is_microseconds() {
        let utc = crate::TimeZone::utc();
        let fold = |text: &str, to: &Type| {
            matches!(
                folded_untyped(r::Value::String(text.into()), &Type::String, to, env(&utc)),
                Folded::To(_)
            )
        };
        #[rustfmt::skip]
        let cases = [
            ("2020-01-01 00:00:00.123456+00", "2020-01-01 00:00:00.1234567+00", Type::Timestamp),
            ("2020-01-01 00:00:00.123456", "2020-01-01 00:00:00.1234567", Type::Datetime),
            ("00:00:00.123456", "00:00:00.1234567", Type::Time),
        ];
        for (six, seven, to) in cases {
            assert!(fold(six, &to), "six fractional digits fold into {to}");
            assert!(
                !fold(seven, &to),
                "a seventh fractional digit is out of range for {to}, BigQuery having neither \
                 TIMESTAMP_NANOS nor TIMESTAMP_PICOS"
            );
        }
    }

    #[test]
    fn a_named_zone_declines_the_fold_rather_than_failing_it() {
        let utc = crate::TimeZone::utc();
        let la = crate::TimeZone::parse("America/Los_Angeles").expect("a legal setting");
        let cast = |text: &str, zone: &crate::TimeZone| {
            folded_untyped(
                r::Value::String(text.into()),
                &Type::String,
                &Type::Timestamp,
                env(zone),
            )
        };
        assert!(matches!(
            cast("2020-01-01 00:00:00 Europe/Berlin", &utc),
            Folded::NeedsZoneDatabase(z) if z == "Europe/Berlin"
        ));
        assert!(matches!(
            cast("2020-01-01", &la),
            Folded::NeedsZoneDatabase(z) if z == "America/Los_Angeles"
        ));
        assert!(matches!(cast("2020-01-01 00:00:00Z", &la), Folded::To(_)));
        assert!(matches!(cast("garbage", &la), Folded::Failed));
        for (text, to) in [
            ("2020-01-01 00:00:00 Europe/Berlin", Type::Datetime),
            ("12:34:56 Europe/Berlin", Type::Time),
        ] {
            assert!(matches!(
                folded_untyped(r::Value::String(text.into()), &Type::String, &to, env(&la)),
                Folded::Failed
            ));
        }
    }

    #[test]
    fn each_cross_temporal_pair_folds_to_the_reference_implementations_value() {
        const DT: r::Value = r::Value::Datetime {
            days: 13150,
            nanos: 11_045_123_456_000,
        };
        const TS: r::Value = r::Value::Timestamp(1_577_836_800_000_000_000_000);
        let date = r::Value::Date(18262);
        for (zone, want) in [
            (
                "+00",
                [
                    r::Value::Timestamp(1_577_836_800_000_000_000_000),
                    r::Value::Date(18262),
                    r::Value::Datetime {
                        days: 18262,
                        nanos: 0,
                    },
                    r::Value::Time(0),
                    r::Value::Timestamp(1_136_171_045_123_456_000_000),
                ],
            ),
            (
                "-08:00",
                [
                    r::Value::Timestamp(1_577_865_600_000_000_000_000),
                    r::Value::Date(18261),
                    r::Value::Datetime {
                        days: 18261,
                        nanos: 57_600_000_000_000,
                    },
                    r::Value::Time(57_600_000_000_000),
                    r::Value::Timestamp(1_136_199_845_123_456_000_000),
                ],
            ),
            (
                "+05:30",
                [
                    r::Value::Timestamp(1_577_817_000_000_000_000_000),
                    r::Value::Date(18262),
                    r::Value::Datetime {
                        days: 18262,
                        nanos: 19_800_000_000_000,
                    },
                    r::Value::Time(19_800_000_000_000),
                    r::Value::Timestamp(1_136_151_245_123_456_000_000),
                ],
            ),
            (
                "+14:00",
                [
                    r::Value::Timestamp(1_577_786_400_000_000_000_000),
                    r::Value::Date(18262),
                    r::Value::Datetime {
                        days: 18262,
                        nanos: 50_400_000_000_000,
                    },
                    r::Value::Time(50_400_000_000_000),
                    r::Value::Timestamp(1_136_120_645_123_456_000_000),
                ],
            ),
            (
                "-12:00",
                [
                    r::Value::Timestamp(1_577_880_000_000_000_000_000),
                    r::Value::Date(18261),
                    r::Value::Datetime {
                        days: 18261,
                        nanos: 43_200_000_000_000,
                    },
                    r::Value::Time(43_200_000_000_000),
                    r::Value::Timestamp(1_136_214_245_123_456_000_000),
                ],
            ),
        ] {
            let tz = crate::TimeZone::parse(zone).expect("a fixed offset");
            let got =
                |value: r::Value, from: &Type, to: &Type| match folded(value, from, to, env(&tz)) {
                    Folded::To(v) => v,
                    other => panic!("{zone}: {from} → {to} answered {}", name_of(&other)),
                };
            let zone_dependent = [
                (date.clone(), &Type::Date, &Type::Timestamp),
                (TS, &Type::Timestamp, &Type::Date),
                (TS, &Type::Timestamp, &Type::Datetime),
                (TS, &Type::Timestamp, &Type::Time),
                (DT, &Type::Datetime, &Type::Timestamp),
            ];
            for (index, (value, from, to)) in zone_dependent.into_iter().enumerate() {
                assert_eq!(got(value, from, to), want[index], "{zone}: {from} → {to}");
            }
            #[rustfmt::skip]
            let cases = [
                (DT, &Type::Datetime, &Type::Date, r::Value::Date(13150)),
                (DT, &Type::Datetime, &Type::Time, r::Value::Time(11_045_123_456_000)),
                (date.clone(), &Type::Date, &Type::Datetime, r::Value::Datetime { days: 18262, nanos: 0, }),
            ];
            for (value, from, to, fixed) in cases {
                assert_eq!(got(value, from, to), fixed, "{zone}: {from} → {to}");
            }
        }
    }

    #[test]
    fn a_pre_epoch_instant_floors_into_its_civil_frame() {
        let utc = crate::TimeZone::parse("+00").expect("a fixed offset");
        let plus = crate::TimeZone::parse("+05:30").expect("a fixed offset");
        let before_epoch = r::Value::Timestamp(-1_000_000);
        let to = |value: r::Value, from: &Type, to: &Type, tz: &crate::TimeZone| match folded(
            value,
            from,
            to,
            env(tz),
        ) {
            Folded::To(v) => v,
            other => panic!("{from} → {to}: {}", name_of(&other)),
        };
        let end_of_day = |days| r::Value::Datetime {
            days,
            nanos: 86_399_999_999_000,
        };
        #[rustfmt::skip]
        let cases = [
            (before_epoch.clone(), &Type::Timestamp, &Type::Date, &utc, r::Value::Date(-1)),
            (before_epoch.clone(), &Type::Timestamp, &Type::Datetime, &utc, end_of_day(-1)),
            (before_epoch.clone(), &Type::Timestamp, &Type::Time, &utc, r::Value::Time(86_399_999_999_000)),
            (before_epoch.clone(), &Type::Timestamp, &Type::Date, &plus, r::Value::Date(0)),
            (before_epoch, &Type::Timestamp, &Type::Datetime, &plus, r::Value::Datetime { days: 0, nanos: 19_799_999_999_000, }),
            (end_of_day(-1), &Type::Datetime, &Type::Timestamp, &utc, r::Value::Timestamp(-1_000_000)),
            (r::Value::Timestamp(-1), &Type::Timestamp, &Type::Time, &utc, r::Value::Time(86_399_999_999_999)),
            (r::Value::Timestamp(-1), &Type::Timestamp, &Type::Datetime, &utc, r::Value::Datetime { days: -1, nanos: 86_399_999_999_999, }),
        ];
        for (value, from, target, tz, want) in cases {
            assert_eq!(to(value, from, target, tz), want, "{from} → {target}");
        }
    }

    #[test]
    fn a_cross_temporal_fold_fails_at_the_range_ends() {
        let fold_at = |zone: &str, value: r::Value, from: &Type, to: &Type| {
            let tz = crate::TimeZone::parse(zone).expect("a fixed offset");
            folded(value, from, to, env(&tz))
        };
        let min_date = r::Value::Date(-719_162);
        let max_date = r::Value::Date(2_932_896);
        let min_ts = r::Value::Timestamp(-62_135_596_800_000_000_000_000);
        let max_ts = r::Value::Timestamp(253_402_300_799_999_999_000_000);
        let min_dt = r::Value::Datetime {
            days: -719_162,
            nanos: 0,
        };
        let max_dt = r::Value::Datetime {
            days: 2_932_896,
            nanos: 86_399_999_999_000,
        };
        for zone in ["+05:30", "+14:00"] {
            assert!(matches!(
                fold_at(zone, min_date.clone(), &Type::Date, &Type::Timestamp),
                Folded::Failed
            ));
        }
        for zone in ["+00", "-08:00", "-12:00", "+14:00"] {
            assert!(matches!(
                fold_at(zone, max_date.clone(), &Type::Date, &Type::Timestamp),
                Folded::To(_)
            ));
        }
        for (zone, value) in [
            ("+05:30", &max_ts),
            ("+14:00", &max_ts),
            ("-08:00", &min_ts),
            ("-12:00", &min_ts),
        ] {
            for to in [&Type::Date, &Type::Datetime] {
                assert!(
                    matches!(
                        fold_at(zone, value.clone(), &Type::Timestamp, to),
                        Folded::Failed
                    ),
                    "{zone}: TIMESTAMP → {to}"
                );
            }
            assert!(
                matches!(
                    fold_at(zone, value.clone(), &Type::Timestamp, &Type::Time),
                    Folded::To(_)
                ),
                "{zone}: TIMESTAMP → TIME"
            );
        }
        for (zone, value) in [
            ("-08:00", &max_dt),
            ("-12:00", &max_dt),
            ("+05:30", &min_dt),
            ("+14:00", &min_dt),
        ] {
            assert!(
                matches!(
                    fold_at(zone, value.clone(), &Type::Datetime, &Type::Timestamp),
                    Folded::Failed
                ),
                "{zone}: DATETIME → TIMESTAMP"
            );
        }
        for (nanos, want) in [
            (86_399_999_999_000_u64, 253_402_300_799_999_999_000_000_i128),
            (86_399_999_999_001, 253_402_300_799_999_999_001_000),
            (86_399_999_999_999, 253_402_300_799_999_999_999_000),
        ] {
            assert!(
                matches!(
                    fold_at(
                        "+00",
                        r::Value::Datetime {
                            days: 2_932_896,
                            nanos
                        },
                        &Type::Datetime,
                        &Type::Timestamp,
                    ),
                    Folded::To(r::Value::Timestamp(p)) if p == want
                ),
                "the last nanosecond {nanos} of the DATETIME range"
            );
        }
        for value in [min_dt, max_dt] {
            for to in [&Type::Date, &Type::Time] {
                assert!(matches!(
                    fold_at("+14:00", value.clone(), &Type::Datetime, to),
                    Folded::To(_)
                ));
            }
        }
        for value in [min_date, max_date] {
            assert!(matches!(
                fold_at("+14:00", value, &Type::Date, &Type::Datetime),
                Folded::To(_)
            ));
        }
    }

    #[test]
    fn a_named_zone_declines_only_the_cross_temporal_pairs_that_read_one() {
        let named = crate::TimeZone::parse("America/Los_Angeles").expect("a legal setting");
        let fixed = crate::TimeZone::parse("-08:00").expect("a fixed offset");
        let at = |zone: &crate::TimeZone, value: r::Value, from: &Type, to: &Type| {
            folded(value, from, to, env(zone))
        };
        let date = r::Value::Date(18262);
        let ts = r::Value::Timestamp(1_577_836_800_000_000_000_000);
        let dt = r::Value::Datetime {
            days: 13150,
            nanos: 11_045_123_456_000,
        };
        for (value, from, to) in [
            (date, Type::Date, Type::Timestamp),
            (ts.clone(), Type::Timestamp, Type::Date),
            (ts.clone(), Type::Timestamp, Type::Datetime),
            (ts.clone(), Type::Timestamp, Type::Time),
            (ts, Type::Timestamp, Type::String),
            (dt, Type::Datetime, Type::Timestamp),
        ] {
            assert!(
                matches!(
                    at(&named, value.clone(), &from, &to),
                    Folded::NeedsZoneDatabase(z) if z == "America/Los_Angeles"
                ),
                "{from} → {to} under a named zone"
            );
            assert!(
                matches!(at(&fixed, value, &from, &to), Folded::To(_)),
                "{from} → {to} under a fixed offset"
            );
        }
        for to in [Type::Date, Type::Time] {
            assert!(
                matches!(
                    at(
                        &named,
                        r::Value::Datetime {
                            days: 13150,
                            nanos: 11_045_123_456_000
                        },
                        &Type::Datetime,
                        &to
                    ),
                    Folded::To(_)
                ),
                "DATETIME → {to} under a named zone"
            );
        }
        assert!(
            matches!(
                at(&named, r::Value::Date(18262), &Type::Date, &Type::Datetime),
                Folded::To(_)
            ),
            "DATE → DATETIME under a named zone"
        );
    }

    #[test]
    fn a_host_resolver_folds_temporal_casts_using_named_zone_offsets() {
        let la = crate::TimeZone::parse("America/Los_Angeles").expect("a legal setting");
        let e = env_resolving(&la, &LosAngeles);
        const PS: i128 = 1_000_000_000_000;
        let winter = r::Value::Timestamp(1_704_475_800 * PS);
        let summer = r::Value::Timestamp(1_719_860_400 * PS);
        #[rustfmt::skip]
        let cases = [
            (winter.clone(), Type::String, r::Value::String("2024-01-05 09:30:00-08".into())),
            (winter.clone(), Type::Date, r::Value::Date(19_727)),
            (winter.clone(), Type::Datetime, r::Value::Datetime { days: 19_727, nanos: 34_200_000_000_000, }),
            (winter, Type::Time, r::Value::Time(34_200_000_000_000)),
            (summer.clone(), Type::String, r::Value::String("2024-07-01 12:00:00-07".into())),
            (summer.clone(), Type::Date, r::Value::Date(19_905)),
            (summer.clone(), Type::Datetime, r::Value::Datetime { days: 19_905, nanos: 43_200_000_000_000, }),
            (summer, Type::Time, r::Value::Time(43_200_000_000_000)),
        ];
        for (value, to, want) in cases {
            assert!(
                matches!(folded(value, &Type::Timestamp, &to, e), Folded::To(got) if got == want),
                "TIMESTAMP → {to} reads the offset in effect at the instant, so the same zone \
                 answers -08 in January and -07 in July",
            );
        }
        for (days, want) in [(19_727_i32, 1_704_441_600_i128), (19_905, 1_719_817_200)] {
            assert!(
                matches!(
                    folded(r::Value::Date(days), &Type::Date, &Type::Timestamp, e),
                    Folded::To(r::Value::Timestamp(picos)) if picos == want * PS
                ),
                "DATE {days} → TIMESTAMP is midnight read in the zone, -08 in January and -07 \
                 in July",
            );
        }
        assert!(
            matches!(
                folded(
                    r::Value::String("2008-12-25 15:30:00".into()),
                    &Type::String,
                    &Type::Timestamp,
                    e,
                ),
                Folded::To(r::Value::Timestamp(picos)) if picos == 1_230_247_800 * PS
            ),
            "`CAST('2008-12-25 15:30:00' AS TIMESTAMP)` under America/Los_Angeles is \
             2008-12-25 23:30:00 UTC, BigQuery's own documented example",
        );
        assert!(
            matches!(
                folded(
                    r::Value::String("2024-07-01 12:00:00 America/Los_Angeles".into()),
                    &Type::String,
                    &Type::Timestamp,
                    env(&crate::TimeZone::utc()),
                ),
                Folded::NeedsZoneDatabase(_)
            ),
            "a zone written inside the literal still needs a resolver, whatever the default is",
        );
        assert!(
            matches!(
                folded(
                    r::Value::String("2024-07-01 12:00:00 America/Los_Angeles".into()),
                    &Type::String,
                    &Type::Timestamp,
                    env_resolving(&crate::TimeZone::utc(), &LosAngeles),
                ),
                Folded::To(r::Value::Timestamp(picos)) if picos == 1_719_860_400 * PS
            ),
            "the resolver answers the zone written inside the literal, not only the default one",
        );
    }

    #[test]
    fn only_the_string_arm_normalizes_a_sub_minute_offset_to_a_whole_minute() {
        let la = crate::TimeZone::parse("America/Los_Angeles").expect("a legal setting");
        let e = env_resolving(&la, &LosAngeles);
        const PS: i128 = 1_000_000_000_000;
        let lmt = r::Value::Timestamp(-2_717_643_600 * PS);
        assert!(
            matches!(
                folded(lmt.clone(), &Type::Timestamp, &Type::String, e),
                Folded::To(r::Value::String(s)) if s == "1883-11-18 11:08:00-07:52"
            ),
            "Los Angeles ran on local mean time, UTC-07:52:58, until 1883-11-18, and no \
             sub-minute offset is ever rendered: the zone is swapped for a fixed -07:52:00 and \
             the civil fields read through that, giving 11:08:00 and not the 11:07:02 the exact \
             offset would. The live service answered `1883-11-18 11:08:00-07:52` for \
             `SET @@time_zone = 'America/Los_Angeles'; \
             SELECT CAST(TIMESTAMP '1883-11-18 19:00:00+00' AS STRING)`, measured 2026-08-05",
        );
        #[rustfmt::skip]
        let cases = [
            (Type::Datetime, r::Value::Datetime { days: -31_455, nanos: 40_022_000_000_000, }),
            (Type::Time, r::Value::Time(40_022_000_000_000)),
            (Type::Date, r::Value::Date(-31_455)),
        ];
        for (to, want) in cases {
            assert!(
                matches!(
                    folded(lmt.clone(), &Type::Timestamp, &to, e), Folded::To(got) if got == want
                ),
                "TIMESTAMP → {to} prints no offset, so it never normalizes: 11:07:02 is the \
                 exact -07:52:58 reading, and the same live query answered \
                 `1883-11-18T11:07:02`, `11:07:02` and `1883-11-18` for the DATETIME, TIME and \
                 DATE casts, measured 2026-08-05",
            );
        }
    }

    #[test]
    fn a_civil_second_a_transition_skips_or_repeats_folds_with_the_pre_transition_offset() {
        let la = crate::TimeZone::parse("America/Los_Angeles").expect("a legal setting");
        let e = env_resolving(&la, &LosAngeles);
        const PS: i128 = 1_000_000_000_000;
        for (days, nanos, want, what) in [
            (
                19_792_i32,
                9_000_000_000_000_u64,
                1_710_066_600_i128,
                "2024-03-10 02:30 never happened in Los Angeles; `TimeFromParts` in \
                 date_time_util.cc takes `timezone.At(cs).pre`, the reading under the offset \
                 in effect before the transition (-08), which lands after the transition itself",
            ),
            (
                19_792,
                12_600_000_000_000,
                1_710_066_600,
                "2024-03-10 03:30 is the first civil second the new offset reads, and it lands \
                 on the same instant the skipped 02:30 does — the tell that `.pre` and not the \
                 offset in effect at the instant is what a civil reading is converted with",
            ),
            (
                20_030,
                5_400_000_000_000,
                1_730_622_600,
                "2024-11-03 01:30 happened twice; `.pre` is the earlier of the two, thereading under -07",
            ),
            (
                20_030,
                9_000_000_000_000,
                1_730_629_800,
                "2024-11-03 02:30 happened once, after the fall back, and reads under -08",
            ),
        ] {
            assert!(
                matches!(
                    folded(
                        r::Value::Datetime { days, nanos },
                        &Type::Datetime,
                        &Type::Timestamp,
                        e,
                    ),
                    Folded::To(r::Value::Timestamp(picos)) if picos == want * PS
                ),
                "{what}",
            );
        }
    }

    #[test]
    fn a_zone_the_host_does_not_know_fails_the_fold_and_never_reaches_the_frontier() {
        let bogus = crate::TimeZone::parse("Bogus/Zone").expect("a legal setting");
        let unknown_default = env_resolving(&bogus, &LosAngeles);
        for (value, from, to) in [
            (
                r::Value::String("2020-01-01".into()),
                Type::String,
                Type::Timestamp,
            ),
            (r::Value::Timestamp(0), Type::Timestamp, Type::String),
            (r::Value::Date(19_727), Type::Date, Type::Timestamp),
        ] {
            assert!(
                matches!(folded(value, &from, &to, unknown_default), Folded::Failed),
                "{from} → {to} under a zone the host has no such name for is an ordinary cast \
                 failure — SAFE_CAST answers NULL and CAST errors at execution — and not the \
                 porting frontier",
            );
        }
        assert!(
            matches!(
                folded(
                    r::Value::String("2024-01-05 09:30:00 Bad/Zone".into()),
                    &Type::String,
                    &Type::Timestamp,
                    env_resolving(&crate::TimeZone::utc(), &LosAngeles),
                ),
                Folded::Failed
            ),
            "a bad zone spelled inside the literal fails the same way",
        );
    }

    #[test]
    fn the_absolute_direction_asks_at_the_instant_and_the_civil_direction_at_the_civil_second() {
        let la = crate::TimeZone::parse("America/Los_Angeles").expect("a legal setting");
        let asked = AskedQuestions::default();
        let e = env_resolving(&la, &asked);
        const PS: i128 = 1_000_000_000_000;
        let zone = "America/Los_Angeles";
        let winter = || r::Value::Timestamp(1_704_475_800 * PS);
        let at_the_instant = format!("instant {zone} 1704475800");
        #[rustfmt::skip]
        let cases = [
            (winter(), Type::Timestamp, Type::String, at_the_instant.clone()),
            (winter(), Type::Timestamp, Type::Date, at_the_instant.clone()),
            (winter(), Type::Timestamp, Type::Datetime, at_the_instant.clone()),
            (winter(), Type::Timestamp, Type::Time, at_the_instant),
            (r::Value::Timestamp(-1), Type::Timestamp, Type::Date, format!("instant {zone} -1")),
            (r::Value::Date(19_727), Type::Date, Type::Timestamp, format!("civil {zone} 1704412800")),
            (r::Value::Datetime { days: 19_727, nanos: 34_200_000_000_000, }, Type::Datetime, Type::Timestamp, format!("civil {zone} 1704447000")),
            (r::Value::String("2024-01-05 09:30:00".into()), Type::String, Type::Timestamp, format!("civil {zone} 1704447000")),
        ];
        for (value, from, to, want) in cases {
            folded(value, &from, &to, e);
            assert_eq!(
                asked.drain(),
                [want],
                "{from} → {to}: an absolute value's offset is the one in effect *at the \
                 instant*, and asking for it at the civil time the instant renders as reads \
                 the wrong side of any transition within one offset of it — an error that \
                 cancels for a whole-hour shift and does not for a sub-hour one",
            );
        }
        assert_eq!(
            {
                folded(
                    r::Value::String("2024-01-05 09:30:00 Europe/Berlin".into()),
                    &Type::String,
                    &Type::Timestamp,
                    e,
                );
                asked.drain()
            },
            ["civil Europe/Berlin 1704447000"],
            "a zone written inside the literal is the one asked about, and the default zone is \
             not asked at all",
        );
        #[rustfmt::skip]
        let cases2 = [
            (r::Value::Date(19_727), Type::Date, Type::Datetime),
            (r::Value::Datetime { days: 19_727, nanos: 0, }, Type::Datetime, Type::Date),
            (r::Value::Datetime { days: 19_727, nanos: 0, }, Type::Datetime, Type::Time),
            (r::Value::Date(19_727), Type::Date, Type::String),
            (r::Value::Time(0), Type::Time, Type::String),
            (r::Value::String("2024-01-05 09:30:00".into()), Type::String, Type::Datetime),
            (r::Value::String("2024-01-05 09:30:00Z".into()), Type::String, Type::Timestamp),
        ];
        for (value, from, to) in cases2 {
            folded(value, &from, &to, e);
            assert_eq!(
                asked.drain(),
                Vec::<String>::new(),
                "{from} → {to} carries its own offset or none at all, so it must not consult \
                 the host",
            );
        }
    }

    fn name_of(folded: &Folded) -> &'static str {
        match folded {
            Folded::To(_) => "To",
            Folded::FailedFieldsNulled(_) => "FailedFieldsNulled",
            Folded::Failed => "Failed",
            Folded::Unmodelled => "Unmodelled",
            Folded::NeedsZoneDatabase(_) => "NeedsZoneDatabase",
        }
    }

    #[test]
    fn string_to_decimal_and_decimal_to_double_fold() {
        #[rustfmt::skip]
        let cases = [
            (r::Value::String("1.5555555555".into()), &Type::String, &Type::Numeric, Some(Some(r::Value::Decimal("1.555555556".into())))),
            (r::Value::String("abc".into()), &Type::String, &Type::Numeric, Some(None)),
            (r::Value::Decimal("0.5".into()), &Type::Numeric, &Type::Float64, Some(Some(r::Value::Float64(0.5)))),
        ];
        for (value, from, to, want) in cases {
            assert_eq!(fold(value, from, to), want, "{from} → {to}");
        }
    }

    #[test]
    fn double_to_string_canonicalizes_the_zero_its_encoder_keeps() {
        let s = |v: f64| fold(r::Value::Float64(v), &Type::Float64, &Type::String);
        let string = |t: &str| Some(Some(r::Value::String(t.to_string())));
        assert_eq!(s(-0.0), string("0"));
        assert_eq!(s(0.0), string("0"));
        assert_eq!(crate::encoding::double::render(-0.0), "-0");
        assert_eq!(s(1e15), string("1e+15"));
        assert_eq!(s(5e-324), string("4.94065645841247e-324"));
        assert_eq!(s(f64::NEG_INFINITY), string("-inf"));
        assert_eq!(s(f64::NAN), string("nan"));
    }

    #[test]
    fn a_subsecond_run_is_left_aligned_and_a_long_one_is_refused() {
        assert_eq!(parse_time("00:00:00.1"), Some(100_000_000));
        assert_eq!(parse_time("00:00:00.123456"), Some(123_456_000));
        assert_eq!(parse_time("00:00:00.1234567"), None);
        let utc = crate::TimeZone::utc();
        let ts = |text: &str| matches!(parse_timestamp(text, env(&utc)), TimestampParse::To(_));
        assert!(ts("2020-01-01 00:00:00.123456"));
        assert!(!ts("2020-01-01 00:00:00.1234567"));
        assert_eq!(parse_time("00:00:00."), None);
    }

    #[test]
    fn a_named_zone_is_a_third_answer_and_not_a_rejection() {
        let utc = crate::TimeZone::utc();
        let la = crate::TimeZone::parse("America/Los_Angeles").expect("a legal setting");
        let parse = |text: &str, zone: &crate::TimeZone| match parse_timestamp(text, env(zone)) {
            TimestampParse::To(picos) => Ok(picos),
            TimestampParse::Invalid | TimestampParse::OutOfRange => Err(None),
            TimestampParse::NeedsZoneDatabase(name) => Err(Some(name)),
        };
        const NEW_YEAR_2020: i128 = 1_577_836_800 * 1_000_000_000_000;
        assert_eq!(parse("2020-01-01", &utc), Ok(NEW_YEAR_2020));
        assert_eq!(
            parse("2020-01-01", &la),
            Err(Some("America/Los_Angeles".to_string()))
        );
        assert_eq!(parse("2020-01-01 00:00:00Z", &la), Ok(NEW_YEAR_2020));
        assert_eq!(
            parse("2020-01-01 00:00:00 Europe/Berlin", &utc),
            Err(Some("Europe/Berlin".to_string()))
        );
        assert_eq!(
            parse("2020-01-01 00:00:00 utc", &utc),
            Err(Some("utc".to_string()))
        );
        assert_eq!(parse("2020-13-01", &la), Err(None));
        assert_eq!(parse("garbage", &la), Err(None));
    }
}

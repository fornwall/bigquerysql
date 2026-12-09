use crate::analyzer::functions;
use crate::analyzer::types::{explicit_lit, lit, range_element, resolve_constructor_type};
use crate::analyzer::value;
use crate::ast;
use crate::encoding::decimal::{self, DecimalKind};
use crate::encoding::{interval, range};
use crate::error::{Error, Result};
use crate::function::BuiltinFunction;
use crate::resolved as r;
use crate::types::Type;

fn prefixed_literal_type_name(src: &str, span: crate::Span) -> String {
    let bytes = src.as_bytes();
    let mut end = span.start.min(bytes.len());
    while end < bytes.len() && bytes[end].is_ascii_alphabetic() {
        end += 1;
    }
    src.get(span.start..end)
        .unwrap_or_default()
        .to_ascii_uppercase()
}

pub(in crate::analyzer) fn parse_int_literal(text: &str, negative: bool) -> Option<i64> {
    let hex = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X"));
    let radix = if hex.is_some() { 16 } else { 10 };
    let digits = hex.unwrap_or(text);
    if negative {
        i64::from_str_radix(&format!("-{digits}"), radix).ok()
    } else {
        i64::from_str_radix(digits, radix).ok()
    }
}

pub(in crate::analyzer) fn invalid_int_literal(
    text: &str,
    negative: bool,
    span: crate::Span,
) -> Error {
    let kind = if text.starts_with("0x") || text.starts_with("0X") {
        "hex integer"
    } else {
        "integer"
    };
    let sign = if negative { "-" } else { "" };
    Error::invalid_literal(Some(span), format!("Invalid {kind} literal: {sign}{text}"))
}

pub(in crate::analyzer) fn invalid_float_literal(
    text: &str,
    negative: bool,
    span: crate::Span,
) -> Error {
    let sign = if negative { "-" } else { "" };
    Error::invalid_literal(
        Some(span),
        format!("Invalid floating point literal: {sign}{text}"),
    )
}

pub(super) fn negated_literal(operand: &ast::Expr, span: crate::Span) -> Result<Option<r::Expr>> {
    match operand {
        ast::Expr::IntLiteral { text, .. } => {
            let v = parse_int_literal(text, true)
                .ok_or_else(|| invalid_int_literal(text, true, span))?;
            Ok(Some(lit(r::Value::Int64(v), Type::Int64)))
        }
        ast::Expr::FloatLiteral { text, .. } => {
            let v: f64 = format!("-{text}")
                .parse()
                .map_err(|_| invalid_float_literal(text, true, span))?;
            Ok(Some(lit(r::Value::Float64(v), Type::Float64)))
        }
        _ => Ok(None),
    }
}

pub(super) fn float_literal_image(operand: &ast::Expr) -> Option<std::borrow::Cow<'_, str>> {
    let mut operand = operand;
    loop {
        match operand.unparenthesized() {
            ast::Expr::FloatLiteral { text, .. } => {
                return Some(std::borrow::Cow::Borrowed(text));
            }
            ast::Expr::Unary {
                op: ast::UnaryOp::Plus,
                operand: inner,
                ..
            } => operand = inner,
            ast::Expr::Unary {
                op: ast::UnaryOp::Minus,
                operand: inner,
                ..
            } => {
                return match &**inner {
                    ast::Expr::FloatLiteral { text, .. } => {
                        Some(std::borrow::Cow::Owned(format!("-{text}")))
                    }
                    _ => None,
                };
            }
            _ => return None,
        }
    }
}

fn invalid_temporal_literal(spelling: &str, span: crate::Span) -> Error {
    Error::invalid_literal(Some(span), format!("Invalid {spelling} literal"))
}

impl crate::analyzer::Analyzer<'_> {
    pub(super) fn resolve_interval_expr(
        &mut self,
        value: &ast::Expr,
        part: &ast::Identifier,
        part_to: Option<&ast::Identifier>,
        span: crate::Span,
        scope: &crate::analyzer::Scope,
    ) -> Result<r::Expr> {
        let resolved_value = self.resolve_expr(value, scope)?;
        let date_part = super::extract::resolve_date_part_identifier(part)?;
        let date_part_to = part_to
            .map(super::extract::resolve_date_part_identifier)
            .transpose()?;

        if *resolved_value.ty() == Type::Int64 {
            if let Some(to) = part_to {
                return Err(Error::invalid_clause_argument(
                    Some(to.span),
                    "The INTERVAL keyword followed by an integer expression can only specify a \
                     single datetime field, not a field range. Consider using INTERVAL function \
                     for specifying multiple datetime fields.",
                ));
            }
            let date_part = super::extract::date_part_literal(date_part);
            return functions::resolve_builtin_call(
                functions::Call {
                    function: BuiltinFunction::InternalInterval,
                    written_name: BuiltinFunction::InternalInterval.name(),
                    args: vec![resolved_value, date_part],
                    arg_span: &|_| None,
                    span,
                    env: self.fold_env(),
                    input: functions::CallInput::WRITTEN,
                },
                r::ErrorMode::DefaultErrorMode,
            );
        }

        let r::Expr::Literal {
            value: string_value,
            ty: Type::String,
            ..
        } = &resolved_value
        else {
            return Err(Error::invalid_clause_argument(
                Some(value.span()),
                "Invalid interval literal. Expected INTERVAL keyword to be followed by an INT64 \
                 expression or STRING literal",
            ));
        };

        if matches!(string_value, r::Value::Null) {
            return Ok(lit(r::Value::Null, Type::Interval));
        }
        let r::Value::String(text) = string_value else {
            return Err(Error::unsupported(
                "INTERVAL over a STRING literal whose value is not text",
            ));
        };
        let parsed = match date_part_to {
            None => interval::parse_from_string(text, date_part),
            Some(to) => interval::parse_range_from_string(text, date_part, to),
        };
        match parsed {
            Ok(v) => Ok(lit(
                r::Value::Interval {
                    months: v.months,
                    days: v.days,
                    nanos: v.nanos,
                },
                Type::Interval,
            )),
            Err(message) => Err(Error::invalid_literal(Some(span), message)),
        }
    }

    pub(super) fn resolve_range_literal(
        &mut self,
        ty: &ast::Type,
        value: &ast::Expr,
        span: crate::Span,
    ) -> Result<r::Expr> {
        let resolved_ty = resolve_constructor_type(ty, self.catalog, self.src)?;
        let Type::Range(element) = &resolved_ty else {
            unreachable!("a range literal is written with a `RANGE<…>` type")
        };
        let element = range_element(element)
            .expect("resolving `RANGE<…>` refuses every element type outside the three");
        let ast::Expr::StringLiteral { value: text, .. } = value else {
            return Err(Error::unsupported(
                "a range literal over a non-string body (the grammar admits only a string \
                 literal)",
            ));
        };
        match value::parse_range(text, element, self.fold_env()) {
            Ok(value) => Ok(explicit_lit(r::Value::Range(value), resolved_ty)),
            Err(range::ParseFailure::Rejected(message)) => Err(Error::invalid_literal(
                Some(span),
                format!("Invalid RANGE literal value: {message}"),
            )),
            Err(range::ParseFailure::Undecidable(zone)) => Err(Error::unsupported(format!(
                "`RANGE<TIMESTAMP> '…'` with an endpoint in the time zone `{zone}` (a named \
                 zone's offsets are the IANA database's, which this emulator ships none of; `UTC` \
                 and every fixed offset resolve)"
            ))),
        }
    }

    pub(super) fn resolve_typed_literal(
        &mut self,
        kind: ast::TypedLiteralKind,
        value: &ast::Expr,
        span: crate::Span,
    ) -> Result<r::Expr> {
        let ast::Expr::StringLiteral { value: text, .. } = value else {
            return Err(Error::unsupported(
                "typed literal over a non-string body (the grammar admits only a string literal)",
            ));
        };
        match kind {
            ast::TypedLiteralKind::Date => value::parse_date(text)
                .map(|days| explicit_lit(r::Value::Date(days), Type::Date))
                .ok_or_else(|| invalid_temporal_literal("DATE", span)),
            ast::TypedLiteralKind::Timestamp => {
                match value::parse_timestamp(text, self.fold_env()) {
                    value::TimestampParse::To(picos) => {
                        Ok(explicit_lit(r::Value::Timestamp(picos), Type::Timestamp))
                    }
                    value::TimestampParse::Invalid | value::TimestampParse::OutOfRange => {
                        Err(invalid_temporal_literal("TIMESTAMP", span))
                    }
                    value::TimestampParse::NeedsZoneDatabase(zone) => {
                        Err(Error::unsupported(format!(
                            "`TIMESTAMP '…'` in the time zone `{zone}` (a named zone's offsets are \
                             the IANA database's, which this emulator ships none of; `UTC` and every \
                             fixed offset resolve)"
                        )))
                    }
                }
            }
            ast::TypedLiteralKind::Time => value::parse_time(text)
                .map(|nanos| explicit_lit(r::Value::Time(nanos), Type::Time))
                .ok_or_else(|| invalid_temporal_literal("TIME", span)),
            ast::TypedLiteralKind::Datetime => value::parse_datetime(text)
                .map(|(days, nanos)| {
                    explicit_lit(r::Value::Datetime { days, nanos }, Type::Datetime)
                })
                .ok_or_else(|| invalid_temporal_literal("DATETIME", span)),
            ast::TypedLiteralKind::Numeric | ast::TypedLiteralKind::BigNumeric => {
                let (decimal, ty) = if kind == ast::TypedLiteralKind::Numeric {
                    (DecimalKind::Numeric, Type::Numeric)
                } else {
                    (DecimalKind::BigNumeric, Type::BigNumeric)
                };
                let spelling = prefixed_literal_type_name(self.src, span);
                match decimal::from_string_strict(text, decimal) {
                    Some(image) => Ok(explicit_lit(r::Value::Decimal(image), ty)),
                    None => Err(Error::invalid_literal(
                        Some(span),
                        format!(
                            "Invalid {spelling} literal: {}",
                            crate::encoding::literal::to_string_literal(text)
                        ),
                    )),
                }
            }
            ast::TypedLiteralKind::Json => match crate::encoding::json::normalize(
                text,
                crate::encoding::json::WideNumberMode::Round,
            ) {
                Ok(image) => Ok(explicit_lit(r::Value::Json(image), Type::Json)),
                Err(message) => Err(Error::invalid_literal(
                    Some(span),
                    format!("Invalid JSON literal: {message}"),
                )),
            },
        }
    }
}

impl crate::analyzer::Analyzer<'_> {
    pub(super) fn resolve_simple_literal(&mut self, expr: &ast::Expr) -> Result<r::Expr> {
        match expr {
            ast::Expr::IntLiteral { text, span } => {
                let v = parse_int_literal(text, false)
                    .ok_or_else(|| invalid_int_literal(text, false, *span))?;
                Ok(lit(r::Value::Int64(v), Type::Int64))
            }
            ast::Expr::FloatLiteral { text, span } => {
                let v: f64 = text
                    .parse()
                    .map_err(|_| invalid_float_literal(text, false, *span))?;
                let id = self.record_float_literal_image(*span, false, text);
                Ok(crate::analyzer::types::float_lit(v, id))
            }
            ast::Expr::StringLiteral { value, .. } => {
                Ok(lit(r::Value::String(value.clone()), Type::String))
            }
            ast::Expr::BytesLiteral { value, .. } => {
                Ok(lit(r::Value::Bytes(value.clone()), Type::Bytes))
            }
            ast::Expr::BoolLiteral { value, .. } => Ok(lit(r::Value::Bool(*value), Type::Bool)),
            ast::Expr::NullLiteral { .. } => Ok(lit(r::Value::Null, Type::Int64)),
            _ => unreachable!("only primitive literals reach this resolver"),
        }
    }

    pub(super) fn resolve_system_variable(
        &self,
        path: &ast::PathExpression,
        span: crate::Span,
    ) -> Result<r::Expr> {
        let names = crate::analyzer::name_strs(path);
        let variable = crate::system_variable::resolve(&names, span)?;
        Ok(r::Expr::SystemVariable {
            name_path: variable.name_path(),
            ty: variable.ty().clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::float_literal_image;
    use crate::parse_expression;

    #[test]
    fn the_image_is_the_one_upstream_would_have_cached() {
        for (sql, expected) in [
            ("2.0", Some("2.0")),
            (".5e2", Some(".5e2")),
            ("-2.0", Some("-2.0")),
            ("- 2.0", Some("-2.0")),
            ("1", None),
            ("'2.0'", None),
            ("-1", None),
            ("-(2.0)", None),
            ("- -2.0", None),
            ("(2.0)", Some("2.0")),
            ("(-2.0)", Some("-2.0")),
            ("((-2.0))", Some("-2.0")),
            ("+2.0", Some("2.0")),
            ("+ +2.0", Some("2.0")),
            ("+(2.0)", Some("2.0")),
            ("(+2.0)", Some("2.0")),
            ("+ -2.0", Some("-2.0")),
            ("+(-2.0)", Some("-2.0")),
            ("- +2.0", None),
            ("+ -(2.0)", None),
            ("+1", None),
        ] {
            let parsed = parse_expression(sql).expect("parses");
            assert_eq!(
                float_literal_image(&parsed).as_deref(),
                expected,
                "for `{sql}`"
            );
        }
    }
}

use crate::analyzer::types::{range_element, resolve_constructor_type};
use crate::analyzer::value;
use crate::ascii::AsciiCase as _;
use crate::ast;
use crate::encoding::decimal::{self, DecimalKind};
use crate::encoding::{interval, range, temporal};
use crate::error::{Error, Result};
use crate::function::BuiltinFunction;
use crate::resolved as r;
use crate::types::Type;
use std::borrow::Cow;

fn prefixed_literal_type_name(src: &str, span: crate::Span) -> String {
    let bytes = src.as_bytes();
    let mut end = span.start.min(bytes.len());
    while end < bytes.len() && bytes[end].is_ascii_alphabetic() {
        end += 1;
    }
    src.get(span.start..end).unwrap_or_default().to_upper()
}

/// The value of an integer literal written as `text`, or of one after a minus sign.
pub(in crate::analyzer) fn int_literal(
    value: Option<u64>,
    text: &str,
    negated: bool,
    span: crate::Span,
) -> Result<i64> {
    let signed = |value| {
        if negated {
            0_i64.checked_sub_unsigned(value)
        } else {
            i64::try_from(value).ok()
        }
    };
    value.and_then(signed).ok_or_else(|| {
        let kind = if text.starts_with("0x") || text.starts_with("0X") {
            "hex integer"
        } else {
            "integer"
        };
        let sign = if negated { "-" } else { "" };
        Error::invalid_literal(Some(span), format!("Invalid {kind} literal: {sign}{text}"))
    })
}

/// The text of a float literal, with the sign right before it; parentheses and plus signs around
/// the literal do not count.
pub(super) fn float_literal_text<'s>(
    mut operand: &ast::Expr,
    src: &'s str,
) -> Option<Cow<'s, str>> {
    loop {
        match operand.unparenthesized() {
            ast::Expr::FloatLiteral { span } => return Some(span.text(src).into()),
            ast::Expr::Unary {
                op, operand: inner, ..
            } => match (op, &**inner) {
                (ast::UnaryOp::Plus, inner) => operand = inner,
                (ast::UnaryOp::Minus, ast::Expr::FloatLiteral { span }) => {
                    return Some(format!("-{}", span.text(src)).into());
                }
                _ => return None,
            },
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
            return self.resolve_operator(
                BuiltinFunction::InternalInterval,
                vec![resolved_value, date_part],
                [],
                span,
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
            return Ok(r::Expr::literal(r::Value::Null, Type::Interval));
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
            Ok(interval) => Ok(r::Expr::literal(
                r::Value::Interval(interval),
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
        let resolved_ty = resolve_constructor_type(ty, self.src)?;
        let Type::Range(element) = &resolved_ty else {
            unreachable!("a range literal is written with a `RANGE<…>` type")
        };
        let element = range_element(element)
            .expect("resolving `RANGE<…>` rejects every element type outside the three");
        let ast::Expr::StringLiteral { value: text, .. } = value else {
            return Err(Error::unsupported(
                "a range literal over a non-string body (the grammar admits only a string \
                 literal)",
            ));
        };
        match value::parse_range(text, element, self.fold_env()) {
            Ok(value) => Ok(r::Expr::typed_literal(r::Value::Range(value), resolved_ty)),
            Err(range::ParseFailure::Invalid(message)) => Err(Error::invalid_literal(
                Some(span),
                format!("Invalid RANGE literal value: {message}"),
            )),
            Err(range::ParseFailure::Undecidable(zone)) => Err(Error::unsupported(format!(
                "`RANGE<TIMESTAMP> '…'` with an endpoint in the time zone `{zone}` (a named \
                 zone needs time zone offsets from the caller, and none were supplied; `UTC` \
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
                .map(|days| r::Expr::typed_literal(r::Value::Date(days), Type::Date))
                .ok_or_else(|| invalid_temporal_literal("DATE", span)),
            ast::TypedLiteralKind::Timestamp => {
                match value::parse_timestamp(text, self.fold_env()) {
                    range::Decoded::To(micros) => Ok(r::Expr::typed_literal(
                        r::Value::Timestamp(micros),
                        Type::Timestamp,
                    )),
                    range::Decoded::Invalid | range::Decoded::OutOfRange => {
                        Err(invalid_temporal_literal("TIMESTAMP", span))
                    }
                    range::Decoded::Undecidable(zone) => Err(Error::unsupported(format!(
                        "`TIMESTAMP '…'` in the time zone `{zone}` (a named zone needs time zone \
                             offsets from the caller, and none were supplied; `UTC` and every \
                             fixed offset resolve)"
                    ))),
                }
            }
            ast::TypedLiteralKind::Time => temporal::time_micros(text)
                .map(|micros| r::Expr::typed_literal(r::Value::Time(micros), Type::Time))
                .ok_or_else(|| invalid_temporal_literal("TIME", span)),
            ast::TypedLiteralKind::Datetime => temporal::datetime_micros(text)
                .map(|micros| r::Expr::typed_literal(r::Value::Datetime(micros), Type::Datetime))
                .ok_or_else(|| invalid_temporal_literal("DATETIME", span)),
            ast::TypedLiteralKind::Numeric | ast::TypedLiteralKind::BigNumeric => {
                let (decimal, ty) = if kind == ast::TypedLiteralKind::Numeric {
                    (DecimalKind::Numeric, Type::Numeric)
                } else {
                    (DecimalKind::BigNumeric, Type::BigNumeric)
                };
                let spelling = prefixed_literal_type_name(self.src, span);
                match decimal::from_string_strict(text, decimal) {
                    Some(image) => Ok(r::Expr::typed_literal(r::Value::Decimal(image), ty)),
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
                Ok(image) => Ok(r::Expr::typed_literal(r::Value::Json(image), Type::Json)),
                Err(message) => Err(Error::invalid_literal(
                    Some(span),
                    format!("Invalid JSON literal: {message}"),
                )),
            },
        }
    }
}

impl crate::analyzer::Analyzer<'_> {
    /// Resolves an integer or float literal, or one after a minus sign; `None` for any other
    /// expression.
    pub(super) fn resolve_number_literal(
        &mut self,
        literal: &ast::Expr,
        negated: bool,
        span: crate::Span,
    ) -> Result<Option<r::Expr>> {
        Ok(match literal {
            ast::Expr::IntLiteral {
                value,
                span: digits,
            } => {
                let value = int_literal(*value, digits.text(self.src), negated, span)?;
                Some(r::Expr::literal(r::Value::Int64(value), Type::Int64))
            }
            ast::Expr::FloatLiteral { span: digits } => {
                let text = digits.text(self.src);
                let value: f64 = text.parse().map_err(|_| {
                    let sign = if negated { "-" } else { "" };
                    Error::invalid_literal(
                        Some(span),
                        format!("Invalid floating point literal: {sign}{text}"),
                    )
                })?;
                Some(r::Expr::Literal {
                    value: r::Value::Float64(if negated { -value } else { value }),
                    ty: Type::Float64,
                    has_explicit_type: false,
                    float_literal_id: self.float_literals.record(*digits, negated),
                })
            }
            _ => None,
        })
    }

    pub(super) fn resolve_simple_literal(&mut self, expr: &ast::Expr) -> Result<r::Expr> {
        if let Some(number) = self.resolve_number_literal(expr, false, expr.span())? {
            return Ok(number);
        }
        match expr {
            ast::Expr::StringLiteral { value, .. } => Ok(r::Expr::literal(
                r::Value::String(value.clone()),
                Type::String,
            )),
            ast::Expr::BytesLiteral { value, .. } => Ok(r::Expr::literal(
                r::Value::Bytes(value.clone()),
                Type::Bytes,
            )),
            ast::Expr::BoolLiteral { value, .. } => {
                Ok(r::Expr::literal(r::Value::Bool(*value), Type::Bool))
            }
            ast::Expr::NullLiteral { .. } => Ok(r::Expr::literal(r::Value::Null, Type::Int64)),
            _ => unreachable!("only primitive literals reach this resolver"),
        }
    }

    pub(super) fn resolve_system_variable(
        &self,
        path: &ast::PathExpression,
        span: crate::Span,
    ) -> Result<r::Expr> {
        let names = path.name_strs();
        let variable = crate::system_variable::resolve(&names, span)?;
        Ok(r::Expr::SystemVariable {
            name_path: variable.name_path(),
            ty: variable.ty().clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::float_literal_text;
    use crate::parse_expression;

    #[test]
    fn a_float_literal_keeps_its_text_through_parentheses_and_plus_signs() {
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
                float_literal_text(&parsed, sql).as_deref(),
                expected,
                "for `{sql}`"
            );
        }
    }
}

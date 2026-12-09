use crate::ascii::EqIgnoreCase as _;
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;
use crate::parser::Parser;
use crate::parser::expected::Expectation;
use crate::parser::expr::primary::CastRule;

pub(in crate::parser) enum IntLiteralContext {
    CastOperand,
    Plain,
}

impl Parser<'_> {
    pub(in crate::parser) fn parse_typed_literal(
        &mut self,
        kind: TypedLiteralKind,
    ) -> Result<Expr> {
        let start = self.bump();
        let value = self.parse_string_literal()?;
        let span = start.to(value.span());
        Ok(Expr::TypedLiteral {
            kind,
            value: Box::new(value),
            span,
        })
    }

    pub(super) fn parse_range_literal(&mut self) -> Result<Expr> {
        let ty = Box::new(self.parse_type_without_suffixes()?);
        let value = self.expect_string_literal()?;
        let span = ty.span.to(value.span());
        Ok(Expr::RangeLiteral {
            ty,
            value: Box::new(value),
            span,
        })
    }

    pub(in crate::parser) fn parse_possibly_cast_int_literal_or_parameter(
        &mut self,
    ) -> Result<Expr> {
        let Some(start) = self.eat_keyword_span(kw!("cast")) else {
            return self.parse_int_literal_or_parameter(IntLiteralContext::Plain);
        };
        self.expect_token(&TokenKind::LParen)?;
        let operand = self.parse_int_literal_or_parameter(IntLiteralContext::CastOperand)?;
        self.finish_cast(start, operand, CastRule::RestrictedInt)
    }

    pub(in crate::parser) fn parse_int_literal_or_parameter(
        &mut self,
        context: IntLiteralContext,
    ) -> Result<Expr> {
        if self.at_int_literal_or_parameter() {
            return self.parse_atom();
        }
        if matches!(context, IntLiteralContext::CastOperand) {
            return Err(self.expected_one_of(&[
                Expectation::Text("integer literal"),
                Expectation::Token("@"),
                Expectation::Token("@@"),
                Expectation::Token("?"),
            ]));
        }
        Err(self.unexpected())
    }

    pub(in crate::parser) fn at_int_literal_or_parameter(&self) -> bool {
        self.int_literal_or_parameter_at(0)
    }

    pub(in crate::parser) fn at_parameter(&self, offset: usize) -> bool {
        matches!(
            self.peek_kind(offset),
            Some(
                TokenKind::NamedParameter
                    | TokenKind::SystemVariable
                    | TokenKind::PositionalParameter
                    | TokenKind::DoubleAt
            )
        ) || (self.peek_token(offset, &TokenKind::AtSign) && !self.at_hint_at(offset))
    }

    pub(in crate::parser) fn int_literal_or_parameter_at(&self, offset: usize) -> bool {
        matches!(self.peek_kind(offset), Some(TokenKind::IntLiteral)) || self.at_parameter(offset)
    }

    pub(in crate::parser) fn at_string_literal_or_parameter(&self) -> bool {
        self.at_string_literal() || self.at_parameter(0)
    }

    pub(in crate::parser) fn parse_string_literal_or_parameter(&mut self) -> Result<Expr> {
        if self.at_string_literal() {
            return self.parse_string_literal();
        }
        if self.at_parameter(0) {
            return self.parse_atom();
        }
        Err(self.expected_one_of(&[
            Expectation::Text("string literal"),
            Expectation::Token("@"),
            Expectation::Token("@@"),
            Expectation::Token("?"),
        ]))
    }

    pub(in crate::parser) fn expect_string_literal(&mut self) -> Result<Expr> {
        if !self.at_string_literal() {
            return Err(self.expected_one_of(&[Expectation::Text("string literal")]));
        }
        self.parse_string_literal()
    }

    pub(in crate::parser) fn parse_string_literal(&mut self) -> Result<Expr> {
        let (components, decoded, span) = self.parse_concatenated_literal(
            "string",
            |kind| matches!(kind, TokenKind::StringLiteral { .. }),
            |kind| match kind {
                TokenKind::StringLiteral { value, .. } => Some(std::mem::take(value)),
                _ => None,
            },
            |value, part| value.push_str(&part),
        )?;
        Ok(Expr::StringLiteral {
            components,
            value: decoded,
            span,
        })
    }

    pub(super) fn parse_bytes_literal(&mut self) -> Result<Expr> {
        let (components, decoded, span) = self.parse_concatenated_literal(
            "bytes",
            |kind| matches!(kind, TokenKind::BytesLiteral { .. }),
            |kind| match kind {
                TokenKind::BytesLiteral { value, .. } => Some(std::mem::take(value)),
                _ => None,
            },
            |value, part| value.extend_from_slice(&part),
        )?;
        Ok(Expr::BytesLiteral {
            components,
            value: decoded,
            span,
        })
    }

    fn parse_concatenated_literal<T: Default>(
        &mut self,
        noun: &str,
        at: fn(&TokenKind) -> bool,
        take: fn(&mut TokenKind) -> Option<T>,
        append: fn(&mut T, T),
    ) -> Result<(Vec<LiteralComponent>, T, Span)> {
        let mut components = Vec::new();
        let mut decoded = None;
        let mut span = self.span();
        let mut prev_end: Option<usize> = None;
        while at(self.kind()) {
            let sp = self.span();
            if prev_end == Some(sp.start) {
                return Err(self.error(
                    sp,
                    format!(
                        "concatenated {noun} literals must be separated by whitespace or comments"
                    ),
                ));
            }
            let value = self
                .take_kind_when(take)
                .expect("literal probe and extractor must agree");
            span = span.to(sp);
            prev_end = Some(sp.end);
            match &mut decoded {
                Some(decoded) => append(decoded, value),
                None => decoded = Some(value),
            }
            components.push(LiteralComponent { span: sp });
        }
        if matches!(
            self.kind(),
            TokenKind::StringLiteral { .. } | TokenKind::BytesLiteral { .. }
        ) {
            return Err(self.error(
                self.span(),
                "string and bytes literals cannot be concatenated.",
            ));
        }
        Ok((components, decoded.unwrap_or_default(), span))
    }
}

pub(in crate::parser) fn typed_literal_kind(name: &str) -> Option<TypedLiteralKind> {
    const PREFIXES: &[(&str, TypedLiteralKind)] = &[
        ("date", TypedLiteralKind::Date),
        ("datetime", TypedLiteralKind::Datetime),
        ("time", TypedLiteralKind::Time),
        ("timestamp", TypedLiteralKind::Timestamp),
        ("numeric", TypedLiteralKind::Numeric),
        ("decimal", TypedLiteralKind::Numeric),
        ("bignumeric", TypedLiteralKind::BigNumeric),
        ("bigdecimal", TypedLiteralKind::BigNumeric),
        ("json", TypedLiteralKind::Json),
    ];
    PREFIXES
        .iter()
        .find(|(prefix, _)| name.eq_ignore_case(prefix))
        .map(|&(_, kind)| kind)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literals_reuse_the_first_decoded_buffer_when_it_has_capacity() {
        for sql in [
            r"'\u0061\u0062'",
            r"'\u0061\u0062' 'c'",
            r"b'\x61\x62'",
            r"b'\x61\x62' b'c'",
        ] {
            let tokens = crate::lexer::lex(sql).unwrap();
            let (original, capacity) = match &tokens[0].kind {
                TokenKind::StringLiteral { value } => (value.as_ptr(), value.capacity()),
                TokenKind::BytesLiteral { value } => (value.as_ptr(), value.capacity()),
                _ => unreachable!(),
            };
            let mut parser = Parser::new(tokens, sql, "expression", 0);
            let parsed = if sql.starts_with('b') {
                parser.parse_bytes_literal()
            } else {
                parser.parse_string_literal()
            }
            .unwrap();
            let value = match &parsed {
                Expr::StringLiteral { value, .. } => value.as_bytes(),
                Expr::BytesLiteral { value, .. } => value.as_slice(),
                _ => unreachable!(),
            };
            assert!(capacity >= value.len());
            assert_eq!(value.as_ptr(), original, "{sql}");
        }
    }

    #[test]
    fn adjacent_literal_rejection_leaves_the_token_before_a_deferred_lex_error() {
        for sql in ["'a''b' 'unclosed", "b'a'b'b' b'unclosed"] {
            let error = crate::parser::parse_expression(sql).unwrap_err();
            assert_eq!(error.kind(), crate::ErrorKind::Parse, "{error:?}");
            assert_eq!(
                error.span().unwrap().start,
                if sql.starts_with('b') { 4 } else { 3 }
            );
        }
    }
}

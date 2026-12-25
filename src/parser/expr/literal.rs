use crate::ascii::EqIgnoreCase as _;
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::kw;
use crate::lexer::string::literal_value;
use crate::lexer::token::TokenKind;
use crate::parser::Parser;

impl Parser<'_> {
    pub(crate) fn parse_typed_literal(&mut self, kind: TypedLiteralKind) -> Result<Expr> {
        let start = self.bump();
        let value = self.parse_string_literal()?;
        let span = start.to(value.span_with_parentheses());
        Ok(Expr::TypedLiteral {
            kind,
            value: Box::new(value),
            span,
        })
    }

    pub(super) fn parse_range_literal(&mut self) -> Result<Expr> {
        let ty = Box::new(self.parse_type_without_suffixes()?);
        let value = self.expect_string_literal()?;
        let span = ty.span.to(value.span_with_parentheses());
        Ok(Expr::RangeLiteral {
            ty,
            value: Box::new(value),
            span,
        })
    }

    pub(crate) fn parse_possibly_cast_int_literal_or_parameter(&mut self) -> Result<Expr> {
        let Some(start) = self.eat_span(kw::CAST) else {
            return self.parse_int_literal_or_parameter();
        };
        self.expect(TokenKind::LParen)?;
        if !self.int_literal_or_parameter_at(0) {
            return Err(self.expected_one_of(&["integer literal", "@", "@@", "?"]));
        }
        let operand = self.parse_atom()?;
        self.finish_cast(start, operand, false, &[")"])
    }

    pub(crate) fn parse_int_literal_or_parameter(&mut self) -> Result<Expr> {
        if !self.int_literal_or_parameter_at(0) {
            return Err(self.unexpected());
        }
        self.parse_atom()
    }

    pub(crate) fn at_parameter(&self, offset: usize) -> bool {
        matches!(
            self.peek_kind(offset),
            TokenKind::NamedParameter
                | TokenKind::SystemVariable
                | TokenKind::PositionalParameter
                | TokenKind::DoubleAt
        ) || (self.at_nth(offset, TokenKind::AtSign) && !self.at_hint_at(offset))
    }

    pub(crate) fn int_literal_or_parameter_at(&self, offset: usize) -> bool {
        self.at_nth(offset, TokenKind::IntLiteral) || self.at_parameter(offset)
    }

    pub(crate) fn at_string_literal_or_parameter(&self) -> bool {
        self.at(TokenKind::StringLiteral) || self.at_parameter(0)
    }

    pub(crate) fn parse_string_literal_or_parameter(&mut self) -> Result<Expr> {
        if !self.at_string_literal_or_parameter() {
            return Err(self.expected_one_of(&["string literal", "@", "@@", "?"]));
        }
        self.parse_atom()
    }

    pub(crate) fn expect_string_literal(&mut self) -> Result<Expr> {
        if !self.at(TokenKind::StringLiteral) {
            return Err(self.expected(TokenKind::StringLiteral));
        }
        self.parse_string_literal()
    }

    pub(crate) fn parse_string_literal(&mut self) -> Result<Expr> {
        let (components, value, span) =
            self.parse_concatenated_literal(TokenKind::StringLiteral, "string")?;
        Ok(Expr::StringLiteral {
            components,
            value: String::from_utf8(value)
                .expect("an escape in a string literal denotes a character"),
            span,
        })
    }

    pub(super) fn parse_bytes_literal(&mut self) -> Result<Expr> {
        let (components, value, span) =
            self.parse_concatenated_literal(TokenKind::BytesLiteral, "bytes")?;
        Ok(Expr::BytesLiteral {
            components,
            value,
            span,
        })
    }

    /// Parses the literal at the cursor and those after it.
    fn parse_concatenated_literal(
        &mut self,
        kind: TokenKind,
        noun: &str,
    ) -> Result<(LiteralComponents, Vec<u8>, Span)> {
        let first = self.bump();
        let mut value = literal_value(self.text(first));
        let mut others = Vec::new();
        while self.at(kind) {
            let part = self.span();
            if self.prev_span().end == part.start {
                return Err(self.error(
                    part,
                    format!(
                        "concatenated {noun} literals must be separated by whitespace or comments"
                    ),
                ));
            }
            self.bump();
            value.extend(literal_value(self.text(part)));
            others.push(LiteralComponent { span: part });
        }
        if self.at([TokenKind::StringLiteral, TokenKind::BytesLiteral]) {
            return Err(self.error(
                self.span(),
                "string and bytes literals cannot be concatenated.",
            ));
        }
        let components = (LiteralComponent { span: first }, others);
        Ok((components, value, first.to(self.prev_span())))
    }
}

pub(crate) fn typed_literal_kind(name: &str) -> Option<TypedLiteralKind> {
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

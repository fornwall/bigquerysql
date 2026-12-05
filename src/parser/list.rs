use super::Parser;
use super::expected::Expectation;
use crate::error::{Error, Result, Span};
use crate::lexer::token::TokenKind;

pub(super) fn list_span<T>(items: &[T], span_of: impl Fn(&T) -> Span) -> Span {
    let first = items.first().expect("a parsed list is never empty");
    let last = items.last().expect("a parsed list is never empty");
    span_of(first).to(span_of(last))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ListCloser {
    Paren,
    Angle,
    Brace,
}

impl Parser<'_> {
    pub(super) fn comma_separated<T>(
        &mut self,
        mut f: impl FnMut(&mut Self) -> Result<T>,
    ) -> Result<Vec<T>> {
        let first = f(self)?;
        if !self.at_comma() {
            return Ok(vec![first]);
        }
        let mut items = Vec::with_capacity(4);
        items.push(first);
        while self.eat_token(&TokenKind::Comma) {
            items.push(f(self)?);
        }
        Ok(items)
    }

    pub(super) fn comma_list_in_parens<T>(
        &mut self,
        f: impl FnMut(&mut Self) -> Result<T>,
    ) -> Result<(Vec<T>, Span)> {
        let open = self.expect_token(&TokenKind::LParen)?;
        let items = self.comma_separated(f)?;
        let close = self.expect_list_close(ListCloser::Paren)?;
        Ok((items, open.to(close)))
    }

    pub(super) fn comma_separated_with_trailing_comma<T>(
        &mut self,
        mut f: impl FnMut(&mut Self) -> Result<T>,
        starts: impl Fn(&Self) -> bool,
    ) -> Result<(Vec<T>, Option<Span>)> {
        let mut items = vec![f(self)?];
        let mut trailing_comma = None;
        while self.at_comma() {
            let comma = self.bump();
            if !starts(self) {
                trailing_comma = Some(comma);
                break;
            }
            items.push(f(self)?);
        }
        Ok((items, trailing_comma))
    }

    pub(super) fn comma_separated_until<T>(
        &mut self,
        closer: &TokenKind,
        f: impl FnMut(&mut Self) -> Result<T>,
    ) -> Result<Vec<T>> {
        if self.at_token(closer) {
            return Ok(Vec::new());
        }
        self.comma_separated(f)
    }

    pub(super) fn comma_separated_until_naming_closer<T>(
        &mut self,
        closer: &TokenKind,
        f: impl FnMut(&mut Self) -> Result<T>,
    ) -> Result<Vec<T>> {
        let opening = self.mark();
        self.comma_separated_until(closer, f).map_err(|err| {
            if !self.consumed_since(opening) && self.is_bare_unexpected_at_cursor(&err) {
                self.expected_token(closer)
            } else {
                err
            }
        })
    }

    fn is_bare_unexpected_at_cursor(&self, err: &Error) -> bool {
        matches!(
            err,
            Error::Parse { span, prefixed: true, .. }
                if *span == self.cursor_error_span()
                    && err.message_bytes().strip_prefix(b"Unexpected ")
                        .is_some_and(|description| description == self.desc_bytes().as_ref())
        )
    }

    pub(super) fn expect_list_close(&mut self, closer: ListCloser) -> Result<Span> {
        let (at_closer, token) = match closer {
            ListCloser::Paren => (self.at_rparen(), ")"),
            ListCloser::Angle => (self.at_template_close(), ">"),
            ListCloser::Brace => (self.at_token(&TokenKind::RBrace), "}"),
        };
        if !at_closer {
            return Err(self.expected_one_of(&[Expectation::Token(token), Expectation::Token(",")]));
        }
        match closer {
            ListCloser::Angle => self.expect_template_close(),
            _ => Ok(self.bump()),
        }
    }

    pub(super) fn expect_paren_after_single_expression(&mut self) -> Result<Span> {
        if !self.at_rparen() {
            return Err(self.expected_one_of(&[Expectation::Token(",")]));
        }
        Ok(self.bump())
    }

    pub(super) fn at_template_close(&self) -> bool {
        matches!(self.kind(), TokenKind::Gt | TokenKind::Shr)
    }

    pub(super) fn expect_template_close(&mut self) -> Result<Span> {
        if self.at_token(&TokenKind::Shr) {
            self.repair_angle_run();
        }
        self.expect_token(&TokenKind::Gt)
    }
}

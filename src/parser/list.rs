use super::Parser;
use crate::ast::visit::NodeSpan;
use crate::error::{Error, ErrorKind, Result, Span};
use crate::lexer::token::TokenKind;

/// The span from the first of `items`, of which there is at least one, to the last.
pub(super) fn list_span<T: NodeSpan>(items: &[T]) -> Span {
    items[0].node_span().to(items[items.len() - 1].node_span())
}

impl Parser<'_> {
    pub(super) fn comma_separated<T>(
        &mut self,
        mut f: impl FnMut(&mut Self) -> Result<T>,
    ) -> Result<Vec<T>> {
        let first = f(self)?;
        if !self.at(TokenKind::Comma) {
            return Ok(vec![first]);
        }
        let mut items = Vec::with_capacity(4);
        items.push(first);
        while self.eat(TokenKind::Comma) {
            items.push(f(self)?);
        }
        Ok(items)
    }

    pub(super) fn comma_list_in_parens<T>(
        &mut self,
        f: impl FnMut(&mut Self) -> Result<T>,
    ) -> Result<(Vec<T>, Span)> {
        let open = self.expect(TokenKind::LParen)?;
        let items = self.comma_separated(f)?;
        let close = self.expect_list_close(TokenKind::RParen)?;
        Ok((items, open.to(close)))
    }

    pub(super) fn comma_separated_with_trailing_comma<T>(
        &mut self,
        mut f: impl FnMut(&mut Self) -> Result<T>,
        starts: impl Fn(&Self) -> bool,
    ) -> Result<(Vec<T>, Option<Span>)> {
        let mut items = vec![f(self)?];
        let mut trailing_comma = None;
        while self.at(TokenKind::Comma) {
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
        closer: TokenKind,
        f: impl FnMut(&mut Self) -> Result<T>,
    ) -> Result<Vec<T>> {
        if self.at(closer) {
            return Ok(Vec::new());
        }
        self.comma_separated(f)
    }

    pub(super) fn comma_separated_until_naming_closer<T>(
        &mut self,
        closer: TokenKind,
        f: impl FnMut(&mut Self) -> Result<T>,
    ) -> Result<Vec<T>> {
        let start = self.mark();
        self.comma_separated_until(closer, f).map_err(|err| {
            if self.mark() == start && self.is_bare_unexpected_at_cursor(&err) {
                self.expected(closer)
            } else {
                err
            }
        })
    }

    fn is_bare_unexpected_at_cursor(&self, err: &Error) -> bool {
        err.kind() == ErrorKind::Parse
            && err.span() == Some(self.cursor_error_span())
            && err.message().strip_prefix("Syntax error: Unexpected ")
                == Some(&self.describe_current())
    }

    /// Consumes the token that ends a list, where a `,` would also have been valid.
    pub(super) fn expect_list_close(&mut self, closer: TokenKind) -> Result<Span> {
        if !self.at(closer) {
            return Err(self.expected([closer, TokenKind::Comma]));
        }
        Ok(self.bump())
    }

    /// Parses `( ... )` around what `f` parses, and returns the span with the parentheses.
    pub(super) fn parenthesized<T>(
        &mut self,
        f: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<(T, Span)> {
        let open = self.expect(TokenKind::LParen)?;
        let inner = f(self)?;
        let close = self.expect(TokenKind::RParen)?;
        Ok((inner, open.to(close)))
    }

    pub(super) fn expect_paren_after_single_expression(&mut self) -> Result<Span> {
        if !self.at(TokenKind::RParen) {
            return Err(self.expected_one_of(&[","]));
        }
        Ok(self.bump())
    }
}

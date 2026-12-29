use super::Parser;
use crate::error::Span;
use crate::lexer::token::TokenKind;

impl Parser<'_> {
    pub(super) fn comma_separated<T>(&mut self, item: impl FnMut(&mut Self) -> T) -> Vec<T> {
        self.comma_separated_with_trailing_comma(item, |_| true).0
    }

    pub(super) fn comma_list_in_parens<T>(
        &mut self,
        item: impl FnMut(&mut Self) -> T,
    ) -> (Vec<T>, Span) {
        let open = self.expect(TokenKind::LParen);
        let items = self.comma_separated(item);
        let close = self.expect_list_close(TokenKind::RParen);
        (items, open.to(close))
    }

    /// Parses items up to one that no comma follows, or whose comma nothing that `starts` an
    /// item follows. The span is that comma's.
    pub(super) fn comma_separated_with_trailing_comma<T>(
        &mut self,
        mut item: impl FnMut(&mut Self) -> T,
        starts: impl Fn(&Self) -> bool,
    ) -> (Vec<T>, Option<Span>) {
        let first = item(self);
        if !self.at(TokenKind::Comma) {
            return (vec![first], None);
        }
        let mut items = Vec::with_capacity(4);
        items.push(first);
        while let Some(comma) = self.eat_span(TokenKind::Comma) {
            if !starts(self) {
                return (items, Some(comma));
            }
            items.push(item(self));
        }
        (items, None)
    }

    /// Parses items up to `closer`, of which there may be none.
    pub(super) fn comma_separated_until<T>(
        &mut self,
        closer: TokenKind,
        item: impl FnMut(&mut Self) -> T,
    ) -> Vec<T> {
        if self.at(closer) {
            return Vec::new();
        }
        self.comma_separated(item)
    }

    /// [`Self::comma_separated_until`], whose error for a token that starts no item names
    /// `closer`.
    pub(super) fn comma_separated_until_naming_closer<T>(
        &mut self,
        closer: TokenKind,
        item: impl FnMut(&mut Self) -> T,
    ) -> Vec<T> {
        self.list_start = Some((self.mark(), closer));
        self.comma_separated_until(closer, item)
    }

    /// Consumes the token that ends a list, where a `,` would also have been valid.
    pub(super) fn expect_list_close(&mut self, closer: TokenKind) -> Span {
        if !self.at(closer) {
            self.fail_expected([closer, TokenKind::Comma]);
        }
        self.bump()
    }

    /// Parses `( ... )` around what `f` parses, and returns the span with the parentheses.
    pub(super) fn parenthesized<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> (T, Span) {
        let open = self.expect(TokenKind::LParen);
        let inner = f(self);
        let close = self.expect(TokenKind::RParen);
        (inner, open.to(close))
    }

    pub(super) fn expect_paren_after_single_expression(&mut self) -> Span {
        if !self.at(TokenKind::RParen) {
            self.fail_expected_one_of(&[","]);
        }
        self.bump()
    }
}

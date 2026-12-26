use super::Parser;
use crate::error::{Error, Result};
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;

/// How GoogleSQL's lexer reads a `TABLE` behind one or more `(`, which depends on the token
/// before the parentheses: as opening a `TABLE name` query, or as a plain word no query
/// starts with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ParenLookback {
    /// `TABLE` opens a query.
    OpensQuery,
    /// The tokens after `TABLE` decide.
    Lookahead,
    /// `TABLE` directly after a single `(` is a plain word; behind more, the tokens after
    /// it decide.
    ForcesPlain,
}

impl Parser<'_> {
    pub(super) fn past_optional_outer(&self, offset: usize) -> usize {
        offset + 1 + usize::from(self.at_nth(offset + 1, kw::OUTER))
    }

    pub(super) fn past_matching_rparen(&self, offset: usize) -> usize {
        if !self.at_nth(offset, TokenKind::LParen) {
            return offset;
        }
        let close = self.find_rparen(offset + 1);
        close + usize::from(self.at_nth(close, TokenKind::RParen))
    }

    /// From inside a group, find its closing `)` or the end of input.
    fn find_rparen(&self, mut offset: usize) -> usize {
        let mut depth = 0usize;
        loop {
            match self.peek_kind(offset) {
                TokenKind::LParen => depth += 1,
                TokenKind::RParen if depth == 0 => return offset,
                TokenKind::RParen => depth -= 1,
                TokenKind::Eof => return offset,
                _ => {}
            }
            offset += 1;
        }
    }

    /// A nested query stays a query only if the tokens after each inner `)` allow it.
    /// In `FROM` the alternative is a join, and in an expression it is a scalar subquery.
    pub(super) fn paren_opens_query_if(
        &self,
        offset: usize,
        continues: impl Fn(usize) -> bool,
    ) -> bool {
        let depth = self.leading_lparens_at(offset);
        debug_assert!(depth > 0);
        let mut inner = offset + depth;
        if !self.peek_query_head(inner) && !self.at_table_clause_open(inner) {
            return false;
        }
        for _ in 1..depth {
            let close = self.find_rparen(inner);
            if self.at_nth(close, TokenKind::Eof) {
                break;
            }
            inner = close + 1;
            if !continues(inner) {
                return false;
            }
        }
        true
    }

    pub(super) fn paren_opens_query(&self, offset: usize) -> bool {
        self.paren_opens_query_if(offset, |after| {
            self.query_continues_at(after) || self.at_nth(after, [kw::AS, kw::FOR])
        })
    }

    pub(super) fn query_continues_at(&self, offset: usize) -> bool {
        self.set_operation_starts_at(offset)
            || self.at_nth(offset, [TokenKind::RParen, TokenKind::PipeOperator])
            || self.at_nth(offset, [kw::ORDER, kw::LIMIT])
    }

    pub(super) fn peek_query_head(&self, offset: usize) -> bool {
        self.at_nth(offset, [kw::SELECT, kw::FROM])
            || (self.at_nth(offset, kw::WITH) && !self.peek_with_expression(offset))
    }

    /// Whether `WITH ( name AS` at `offset` opens a WITH expression. GoogleSQL's lookahead
    /// reads that WITH as the expression's own keyword everywhere, so it never opens a query,
    /// not even directly inside a parenthesis.
    pub(super) fn peek_with_expression(&self, offset: usize) -> bool {
        self.at_nth(offset, kw::WITH)
            && self.at_nth(offset + 1, TokenKind::LParen)
            && self.identifier_at(offset + 2)
            && self.at_nth(offset + 3, kw::AS)
    }

    pub(super) fn at_table_clause_open(&self, offset: usize) -> bool {
        self.at_nth(offset, kw::TABLE)
            && match self.peek_kind(offset + 1) {
                TokenKind::StringLiteral => true,
                TokenKind::Identifier { .. } => match self.peek_kind(offset + 2) {
                    TokenKind::Dot | TokenKind::RParen => true,
                    TokenKind::LParen => !self.at_nth(offset + 1, [kw::PIVOT, kw::UNPIVOT]),
                    TokenKind::Keyword(
                        kw::WHERE | kw::UNION | kw::INTERSECT | kw::ORDER | kw::LIMIT | kw::AT,
                    ) => true,
                    _ => false,
                },
                _ => false,
            }
    }

    pub(super) fn leading_lparens_at(&self, offset: usize) -> usize {
        let mut parens = 0;
        while self.at_nth(offset + parens, TokenKind::LParen) {
            parens += 1;
        }
        parens
    }

    pub(super) fn unexpected_table_after_parens(&self, parens: usize) -> Error {
        self.error(self.peek_span(parens), "Unexpected keyword TABLE")
    }

    pub(super) fn reject_plain_table_behind_parens(&self, lookback: ParenLookback) -> Result<()> {
        match self.plain_table_behind_parens(lookback) {
            Some(parens) => Err(self.unexpected_table_after_parens(parens)),
            None => Ok(()),
        }
    }

    /// The number of `(` before a `TABLE` at the cursor that GoogleSQL's lexer reads as a
    /// plain word, which no query can start with.
    pub(super) fn plain_table_behind_parens(&self, lookback: ParenLookback) -> Option<usize> {
        let parens = self.leading_lparens_at(0);
        if parens == 0 || !self.at_nth(parens, kw::TABLE) {
            return None;
        }
        let opens_query = match lookback {
            ParenLookback::OpensQuery => true,
            ParenLookback::ForcesPlain if parens == 1 => false,
            ParenLookback::ForcesPlain | ParenLookback::Lookahead => {
                self.at_table_clause_open(parens)
            }
        };
        (!opens_query).then_some(parens)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn past_matching_rparen(sql: &str, from: usize) -> usize {
        Parser::new(crate::lexer::lex(sql, 0).0, sql, "statement", 0).past_matching_rparen(from)
    }

    #[rustfmt::skip]
    const CASES: &[(&str, usize, usize)] = &[
        ("select ) )", 0, 0),
        ("select ) )", 1, 1),
        ("select 1", 99, 99),
        ("(1) x", 0, 3),
        ("((1)) x", 0, 5),
    ];

    #[test]
    fn past_matching_rparen_returns_the_match_or_the_offset_itself() {
        for (sql, from, answer) in CASES {
            let context = format!("{sql:?} at {from}");
            assert_eq!(past_matching_rparen(sql, *from), *answer, "{context}");
        }
        let end = past_matching_rparen("((1)", 0);
        assert!(end >= 4, "an unbalanced input scans to the end, got {end}");
    }
}

use super::Parser;
use crate::error::{Error, Result};
use crate::lexer::keyword::{Keyword, kw};
use crate::lexer::token::TokenKind;
use std::ops::ControlFlow;

const TABLE_CLAUSE_CONTINUES: [Keyword; 5] =
    [kw::WHERE, kw::UNION, kw::INTERSECT, kw::ORDER, kw::LIMIT];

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
        if self.at_nth(offset + 1, kw::OUTER) {
            offset + 2
        } else {
            offset + 1
        }
    }

    pub(super) fn past_matching_rparen(&self, offset: usize) -> usize {
        if !self.at_nth(offset, TokenKind::LParen) {
            return offset;
        }
        let mut depth = 0usize;
        let mut i = offset;
        loop {
            match self.peek_kind(i) {
                TokenKind::LParen => depth += 1,
                TokenKind::RParen => {
                    depth -= 1;
                    if depth == 0 {
                        return i + 1;
                    }
                }
                TokenKind::Eof => return i,
                _ => {}
            }
            i += 1;
        }
    }

    /// Decides what the stack of `(` at `offset` opens, innermost first: `seed` judges the
    /// offset past the last `(`, and `step` revises the decision at each enclosing level,
    /// given the offset after that level's `)`, until it breaks or the levels run out.
    pub(super) fn resolve_nested_parens<T>(
        &self,
        offset: usize,
        seed: impl FnOnce(usize) -> T,
        mut step: impl FnMut(T, usize) -> ControlFlow<T, T>,
    ) -> T {
        debug_assert!(
            self.at_nth(offset, TokenKind::LParen),
            "resolve_nested_parens starts on a `(`"
        );
        let depth = self.leading_lparens_at(offset);
        let mut decision = seed(offset + depth);

        let mut i = offset + depth;
        let mut nesting = depth;
        for level in (1..depth).rev() {
            while nesting > level {
                match self.peek_kind(i) {
                    TokenKind::LParen => nesting += 1,
                    TokenKind::RParen => nesting -= 1,
                    TokenKind::Eof => return decision,
                    _ => {}
                }
                i += 1;
            }
            match step(decision, i) {
                ControlFlow::Continue(next) => decision = next,
                ControlFlow::Break(last) => return last,
            }
        }
        decision
    }

    pub(super) fn paren_opens_query(&self, offset: usize) -> bool {
        self.resolve_nested_parens(
            offset,
            |inner| self.peek_query_head(inner) || self.at_table_clause_open(inner),
            |inner_is_query, after_group| {
                if !inner_is_query {
                    return ControlFlow::Break(false);
                }
                ControlFlow::Continue(
                    self.set_operation_starts_at(after_group)
                        || self.query_continues_at(after_group),
                )
            },
        )
    }

    fn query_continues_at(&self, offset: usize) -> bool {
        matches!(
            self.peek_kind(offset),
            TokenKind::RParen | TokenKind::PipeOperator
        ) || self.at_nth(offset, kw::AS)
            || self.at_nth(offset, kw::ORDER)
            || self.at_nth(offset, kw::LIMIT)
            || self.at_nth(offset, kw::FOR)
    }

    pub(super) fn peek_query_head(&self, offset: usize) -> bool {
        self.at_nth(offset, kw::SELECT)
            || (self.at_nth(offset, kw::WITH) && !self.peek_with_expression(offset))
            || self.at_nth(offset, kw::FROM)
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
        if !self.at_nth(offset, kw::TABLE) {
            return false;
        }
        if !self.identifier_at(offset + 1) {
            return false;
        }
        match self.peek_kind(offset + 2) {
            TokenKind::Keyword(k) if TABLE_CLAUSE_CONTINUES.contains(&k) => true,
            TokenKind::Dot | TokenKind::RParen => true,
            TokenKind::LParen => {
                !(self.at_nth(offset + 1, kw::PIVOT) || self.at_nth(offset + 1, kw::UNPIVOT))
            }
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
        let retagged = match lookback {
            ParenLookback::OpensQuery => true,
            ParenLookback::ForcesPlain if parens == 1 => false,
            ParenLookback::ForcesPlain | ParenLookback::Lookahead => {
                self.at_table_clause_open(parens)
            }
        };
        (!retagged).then_some(parens)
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

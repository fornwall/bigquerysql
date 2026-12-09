//! The parser's token list. Re-lexing replaces tokens at the cursor as parsing moves
//! forward, so the list keeps its free slots there: each edit moves only the tokens
//! between it and the previous edit, instead of every token after it.

use std::ops::{Index, IndexMut, Range};

use crate::Span;
use crate::lexer::token::{Token, TokenKind};

#[cfg(test)]
thread_local! {
    pub(super) static TOKEN_MOVE_CHARGES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Tokens indexed in input order, with the free slots (the gap) kept where the last
/// edit happened.
#[derive(Debug, Default)]
pub(in crate::parser) struct Tokens {
    items: Vec<Token>,
    gap: Range<usize>,
}

impl From<Vec<Token>> for Tokens {
    fn from(items: Vec<Token>) -> Self {
        let end = items.len();
        Self {
            items,
            gap: end..end,
        }
    }
}

fn empty_slot() -> Token {
    Token {
        kind: TokenKind::Eof,
        span: Span::new(0, 0),
    }
}

impl Tokens {
    #[cfg(test)]
    pub(in crate::parser) fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[cfg(test)]
    pub(in crate::parser) fn capacity(&self) -> usize {
        self.items.capacity()
    }

    pub(super) fn len(&self) -> usize {
        self.items.len() - self.gap.len()
    }

    // Every token access in the parser inlines this, so it avoids `Range::len`'s
    // saturating subtraction (the gap is never inverted) and leaves one select.
    fn physical_index(&self, index: usize) -> usize {
        let skipped = if index < self.gap.start {
            0
        } else {
            self.gap.end - self.gap.start
        };
        index + skipped
    }

    pub(super) fn get(&self, index: usize) -> Option<&Token> {
        self.items.get(self.physical_index(index))
    }

    pub(super) fn range(
        &self,
        range: Range<usize>,
    ) -> impl DoubleEndedIterator<Item = &Token> + ExactSizeIterator {
        range.map(|index| &self[index])
    }

    fn move_gap(&mut self, at: usize) {
        assert!(at <= self.len());
        let width = self.gap.len();
        if width != 0 {
            #[cfg(test)]
            TOKEN_MOVE_CHARGES.set(TOKEN_MOVE_CHARGES.get() + self.gap.start.abs_diff(at));
            if at < self.gap.start {
                for index in (at..self.gap.start).rev() {
                    self.items.swap(index, index + width);
                }
            } else {
                for index in self.gap.start..at {
                    self.items.swap(index, index + width);
                }
            }
        }
        self.gap = at..at + width;
    }

    fn grow_gap(&mut self) {
        debug_assert!(self.gap.is_empty());
        let at = self.gap.start;
        let start = self.items.len();
        #[cfg(test)]
        let previous_capacity = self.items.capacity();
        self.items.reserve(1);
        #[cfg(test)]
        if self.items.capacity() != previous_capacity {
            TOKEN_MOVE_CHARGES.set(TOKEN_MOVE_CHARGES.get() + start);
        }
        let end = self.items.capacity();
        self.items.resize_with(end, empty_slot);
        self.gap = start..end;
        self.move_gap(at);
    }

    pub(super) fn insert(&mut self, at: usize, token: Token) {
        self.move_gap(at);
        if self.gap.is_empty() {
            self.grow_gap();
        }
        self.items[self.gap.start] = token;
        self.gap.start += 1;
    }

    pub(super) fn replace(
        &mut self,
        range: Range<usize>,
        replacement: impl IntoIterator<Item = Token>,
    ) {
        assert!(range.start <= range.end && range.end <= self.len());
        self.move_gap(range.start);
        let end = self.gap.end + range.len();
        for token in &mut self.items[self.gap.end..end] {
            *token = empty_slot();
        }
        self.gap.end = end;
        for token in replacement {
            self.insert(self.gap.start, token);
        }
    }

    pub(super) fn suffix_mut(&mut self, at: usize) -> &mut [Token] {
        self.move_gap(at);
        &mut self.items[self.gap.end..]
    }
}

impl Index<usize> for Tokens {
    type Output = Token;

    fn index(&self, index: usize) -> &Token {
        &self.items[self.physical_index(index)]
    }
}

impl IndexMut<usize> for Tokens {
    fn index_mut(&mut self, index: usize) -> &mut Token {
        let index = self.physical_index(index);
        &mut self.items[index]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token(index: usize) -> Token {
        Token {
            kind: TokenKind::IntLiteral,
            span: Span::new(index, index + 1),
        }
    }

    fn assert_contents(tokens: &Tokens, expected: &[Token]) {
        assert_eq!(tokens.len(), expected.len());
        assert!(tokens.range(0..tokens.len()).eq(expected.iter()));
        assert!(
            tokens
                .range(0..tokens.len())
                .rev()
                .eq(expected.iter().rev())
        );
        for (index, expected) in expected.iter().enumerate() {
            assert_eq!(tokens.get(index), Some(expected));
            assert_eq!(tokens[index], *expected);
        }
        assert!(tokens.get(expected.len()).is_none());
        assert!(
            tokens.items[tokens.gap.clone()]
                .iter()
                .all(|t| *t == empty_slot())
        );
    }

    #[test]
    fn replacements_preserve_logical_indexes_across_both_sides_of_the_gap() {
        for capacity in [0, 7, 64] {
            let mut items = Vec::with_capacity(capacity);
            items.extend((0..7).map(token));
            let mut expected = items.clone();
            let mut tokens = Tokens::from(items);
            for step in 0..256 {
                let start = (step * 13) % (expected.len() + 1);
                let removed = (step * 7) % (expected.len() - start + 1);
                let replacement: Vec<_> = (0..step % 5).map(|i| token(step * 10 + i)).collect();
                expected.splice(start..start + removed, replacement.clone());
                tokens.replace(start..start + removed, replacement);
                assert_contents(&tokens, &expected);
                if !expected.is_empty() {
                    let changed = step % expected.len();
                    expected[changed] = token(step * 100);
                    tokens[changed] = expected[changed].clone();
                    assert_contents(&tokens, &expected);
                }
                let suffix = (step * 3) % (expected.len() + 1);
                assert_eq!(tokens.suffix_mut(suffix), &expected[suffix..]);
                assert_contents(&tokens, &expected);
            }
        }
    }

    #[test]
    fn advancing_insertions_move_linear_tokens_even_when_capacity_grows() {
        let initial: Vec<_> = (0..64).map(token).collect();
        let mut tokens = Tokens::from(initial);
        TOKEN_MOVE_CHARGES.set(0);
        for index in 0..2_048 {
            tokens.insert(index, token(index));
        }
        let moves = TOKEN_MOVE_CHARGES.get();
        assert!(
            moves < 4 * tokens.len(),
            "inserting 2048 tokens before the suffix charged {moves} token moves"
        );
        assert_eq!(
            tokens
                .range(2_048..tokens.len())
                .map(|t| t.span.start)
                .collect::<Vec<_>>(),
            (0..64).collect::<Vec<_>>()
        );
    }
}

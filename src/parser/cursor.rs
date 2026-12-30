//! The parser's state, and the primitives through which productions read and consume
//! tokens.
//!
//! GoogleSQL's lexer decides a few tokens from the token before them, its lookback, and
//! GoogleSQL's parser overrides that lookback where it knows that a statement or clause
//! begins, so that in `@2select 1` the hint `@2` leaves `select` a keyword. This crate lexes
//! the whole input before parsing, so [`Parser::override_lookback`] and
//! [`Parser::override_script_label_lookback`] correct the tokens that follow.

use super::query::DepthModifierWithoutOverride;
use crate::ast::QueryParameter;
use crate::error::{Error, Span};
use crate::lexer;
use crate::lexer::keyword::Keyword;
use crate::lexer::token::{Token, TokenKind};
use crate::stack::out_of_stack_space_parsing;

/// The deepest nesting of recursive productions the parser accepts on the required stack. The stack
/// check beside it reports an error, before the stack overflows, for input whose frames need more.
const MAX_RECURSION_DEPTH: usize = 128;

/// One parse in progress: the tokens, the cursor into them and the nesting depth. The
/// grammar's productions are its methods, grouped into modules by construct.
pub(super) struct Parser<'a> {
    tokens: Vec<Token>,
    pos: usize,
    // A copy of the token at `pos`, which well over a thousand tests read. Everything that
    // moves `pos` or rewrites the tokens from `pos` on calls `refresh_current`.
    current: Token,
    prev_span: Span,
    src: &'a str,
    depth: usize,
    max_depth: usize,
    stack: crate::stack::StackRoom,
    positional_param_count: u32,
    /// Why lexing stopped before the end of the input, which is the parser's error too if it
    /// gets that far.
    pub(super) lex_error: Option<Error>,
    /// The first error found. From then on the cursor stays at the end of the input, and that
    /// alone ends every production, so a loop must go on only after consuming a token, and never
    /// just because some token has not come yet.
    pub(super) failure: Option<Error>,
    /// Where the last list that could have been empty starts, and the token that ends it.
    pub(super) list_start: Option<(usize, TokenKind)>,
    /// The query parameters read so far.
    pub(super) parameters: Vec<QueryParameter>,
    /// The kind of input, such as `statement`, which messages name as in `end of statement`.
    pub(super) mode: &'static str,
    /// The token at which a statement starts without GoogleSQL's lexer knowing it.
    pub(super) statement_start_unknown_to_lexer: Option<usize>,
    /// Where a `WITH DEPTH` modifier ended without the parser overriding GoogleSQL's
    /// lookback after it, and how GoogleSQL's lexer reads a `TABLE` there.
    pub(super) depth_modifier_without_override: Option<DepthModifierWithoutOverride>,
}

/// What a production looks for in the next token: a kind of token, whatever its payload, a
/// keyword written as a bare word, not in backquotes or after a path's `.`, or any of several.
pub(super) trait Terminal {
    fn matches(&self, kind: TokenKind) -> bool;
    /// The names `Expected ... but got ...` messages give it.
    fn names(&self) -> Vec<&'static str>;
}

impl Terminal for TokenKind {
    fn matches(&self, kind: TokenKind) -> bool {
        std::mem::discriminant(self) == std::mem::discriminant(&kind)
    }

    fn names(&self) -> Vec<&'static str> {
        match self {
            TokenKind::IntLiteral => vec!["integer literal"],
            TokenKind::StringLiteral => vec!["string literal"],
            TokenKind::Eof => vec!["end of input"],
            _ => self.symbol().into_iter().collect(),
        }
    }
}

impl Terminal for Keyword {
    fn matches(&self, kind: TokenKind) -> bool {
        kind.keyword() == Some(*self)
    }

    fn names(&self) -> Vec<&'static str> {
        vec![self.as_str()]
    }
}

impl<T: Terminal + ?Sized> Terminal for &T {
    fn matches(&self, kind: TokenKind) -> bool {
        (**self).matches(kind)
    }

    fn names(&self) -> Vec<&'static str> {
        (**self).names()
    }
}

impl<T: Terminal> Terminal for [T] {
    fn matches(&self, kind: TokenKind) -> bool {
        self.iter().any(|want| want.matches(kind))
    }

    fn names(&self) -> Vec<&'static str> {
        self.iter().flat_map(Terminal::names).collect()
    }
}

impl<T: Terminal, const N: usize> Terminal for [T; N] {
    fn matches(&self, kind: TokenKind) -> bool {
        self.as_slice().matches(kind)
    }

    fn names(&self) -> Vec<&'static str> {
        self.as_slice().names()
    }
}

impl<'a> Parser<'a> {
    /// A parser at token `start` of `tokens`, which are those of `src` and end in `Eof`, where
    /// `lex_error` stopped the lexer if there is one.
    pub(super) fn new(
        (tokens, lex_error): (Vec<Token>, Option<Error>),
        src: &'a str,
        mode: &'static str,
        start: usize,
    ) -> Self {
        let stack = crate::stack::StackRoom::of_this_thread();
        Parser {
            current: tokens[start],
            prev_span: tokens[start.saturating_sub(1)].span,
            tokens,
            pos: start,
            src,
            depth: 0,
            max_depth: stack.in_proportion(MAX_RECURSION_DEPTH),
            stack,
            positional_param_count: 0,
            lex_error,
            failure: None,
            list_start: None,
            parameters: Vec::new(),
            mode,
            statement_start_unknown_to_lexer: None,
            depth_modifier_without_override: None,
        }
    }

    /// What [`Self::new`] continues from.
    pub(super) fn into_rest(self) -> ((Vec<Token>, Option<Error>), usize) {
        ((self.tokens, self.lex_error), self.pos)
    }

    pub(super) fn src(&self) -> &'a str {
        self.src
    }

    pub(super) fn text(&self, span: Span) -> &'a str {
        span.text(self.src)
    }
}

impl Parser<'_> {
    pub(super) fn mark(&self) -> usize {
        self.pos
    }

    /// Moves to the end of the input, where every production ends at once.
    pub(super) fn skip_to_eof(&mut self) {
        self.pos = self.tokens.len() - 1;
        self.refresh_current();
    }

    pub(super) fn at_first_token(&self) -> bool {
        self.pos == 0
    }

    pub(super) fn closer_of_list_starting_here(&self) -> Option<TokenKind> {
        let (start, closer) = self.list_start?;
        (start == self.pos).then_some(closer)
    }

    pub(super) fn next_positional_parameter(&mut self) -> u32 {
        self.positional_param_count += 1;
        self.positional_param_count
    }

    fn refresh_current(&mut self) {
        self.current = self.tokens[self.pos];
    }

    pub(super) fn kind(&self) -> TokenKind {
        self.current.kind
    }

    pub(super) fn span(&self) -> Span {
        self.current.span
    }

    /// The span of the token just consumed, or of the first token before any is.
    pub(super) fn prev_span(&self) -> Span {
        self.prev_span
    }

    pub(super) fn empty_span_after_prev(&self) -> Span {
        Span::new(self.prev_span.end, self.prev_span.end)
    }

    pub(super) fn at_eof(&self) -> bool {
        self.at(TokenKind::Eof)
    }

    /// Consumes the current token, unless it is the end of input.
    #[inline(never)] // a thousand callers would each have a copy
    pub(super) fn bump(&mut self) -> Span {
        let span = self.span();
        if !self.at_eof() {
            self.prev_span = span;
            self.pos += 1;
            self.refresh_current();
        }
        span
    }

    pub(super) fn at(&self, want: impl Terminal) -> bool {
        want.matches(self.current.kind)
    }

    pub(super) fn at_nth(&self, offset: usize, want: impl Terminal) -> bool {
        want.matches(self.peek_kind(offset))
    }

    pub(super) fn eat(&mut self, want: impl Terminal) -> bool {
        self.eat_span(want).is_some()
    }

    /// Consumes the current token if it is `want`, and returns its span.
    pub(super) fn eat_span(&mut self, want: impl Terminal) -> Option<Span> {
        self.at(want).then(|| self.bump())
    }

    /// Consumes the current token, which must be `want`.
    #[inline(never)]
    pub(super) fn expect(&mut self, want: impl Terminal) -> Span {
        self.expect_or(want, &[])
    }

    /// [`Self::expect`], whose error also names the `alternatives` that would have been valid.
    pub(super) fn expect_or(&mut self, want: impl Terminal, alternatives: &[&'static str]) -> Span {
        self.require_or(want, alternatives);
        self.bump()
    }

    /// [`Self::expect`], whose error does not name `want`, as where BigQuery finds too many
    /// tokens valid to name them.
    pub(super) fn expect_unnamed(&mut self, want: impl Terminal) -> Span {
        if !self.at(want) {
            self.fail_unexpected();
        }
        self.bump()
    }

    /// Consumes `optional` if it comes next, and then `want`. Returns whether `optional` came.
    pub(super) fn eat_before(&mut self, optional: Keyword, want: Keyword) -> bool {
        let is_present = self.eat(optional);
        let alternatives = [optional.as_str()];
        self.expect_or(want, if is_present { &[] } else { &alternatives });
        is_present
    }

    /// Fails unless the current token is `want`, which it leaves to be consumed.
    pub(super) fn require(&mut self, want: impl Terminal) {
        self.require_or(want, &[]);
    }

    /// [`Self::require`], whose error also names the `alternatives` that would have been valid.
    pub(super) fn require_or(&mut self, want: impl Terminal, alternatives: &[&'static str]) {
        if !self.at(&want) {
            let mut names = want.names();
            names.extend(alternatives);
            self.fail_expected(&names);
        }
    }

    /// Consumes all of `keywords`, one after the other.
    pub(super) fn expect_all(&mut self, keywords: &[Keyword]) {
        for &keyword in keywords {
            self.expect(keyword);
        }
    }

    /// Consumes all of `keywords` if the first comes next; the others must then follow it.
    pub(super) fn eat_all(&mut self, keywords: &[Keyword]) -> bool {
        let present = self.at(keywords[0]);
        if present {
            self.expect_all(keywords);
        }
        present
    }

    pub(super) fn at_pair(&self, first: impl Terminal, second: impl Terminal) -> bool {
        self.at(first) && self.at_nth(1, second)
    }

    /// Consumes the next two tokens if they are `first` and `second`.
    pub(super) fn eat_pair(&mut self, first: impl Terminal, second: impl Terminal) -> Option<Span> {
        self.at_pair(first, second)
            .then(|| self.bump().to(self.bump()))
    }

    /// Consumes the current token if it is a keyword of `choices`, and returns what the
    /// keyword stands for.
    pub(super) fn eat_choice<T: Copy>(&mut self, choices: &[(Keyword, T)]) -> Option<T> {
        let at = self.kind().keyword()?;
        let &(_, choice) = choices.iter().find(|&&(keyword, _)| keyword == at)?;
        self.bump();
        Some(choice)
    }

    pub(super) fn expect_choice<T: Copy>(&mut self, choices: &[(Keyword, T)]) -> T {
        self.eat_choice(choices).unwrap_or_else(|| {
            let names: Vec<_> = choices
                .iter()
                .map(|(keyword, _)| keyword.as_str())
                .collect();
            self.fail_expected(&names);
            choices[0].1
        })
    }

    pub(super) fn at_identifier(&self) -> bool {
        self.identifier_at(0)
    }

    pub(super) fn identifier_at(&self, offset: usize) -> bool {
        matches!(self.peek_kind(offset), TokenKind::Identifier { .. })
    }

    /// The kind of the token `offset` tokens ahead, which is `Eof` past the end of input.
    pub(super) fn peek_kind(&self, offset: usize) -> TokenKind {
        self.tokens
            .get(self.pos + offset)
            .map_or(TokenKind::Eof, |token| token.kind)
    }

    /// The span of the token `offset` tokens ahead, or of the end of input past it.
    pub(super) fn peek_span(&self, offset: usize) -> Span {
        self.tokens[(self.pos + offset).min(self.tokens.len() - 1)].span
    }

    /// Runs the production `f` one nesting level deeper, failing when the input nests
    /// too deep or the stack runs short.
    pub(super) fn recurse<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> T {
        self.require_nesting_room(1);
        self.depth += 1;
        let parsed = f(self);
        self.depth -= 1;
        parsed
    }

    /// Fails unless `levels` more nesting levels fit, for a production that builds
    /// nested nodes in a loop instead of by recursing.
    pub(super) fn require_nesting_room(&mut self, levels: usize) {
        if self.depth + levels > self.max_depth {
            let max_depth = self.max_depth;
            self.fail(
                self.span(),
                format_args!("input nests deeper than {max_depth} levels"),
            );
        } else if !self.stack.has_room() {
            self.fail_with(out_of_stack_space_parsing());
        }
    }

    /// Reads the token after token `at` as if a statement or clause started there.
    pub(super) fn override_lookback(&mut self, at: usize) {
        let Some(next) = self.tokens.get_mut(at + 1) else {
            return;
        };
        match next.kind {
            TokenKind::AttachedAlias(keyword) => next.kind = TokenKind::word(keyword),
            // After a path's `.`, a number or keyword lexed as a path component. No statement
            // or clause starts with a `.` or a number after it, so the parse fails here, after
            // lexing the rest of the input only once more.
            TokenKind::Dot => {
                let from = next.span.start;
                let end = self.tokens[self.tokens.len() - 1].span.end;
                self.tokens.truncate(at + 1);
                self.tokens.extend(lexer::lex(&self.src[..end], from).0);
            }
            _ => return,
        }
        self.refresh_current();
    }

    /// [`Self::override_lookback`] after the token just consumed.
    pub(super) fn override_lookback_behind_cursor(&mut self) {
        self.override_lookback(self.pos - 1);
    }

    /// Reads a word followed by `:` and a loop or block keyword at the cursor as a script
    /// label, as GoogleSQL's lexer does where a statement starts.
    pub(super) fn override_script_label_lookback(&mut self) {
        lexer::mark_script_label(&mut self.tokens, self.pos);
        self.refresh_current();
    }

    pub(super) fn at_template_close(&self) -> bool {
        self.at([TokenKind::Gt, TokenKind::Shr])
    }

    /// Consumes the `>` that closes a type's `<...>`. The lexer pairs adjacent `>` into
    /// `>>`, so this splits the first one off the run and pairs up the rest again.
    pub(super) fn expect_template_close(&mut self) -> Span {
        if !self.at(TokenKind::Shr) {
            return self.expect(TokenKind::Gt);
        }
        let start = self.span().start;
        let (mut tokens, mut end) = (0, start);
        for token in &self.tokens[self.pos..] {
            if token.span.start != end || !matches!(token.kind, TokenKind::Gt | TokenKind::Shr) {
                break;
            }
            end = token.span.end;
            tokens += 1;
        }
        self.prev_span = Span::new(start, start + 1);
        let rest_tokens = (end - self.prev_span.end).div_ceil(2);
        self.pos += tokens - rest_tokens;
        let mut at = self.prev_span.end;
        for token in &mut self.tokens[self.pos..self.pos + rest_tokens] {
            token.kind = if at + 1 == end {
                TokenKind::Gt
            } else {
                TokenKind::Shr
            };
            token.span = Span::new(at, end.min(at + 2));
            at += 2;
        }
        self.refresh_current();
        self.prev_span
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parser(sql: &str) -> Parser<'_> {
        Parser::new(lexer::lex(sql, 0), sql, "statement", 0)
    }

    #[test]
    fn prev_span_is_the_cursors_own_span_until_something_is_consumed() {
        let mut p = parser("SELECT 1");
        assert_eq!(p.prev_span(), p.span());
        let consumed = p.bump();
        assert_eq!(p.prev_span(), consumed);
    }

    #[test]
    fn a_template_close_splits_off_one_angle_and_pairs_up_the_rest() {
        for len in 1..=9 {
            let sql = ">".repeat(len);
            let mut p = parser(&sql);
            for at in 0..len {
                assert_eq!(p.expect_template_close(), Span::new(at, at + 1));
                assert_eq!(p.prev_span(), Span::new(at, at + 1));
                let rest = &p.tokens[p.pos..];
                assert_eq!(rest, lexer::lex(&sql, at + 1).0, "{len} after {at}");
            }
            assert!(p.at_eof());
        }
    }

    #[test]
    fn overriding_the_lookback_reads_the_next_token_as_the_start_of_a_clause() {
        for sql in [
            "@2select 1",
            "@2update 'é';\r\nSELECT 2",
            "q AS (SELECT 1).5 SELECT 'é'",
            "q AS (SELECT 1).5e3abc.4",
            "q AS (SELECT 1). select <> 1",
        ] {
            let mut p = parser(sql);
            let next = p
                .tokens
                .iter()
                .position(|token| {
                    matches!(token.kind, TokenKind::Dot | TokenKind::AttachedAlias(_))
                })
                .expect("a token that depends on the one before it");
            let from = p.tokens[next].span.start;
            p.override_lookback(next - 1);
            assert_eq!(p.tokens[next..], lexer::lex(sql, from).0, "{sql:?}");
        }
    }

    #[test]
    fn a_lexical_error_after_an_overridden_lookback_keeps_its_position() {
        let error = crate::parser::parse_script("@2select 1;\r\n@2select é").unwrap_err();
        assert_eq!(error.kind(), crate::ErrorKind::Lex);
        assert_eq!(error.span(), Some(Span::new(22, 24)));
        let position = crate::Position {
            line: 2,
            column: 10,
        };
        assert_eq!(error.position(), Some(position));
        assert_eq!(
            error.message(),
            "Syntax error: Illegal input character \"\\303\""
        );
    }

    #[test]
    fn statement_resumption_preserves_split_angles_and_script_labels() {
        let sql = "SELECT CAST(NULL AS ARRAY<STRUCT<x INT64>>); \
                   @2select CAST(NULL AS ARRAY<STRUCT<x INT64>>); \
                   outer_label: LOOP inner_label: BEGIN SELECT 8 >> 1; END; \
                   BREAK; END LOOP; SELECT 9;";
        let script = crate::parse_script(sql).unwrap();
        let mut statements = crate::parse_statements(sql);
        for expected in &script.statements {
            let parsed = statements.next().unwrap().unwrap();
            assert_eq!(format!("{parsed:?}"), format!("{expected:?}"));
        }
        assert!(statements.next().is_none());
    }
}

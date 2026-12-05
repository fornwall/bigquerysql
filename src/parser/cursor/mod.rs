mod recursion;
mod retokenize;
mod tokens;

pub(in crate::parser) use tokens::Tokens;

use super::query::UnmarkedDepthModifier;
use crate::error::{Result, Span};
use crate::lexer::keyword::KeywordId;
use crate::lexer::token::{Token, TokenKind};

pub(super) struct Parser<'a> {
    tokens: Tokens,
    pos: usize,
    src: &'a str,
    depth: usize,
    stack: crate::stack::StackRoom,
    positional_param_count: u32,
    pub(super) mode: &'static str,
    pub(super) unlookbacked_stmt_head: Option<usize>,
    pub(super) unmarked_depth_modifier: Option<UnmarkedDepthModifier>,
}

impl<'a> Parser<'a> {
    pub(super) fn new(
        tokens: impl Into<Tokens>,
        src: &'a str,
        mode: &'static str,
        start: usize,
    ) -> Self {
        Parser {
            tokens: tokens.into(),
            pos: start,
            src,
            depth: 0,
            stack: crate::stack::StackRoom::of_this_thread(),
            positional_param_count: 0,
            mode,
            unlookbacked_stmt_head: None,
            unmarked_depth_modifier: None,
        }
    }

    pub(super) fn into_tokens_and_position(self) -> (Tokens, usize) {
        (self.tokens, self.pos)
    }

    pub(super) fn src(&self) -> &'a str {
        self.src
    }
}

impl Parser<'_> {
    pub(super) fn mark(&self) -> usize {
        self.pos
    }

    pub(super) fn consumed_since(&self, mark: usize) -> bool {
        self.pos != mark
    }

    pub(super) fn nothing_consumed(&self) -> bool {
        self.pos == 0
    }

    pub(super) fn at_last_token(&self) -> bool {
        self.pos + 1 == self.tokens.len()
    }

    pub(super) fn end_of_input_span(&self) -> Span {
        Span::new(self.src.len(), self.src.len())
    }

    pub(super) fn next_positional_parameter(&mut self) -> u32 {
        self.positional_param_count += 1;
        self.positional_param_count
    }

    fn cur(&self) -> &Token {
        &self.tokens[self.pos]
    }

    pub(super) fn kind(&self) -> &TokenKind {
        &self.cur().kind
    }

    pub(super) fn span(&self) -> Span {
        self.cur().span
    }

    pub(super) fn text(&self, span: Span) -> &str {
        span.text(self.src)
    }

    pub(super) fn prev_span(&self) -> Span {
        match self.pos.checked_sub(1) {
            Some(consumed) => self.tokens[consumed].span,
            None => self.span(),
        }
    }

    pub(super) fn empty_span_after_prev(&self) -> Span {
        let end = self.prev_span().end;
        Span::new(end, end)
    }

    pub(super) fn at_eof(&self) -> bool {
        self.at_token(&TokenKind::Eof)
    }

    pub(super) fn bump(&mut self) -> Span {
        let span = self.tokens[self.pos].span;
        if !self.at_eof() {
            self.pos += 1;
        }
        span
    }

    pub(super) fn take_kind_when<T>(
        &mut self,
        extract: impl FnOnce(&mut TokenKind) -> Option<T>,
    ) -> Option<T> {
        let taken = extract(&mut self.tokens[self.pos].kind)?;
        self.bump();
        Some(taken)
    }

    fn take_kind_text(
        &mut self,
        extract: impl FnOnce(&mut TokenKind) -> Option<Option<String>>,
    ) -> Option<String> {
        let span = self.span();
        let text = self.take_kind_when(extract)?;
        Some(text.unwrap_or_else(|| self.text(span).to_string()))
    }

    pub(super) fn take_identifier(&mut self) -> Option<String> {
        self.take_kind_text(|kind| match kind {
            TokenKind::Identifier { text, .. } => Some(text.take()),
            _ => None,
        })
    }

    pub(super) fn take_int_literal(&mut self) -> Option<String> {
        self.take_kind_text(|kind| matches!(kind, TokenKind::IntLiteral).then_some(None))
    }

    pub(super) fn take_float_literal(&mut self) -> Option<String> {
        self.take_kind_text(|kind| matches!(kind, TokenKind::FloatLiteral { .. }).then_some(None))
    }

    pub(super) fn take_script_label(&mut self) -> Option<String> {
        self.take_kind_text(|kind| match kind {
            TokenKind::ScriptLabel(text) => Some(text.take()),
            _ => None,
        })
    }

    pub(super) fn at_reserved(&self, kw: KeywordId) -> bool {
        matches!(self.kind(), TokenKind::Keyword(k) if *k == kw)
    }

    pub(super) fn at_unreserved(&self, word: KeywordId) -> bool {
        matches!(
            self.kind(),
            TokenKind::Identifier { keyword: Some(k), quoted: false, .. } if *k == word
        )
    }

    pub(super) fn at_identifier(&self) -> bool {
        matches!(self.kind(), TokenKind::Identifier { .. })
    }

    pub(super) fn at_string_literal(&self) -> bool {
        matches!(self.kind(), TokenKind::StringLiteral { .. })
    }

    pub(super) fn at_word(&self, word: KeywordId) -> bool {
        self.at_reserved(word) || self.at_unreserved(word)
    }

    pub(super) fn peek_word(&self, offset: usize, word: KeywordId) -> bool {
        self.peek_reserved(offset, word) || self.peek_unreserved(offset, word)
    }

    pub(super) fn expect_word(&mut self, word: KeywordId) -> Result<Span> {
        if self.at_word(word) {
            Ok(self.bump())
        } else {
            Err(self.expected_kw(word.as_str()))
        }
    }

    pub(super) fn peek_unreserved(&self, offset: usize, word: KeywordId) -> bool {
        matches!(
            self.peek_kind(offset),
            Some(TokenKind::Identifier { keyword: Some(k), quoted: false, .. }) if *k == word
        )
    }

    pub(super) fn at_pipe_operator(&self) -> bool {
        self.at_token(&TokenKind::PipeOperator)
    }

    pub(super) fn eat_reserved(&mut self, kw: KeywordId) -> bool {
        self.eat_reserved_span(kw).is_some()
    }

    pub(super) fn eat_reserved_span(&mut self, kw: KeywordId) -> Option<Span> {
        self.at_reserved(kw).then(|| self.bump())
    }

    pub(super) fn eat_unreserved(&mut self, name: KeywordId) -> bool {
        self.eat_unreserved_span(name).is_some()
    }

    pub(super) fn eat_unreserved_span(&mut self, name: KeywordId) -> Option<Span> {
        self.at_unreserved(name).then(|| self.bump())
    }

    pub(super) fn parse_if<T>(
        &mut self,
        present: bool,
        parse: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<Option<T>> {
        if !present {
            return Ok(None);
        }
        Ok(Some(parse(self)?))
    }

    pub(super) fn parse_at_reserved<T>(
        &mut self,
        kw: KeywordId,
        parse: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<Option<T>> {
        self.parse_if(self.at_reserved(kw), parse)
    }

    pub(super) fn parse_at_unreserved<T>(
        &mut self,
        name: KeywordId,
        parse: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<Option<T>> {
        self.parse_if(self.at_unreserved(name), parse)
    }

    pub(super) fn parse_after_reserved<T>(
        &mut self,
        kw: KeywordId,
        parse: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<Option<T>> {
        let present = self.eat_reserved(kw);
        self.parse_if(present, parse)
    }

    pub(super) fn parse_after_unreserved<T>(
        &mut self,
        name: KeywordId,
        parse: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<Option<T>> {
        let present = self.eat_unreserved(name);
        self.parse_if(present, parse)
    }

    pub(super) fn expect_token(&mut self, want: &TokenKind) -> Result<Span> {
        if self.at_token(want) {
            Ok(self.bump())
        } else {
            Err(self.expected_token(want))
        }
    }

    pub(super) fn at_lparen(&self) -> bool {
        self.at_token(&TokenKind::LParen)
    }

    pub(super) fn at_rparen(&self) -> bool {
        self.at_token(&TokenKind::RParen)
    }

    pub(super) fn at_comma(&self) -> bool {
        self.at_token(&TokenKind::Comma)
    }

    pub(super) fn at_token(&self, want: &TokenKind) -> bool {
        std::mem::discriminant(self.kind()) == std::mem::discriminant(want)
    }

    pub(super) fn peek_token(&self, offset: usize, want: &TokenKind) -> bool {
        self.peek_kind(offset)
            .is_some_and(|kind| std::mem::discriminant(kind) == std::mem::discriminant(want))
    }

    pub(super) fn eat_token(&mut self, want: &TokenKind) -> bool {
        self.at_token(want).then(|| self.bump()).is_some()
    }

    pub(super) fn peek_identifier(&self, offset: usize) -> bool {
        matches!(self.peek_kind(offset), Some(TokenKind::Identifier { .. }))
    }

    pub(super) fn peek_reserved(&self, offset: usize, kw: KeywordId) -> bool {
        matches!(self.peek_kind(offset), Some(TokenKind::Keyword(k)) if *k == kw)
    }

    pub(super) fn peek_kind(&self, offset: usize) -> Option<&TokenKind> {
        self.tokens.get(self.pos + offset).map(|t| &t.kind)
    }

    pub(super) fn peek_span(&self, offset: usize) -> Span {
        self.tokens[(self.pos + offset).min(self.tokens.len() - 1)].span
    }

    pub(super) fn expect_reserved(&mut self, kw: KeywordId) -> Result<Span> {
        self.eat_reserved_span(kw)
            .ok_or_else(|| self.expected_kw(kw.as_str()))
    }

    pub(super) fn expect_unreserved(&mut self, name: KeywordId) -> Result<Span> {
        self.eat_unreserved_span(name)
            .ok_or_else(|| self.expected_kw(name.as_str()))
    }
}

#[cfg(test)]
mod tests {
    use crate::lexer::keyword::lookup;
    use std::path::{Path, PathBuf};

    #[rustfmt::skip]
    const RESERVED_ONLY_ACCESSORS: [&str; 7] = ["at_reserved", "eat_reserved", "eat_reserved_span", "expect_reserved", "peek_reserved", "parse_at_reserved", "parse_after_reserved"];
    #[rustfmt::skip]
    const UNRESERVED_ONLY_ACCESSORS: [&str; 7] = ["at_unreserved", "eat_unreserved", "eat_unreserved_span", "expect_unreserved", "peek_unreserved", "parse_at_unreserved", "parse_after_unreserved"];

    fn accessors() -> impl Iterator<Item = &'static &'static str> {
        RESERVED_ONLY_ACCESSORS
            .iter()
            .chain(UNRESERVED_ONLY_ACCESSORS.iter())
    }

    fn sources_under(relative: &[&str]) -> Vec<(PathBuf, String)> {
        let mut root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        root.extend(relative);
        let mut sources = Vec::new();
        read_sources(&root, &mut sources);
        sources
    }

    fn read_sources(dir: &Path, into: &mut Vec<(PathBuf, String)>) {
        let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
            .expect("src directories are readable")
            .map(|entry| entry.expect("directory entries are readable").path())
            .collect();
        entries.sort();
        for path in entries {
            if path.is_dir() {
                read_sources(&path, into);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                let source = std::fs::read_to_string(&path).expect("source files are UTF-8");
                into.push((path, source));
            }
        }
    }

    #[test]
    fn prev_span_answers_with_the_cursors_own_span_until_something_is_consumed() {
        let src = "SELECT 1";
        let tokens = crate::lexer::lex(src).expect("SELECT 1 lexes");
        let mut p = super::Parser::new(tokens, src, "statement", 0);
        assert_eq!(p.prev_span(), p.span());
        let consumed = p.bump();
        assert_eq!(p.prev_span(), consumed);
    }

    fn argument_list<'a>(source: &'a str, open: usize, location: &str) -> &'a str {
        let bytes = source.as_bytes();
        let mut depth = 0usize;
        for (i, byte) in bytes.iter().enumerate().skip(open) {
            match byte {
                b'(' => depth += 1,
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        return &source[open + 1..i];
                    }
                }
                _ => {}
            }
        }
        panic!("{location}: a keyword accessor call runs to end of file unclosed");
    }

    fn keyword_literals(arguments: &str) -> Vec<String> {
        let mut words = Vec::new();
        let mut rest = arguments;
        while let Some(offset) = rest.find("kw!(\"") {
            let after = &rest[offset + "kw!(\"".len()..];
            let end = after
                .find('"')
                .expect("a kw! invocation closes its string literal on the same line");
            words.push(after[..end].to_string());
            rest = &after[end..];
        }
        words
    }

    fn line_number(source: &str, offset: usize) -> usize {
        source[..offset].bytes().filter(|b| *b == b'\n').count() + 1
    }

    #[test]
    fn keyword_accessors_name_words_of_the_class_their_token_can_carry() {
        let mut misclassified = Vec::new();
        let mut seen: Vec<&str> = Vec::new();
        for (path, source) in sources_under(&["src"]) {
            for accessor in accessors() {
                let needle = format!("{accessor}(");
                let mut searched = 0;
                while let Some(offset) = source[searched..].find(&needle) {
                    let start = searched + offset;
                    let open = start + needle.len() - 1;
                    searched = open + 1;
                    let previous = start.checked_sub(1).map(|at| source.as_bytes()[at]);
                    if previous.is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_') {
                        continue;
                    }
                    let location = format!("{}:{}", path.display(), line_number(&source, start));
                    for word in keyword_literals(argument_list(&source, open, &location)) {
                        if !seen.contains(accessor) {
                            seen.push(*accessor);
                        }
                        let keyword = lookup(word.as_bytes()).unwrap_or_else(|| {
                            panic!("{location}: {accessor} names {word:?}, not a GoogleSQL keyword")
                        });
                        let wants_reserved = RESERVED_ONLY_ACCESSORS.contains(accessor);
                        if keyword.reserved != wants_reserved {
                            let verb = if wants_reserved {
                                "does not reserve"
                            } else {
                                "reserves"
                            };
                            misclassified.push(format!(
                                "{location}: {accessor} names {word:?}, which BigQuery {verb}"
                            ));
                        }
                    }
                }
            }
        }
        assert!(
            misclassified.is_empty(),
            "Keyword accessor disagrees with the lexer's reserved/unreserved classification:\n{}",
            misclassified.join("\n"),
        );
        for accessor in accessors() {
            assert!(
                seen.contains(accessor),
                "No literal keyword arguments found for {accessor}; check the source scan",
            );
        }
    }
}

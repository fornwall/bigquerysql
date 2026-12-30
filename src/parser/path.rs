use super::Parser;
use crate::ast::{
    Expr, Identifier, IdentifierList, IdentifierOrUnpack, Location, PathExpression, Spine,
};
use crate::error::Span;
use crate::lexer::keyword::Keyword;
use crate::lexer::token::TokenKind;

pub(super) fn path_of(name: Identifier) -> PathExpression {
    PathExpression {
        span: name.span,
        names: vec![name],
    }
}

impl Parser<'_> {
    /// The name the word at `span` denotes.
    pub(super) fn identifier_from(&mut self, span: Span) -> Identifier {
        let source = self.text(span);
        let name = if source.starts_with('`') {
            String::from_utf8(self.literal_value(span))
                .expect("an escape in an identifier denotes a character")
                .into()
        } else {
            source.into()
        };
        Identifier { name, span }
    }

    pub(super) fn path_from(&mut self, span: Span) -> PathExpression {
        path_of(self.identifier_from(span))
    }

    /// The path that starts with `first`, with room for the names after a `.`.
    fn path_starting_with(&self, first: Identifier) -> PathExpression {
        let mut names = Vec::with_capacity(if self.at(TokenKind::Dot) { 3 } else { 1 });
        let span = first.span;
        names.push(first);
        PathExpression { names, span }
    }

    pub(super) fn parse_path_expression(&mut self) -> PathExpression {
        let first = self.parse_identifier();
        self.continue_path_expression(first)
    }

    pub(super) fn continue_path_expression(&mut self, first: Identifier) -> PathExpression {
        self.extend_path_expression(self.path_starting_with(first))
    }

    pub(super) fn extend_path_expression(&mut self, mut path: PathExpression) -> PathExpression {
        while self.eat(TokenKind::Dot) {
            let id = self.parse_identifier();
            path.span = path.span.to(id.span);
            path.names.push(id);
        }
        path
    }

    pub(super) fn parse_path_expression_deferring_dot(&mut self) -> PathExpression {
        let first = self.parse_identifier();
        self.extend_path_expression_deferring_dot(self.path_starting_with(first))
    }

    /// Reads the names after `path`, up to a `.` that no name follows.
    pub(super) fn extend_path_expression_deferring_dot(
        &mut self,
        mut path: PathExpression,
    ) -> PathExpression {
        while self.at(TokenKind::Dot) && self.identifier_at(1) {
            self.bump();
            let span = self.bump();
            path.span = path.span.to(span);
            path.names.push(self.identifier_from(span));
        }
        path
    }

    pub(super) fn parse_identifier(&mut self) -> Identifier {
        if !self.at_identifier() {
            self.fail_unexpected();
        }
        let span = self.bump();
        self.identifier_from(span)
    }

    pub(super) fn parse_identifier_list(&mut self) -> IdentifierList {
        self.comma_separated(Self::parse_identifier).into()
    }

    pub(super) fn parse_identifier_or_unpack(&mut self) -> IdentifierOrUnpack {
        if self.at(TokenKind::DoubleStar) {
            IdentifierOrUnpack::Unpack(self.parse_unpack_expression())
        } else {
            IdentifierOrUnpack::Identifier(self.parse_identifier())
        }
    }

    pub(super) fn at_keyword_path(&self, kw: Keyword) -> bool {
        self.at(kw) && self.identifier_at(1)
    }

    pub(super) fn parse_maybe_dashed_path_expression(&mut self) -> PathExpression {
        let (path, _) = self.parse_maybe_dashed_name();
        self.extend_path_expression(path)
    }

    /// Parses the first name of a path, in which a project such as `my-project-1` needs no
    /// backquotes, and returns whether it had dashes. Such a name brings the next one along
    /// if it ends in digits, as the lexer reads the `1.` of `my-project-1.dataset` as a number.
    pub(super) fn parse_maybe_dashed_name(&mut self) -> (PathExpression, bool) {
        let mut is_quoted = self.at_quoted_identifier();
        let first = self.parse_identifier();
        if !self.at(TokenKind::Minus) {
            return (self.path_starting_with(first), false);
        }
        let mut names = vec![first.name.to_string()];
        let mut span = first.span;
        while self.at(TokenKind::Minus) {
            let dash = self.bump();
            let word = self.span();
            is_quoted |= self.at_quoted_identifier();
            let is_float = self.at(TokenKind::FloatLiteral);
            if !is_float && !self.at(TokenKind::IntLiteral) && !self.at_identifier() {
                self.fail_unexpected();
            }
            self.bump();
            let next_name = is_float.then(|| self.parse_identifier());
            if is_quoted || span.end != dash.start || dash.end != word.start {
                self.fail(dash, "Unexpected \"-\"");
            }
            let name = names.last_mut().expect("seeded with one name");
            name.push('-');
            name.push_str(self.text(word));
            names.extend(next_name.map(|id| id.name.to_string()));
            span = span.to(self.prev_span());
        }
        let names = names
            .into_iter()
            .map(|mut name| {
                if name.ends_with('.') {
                    name.pop();
                }
                Identifier {
                    name: name.into(),
                    span,
                }
            })
            .collect();
        (PathExpression { names, span }, true)
    }

    /// Fails at a table name such as `/a/b-c.d`, which GoogleSQL has outside BigQuery.
    pub(super) fn fail_slashed_table_name(&mut self) {
        let start = self.span();
        let mut slashed = Span::new(start.start, start.start);
        let mut ends_in_float = false;
        while !ends_in_float && self.at([TokenKind::Slash, TokenKind::Minus, TokenKind::Colon]) {
            let separator = self.bump();
            let is_quoted = self.at_quoted_identifier();
            ends_in_float = self.at(TokenKind::FloatLiteral);
            let word = if ends_in_float || self.at(TokenKind::IntLiteral) {
                self.bump()
            } else {
                self.parse_identifier().span
            };
            if is_quoted || slashed.end != separator.start || separator.end != word.start {
                let separator_text = self.text(separator);
                self.fail(separator, format_args!("Unexpected \"{separator_text}\""));
            }
            slashed = slashed.to(word);
        }
        let mut subject = "It";
        // The lexer reads the `1.` of `/a/1.b` as a number.
        while std::mem::take(&mut ends_in_float) || self.eat(TokenKind::Dot) {
            self.parse_identifier();
            subject = "The slashed identifier part of the table name";
        }
        let slashed = self.text(slashed).trim_end_matches('.');
        self.fail(
            start,
            format_args!(
                "Table name contains '/' character. {subject} needs to be quoted: `{slashed}`"
            ),
        );
    }

    fn at_quoted_identifier(&self) -> bool {
        matches!(self.kind(), TokenKind::Identifier { quoted: true, .. })
    }

    pub(super) fn parse_maybe_dashed_generalized_path_expression(&mut self) -> Expr {
        let (path, is_dashed) = self.parse_maybe_dashed_name();
        if is_dashed {
            return Expr::Path(self.extend_path_expression(path));
        }
        self.continue_generalized_path_expression(path)
    }

    pub(super) fn parse_generalized_path_expression(&mut self) -> Expr {
        let first = self.parse_identifier();
        self.continue_generalized_path_expression(self.path_starting_with(first))
    }

    fn continue_generalized_path_expression(&mut self, first: PathExpression) -> Expr {
        let mut path = Expr::Path(first);
        loop {
            path = match self.kind() {
                TokenKind::Dot => self.parse_field_access(path),
                TokenKind::LBracket => self.parse_array_element(path),
                _ => return path,
            };
        }
    }

    pub(super) fn parse_array_element(&mut self, array: Expr) -> Expr {
        let bracket_loc = self.bump();
        let position = self.parse_expr(0);
        let close = self.expect(TokenKind::RBracket);
        Expr::ArrayElement {
            span: array.span_with_parentheses().to(close),
            array: Spine::new(array),
            position: Box::new(position),
            bracket_loc: Location { span: bracket_loc },
        }
    }

    /// Parses the `(path.of.extension)` of a field access, and returns the span of the `)`.
    pub(super) fn parse_extension_path(&mut self) -> (PathExpression, Span) {
        self.expect(TokenKind::LParen);
        let path = self.parse_path_expression();
        (path, self.expect_or(TokenKind::RParen, &["."]))
    }

    /// Parses `.name` or `.(path.of.extension)` after `base`.
    fn parse_field_access(&mut self, mut base: Expr) -> Expr {
        self.bump();
        if self.at(TokenKind::LParen) {
            let (path, close) = self.parse_extension_path();
            return Expr::DotGeneralizedField {
                span: base.span_with_parentheses().to(close),
                expr: Spine::new(base),
                path,
            };
        }
        let name = self.parse_identifier();
        let span = base.span_with_parentheses().to(name.span);
        if let Expr::Path(path) = &mut base {
            path.span = span;
            path.names.push(name);
            return base;
        }
        Expr::DotIdentifier {
            expr: Spine::new(base),
            name,
            span,
        }
    }

    pub(super) fn parse_replace_fields_target(&mut self) -> Expr {
        if !self.at(TokenKind::LParen) {
            return self.parse_generalized_path_expression();
        }
        let open = self.span();
        let (extension, close) = self.parse_extension_path();
        let mut path = Expr::Parenthesized {
            inner: Box::new(Expr::Path(extension)),
            span: open.to(close),
        };
        while self.at(TokenKind::Dot) {
            path = self.parse_field_access(path);
        }
        path
    }
}

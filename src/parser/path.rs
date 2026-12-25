use super::Parser;
use super::cursor::Terminal;
use crate::ast::{
    Expr, Identifier, IdentifierList, IdentifierOrUnpack, Location, PathExpression, Spine,
};
use crate::error::{Result, Span};
use crate::lexer::keyword::Keyword;
use crate::lexer::string::literal_value;
use crate::lexer::token::TokenKind;

pub(super) fn path_of(name: Identifier) -> PathExpression {
    PathExpression {
        span: name.span,
        names: vec![name],
    }
}

impl Parser<'_> {
    /// The name the word at `span` denotes.
    pub(super) fn identifier_from(&self, span: Span) -> Identifier {
        let source = self.text(span);
        let name = if source.starts_with('`') {
            String::from_utf8(literal_value(source))
                .expect("an escape in an identifier denotes a character")
                .into()
        } else {
            source.into()
        };
        Identifier { name, span }
    }

    pub(super) fn path_from(&self, span: Span) -> PathExpression {
        path_of(self.identifier_from(span))
    }

    /// The path that starts with `first`, with room for the names after a `.`.
    fn path_starting_with(&self, first: Identifier) -> PathExpression {
        let mut names = Vec::with_capacity(if self.at(TokenKind::Dot) { 3 } else { 1 });
        let span = first.span;
        names.push(first);
        PathExpression { names, span }
    }

    pub(super) fn parse_path_expression(&mut self) -> Result<PathExpression> {
        let first = self.parse_identifier()?;
        self.continue_path_expression(first)
    }

    pub(super) fn continue_path_expression(&mut self, first: Identifier) -> Result<PathExpression> {
        self.extend_path_expression(self.path_starting_with(first))
    }

    pub(super) fn extend_path_expression(
        &mut self,
        mut path: PathExpression,
    ) -> Result<PathExpression> {
        while self.eat(TokenKind::Dot) {
            let id = self.parse_identifier()?;
            path.span = path.span.to(id.span);
            path.names.push(id);
        }
        Ok(path)
    }

    pub(super) fn parse_path_expression_deferring_dot(&mut self) -> Result<PathExpression> {
        let first = self.parse_identifier()?;
        Ok(self.extend_path_expression_deferring_dot(self.path_starting_with(first)))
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

    pub(super) fn parse_identifier(&mut self) -> Result<Identifier> {
        if !self.at_identifier() {
            return Err(self.unexpected());
        }
        let span = self.bump();
        Ok(self.identifier_from(span))
    }

    pub(super) fn parse_identifier_list(&mut self) -> Result<IdentifierList> {
        Ok(self.comma_separated(Self::parse_identifier)?.into())
    }

    pub(super) fn parse_identifier_or_unpack(&mut self) -> Result<IdentifierOrUnpack> {
        if self.at(TokenKind::DoubleStar) {
            self.parse_unpack_expression()
                .map(IdentifierOrUnpack::Unpack)
        } else {
            self.parse_identifier().map(IdentifierOrUnpack::Identifier)
        }
    }

    pub(super) fn at_keyword_path(&self, kw: Keyword) -> bool {
        self.at(kw) && self.identifier_at(1)
    }

    pub(super) fn parse_maybe_dashed_path_expression(&mut self) -> Result<PathExpression> {
        let (path, _) = self.parse_maybe_dashed_name()?;
        self.extend_path_expression(path)
    }

    /// Parses the first name of a path, in which a project such as `my-project-1` needs no
    /// backquotes, and returns whether it had dashes. Such a name brings the next one along
    /// if it ends in digits, as the lexer reads the `1.` of `my-project-1.dataset` as a number.
    pub(super) fn parse_maybe_dashed_name(&mut self) -> Result<(PathExpression, bool)> {
        let mut is_quoted = self.at_quoted_identifier();
        let first = self.parse_identifier()?;
        if !self.at(TokenKind::Minus) {
            return Ok((self.path_starting_with(first), false));
        }
        let mut names = vec![first.name.to_string()];
        let mut span = first.span;
        while self.at(TokenKind::Minus) {
            let dash = self.bump();
            let word = self.span();
            is_quoted |= self.at_quoted_identifier();
            let is_float = self.at(TokenKind::FloatLiteral);
            if !is_float && !self.at(TokenKind::IntLiteral) && !self.at_identifier() {
                return Err(self.unexpected());
            }
            self.bump();
            let next_name = self.parse_if(is_float, Self::parse_identifier)?;
            if is_quoted || span.end != dash.start || dash.end != word.start {
                return Err(self.error(dash, "Unexpected \"-\""));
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
        Ok((PathExpression { names, span }, true))
    }

    fn at_quoted_identifier(&self) -> bool {
        matches!(self.kind(), TokenKind::Identifier { quoted: true, .. })
    }

    pub(super) fn parse_maybe_dashed_generalized_path_expression(&mut self) -> Result<Expr> {
        let (path, is_dashed) = self.parse_maybe_dashed_name()?;
        if is_dashed {
            return self.extend_path_expression(path).map(Expr::Path);
        }
        self.continue_generalized_path_expression(path)
    }

    pub(super) fn parse_generalized_path_expression(&mut self) -> Result<Expr> {
        let first = self.parse_identifier()?;
        self.continue_generalized_path_expression(self.path_starting_with(first))
    }

    fn continue_generalized_path_expression(&mut self, first: PathExpression) -> Result<Expr> {
        let mut path = Expr::Path(first);
        loop {
            path = match self.kind() {
                TokenKind::Dot => self.parse_field_access(path)?,
                TokenKind::LBracket => self.parse_array_element(path)?,
                _ => return Ok(path),
            };
        }
    }

    pub(super) fn parse_array_element(&mut self, array: Expr) -> Result<Expr> {
        let bracket_loc = self.bump();
        let position = self.parse_expr(0)?;
        let close = self.expect(TokenKind::RBracket)?;
        Ok(Expr::ArrayElement {
            span: array.span_with_parentheses().to(close),
            array: Spine::new(array),
            position: Box::new(position),
            bracket_loc: Location { span: bracket_loc },
        })
    }

    /// Parses `.name` or `.(path.of.extension)` after `base`.
    fn parse_field_access(&mut self, mut base: Expr) -> Result<Expr> {
        self.bump();
        if self.eat(TokenKind::LParen) {
            let path = self.parse_path_expression()?;
            let close = self.expect_after_path(TokenKind::RParen)?;
            return Ok(Expr::DotGeneralizedField {
                span: base.span_with_parentheses().to(close),
                expr: Spine::new(base),
                path,
            });
        }
        let name = self.parse_identifier()?;
        let span = base.span_with_parentheses().to(name.span);
        if let Expr::Path(path) = &mut base {
            path.span = span;
            path.names.push(name);
            return Ok(base);
        }
        Ok(Expr::DotIdentifier {
            expr: Spine::new(base),
            name,
            span,
        })
    }

    pub(super) fn parse_replace_fields_target(&mut self) -> Result<Expr> {
        if !self.at(TokenKind::LParen) {
            return self.parse_generalized_path_expression();
        }
        let open = self.bump();
        let extension = self.parse_path_expression()?;
        let close = self.expect_after_path(TokenKind::RParen)?;
        let mut path = Expr::Parenthesized {
            inner: Box::new(Expr::Path(extension)),
            span: open.to(close),
        };
        while self.at(TokenKind::Dot) {
            path = self.parse_field_access(path)?;
        }
        Ok(path)
    }

    /// Fails unless `want` follows a path expression, which a `.` would have continued.
    pub(super) fn require_after_path(&self, want: impl Terminal) -> Result<()> {
        if self.at(&want) {
            return Ok(());
        }
        let mut names = want.names();
        names.push(".");
        Err(self.expected_one_of(&names))
    }

    /// Consumes `want` after a path expression, which a `.` would have continued.
    pub(super) fn expect_after_path(&mut self, want: impl Terminal) -> Result<Span> {
        self.require_after_path(want)?;
        Ok(self.bump())
    }
}

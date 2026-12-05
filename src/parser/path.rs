use super::Parser;
use crate::ast::{Expr, Identifier, IdentifierList, IdentifierOrUnpack, PathExpression, Spine};
use crate::error::{Result, Span};
use crate::lexer::keyword::KeywordId;
use crate::lexer::token::TokenKind;
use crate::parser::expected::Expectation;
use crate::parser::list::list_span;

fn trim_float_dot(mut part: String) -> String {
    if part.ends_with('.') {
        part.truncate(part.len() - 1);
    }
    part
}

pub(super) fn path_of(name: Identifier) -> PathExpression {
    PathExpression {
        span: name.span,
        names: vec![name],
    }
}

pub(super) enum LeadingName {
    Plain(Identifier),
    Dashed(Vec<Identifier>),
}

impl Parser<'_> {
    pub(super) fn identifier_from(&self, span: Span) -> Identifier {
        Identifier {
            name: self.text(span).to_string(),
            span,
        }
    }

    pub(super) fn path_from(&self, span: Span) -> PathExpression {
        path_of(self.identifier_from(span))
    }

    pub(super) fn parse_path_expression(&mut self) -> Result<PathExpression> {
        let first = self.parse_identifier()?;
        self.continue_path_expression(first)
    }

    pub(super) fn continue_path_expression(&mut self, first: Identifier) -> Result<PathExpression> {
        self.extend_path_expression(path_of(first))
    }

    fn extend_path_expression(&mut self, mut path: PathExpression) -> Result<PathExpression> {
        while self.eat_token(&TokenKind::Dot) {
            let id = self.parse_identifier()?;
            path.span = path.span.to(id.span);
            path.names.push(id);
        }
        Ok(path)
    }

    pub(super) fn parse_path_expression_deferring_dot(&mut self) -> Result<PathExpression> {
        let first = self.parse_identifier()?;
        Ok(self.continue_path_expression_deferring_dot(first))
    }

    pub(super) fn continue_path_expression_deferring_dot(
        &mut self,
        first: Identifier,
    ) -> PathExpression {
        let mut path = path_of(first);
        while self.at_token(&TokenKind::Dot) {
            if !self.peek_identifier(1) {
                break;
            }
            self.bump();
            let id = self.parse_identifier();
            let id = id.expect("guarded: next token is an identifier");
            path.span = path.span.to(id.span);
            path.names.push(id);
        }
        path
    }

    pub(super) fn parse_identifier(&mut self) -> Result<Identifier> {
        let span = self.span();
        let Some(name) = self.take_identifier() else {
            return Err(self.unexpected());
        };
        Ok(Identifier { name, span })
    }

    pub(super) fn continue_identifier_list(&mut self, first: Identifier) -> Result<IdentifierList> {
        let mut names = vec![first];
        while self.eat_token(&TokenKind::Comma) {
            names.push(self.parse_identifier()?);
        }
        let span = list_span(&names, |id| id.span);
        Ok(IdentifierList { names, span })
    }

    pub(super) fn parse_identifier_or_unpack(&mut self) -> Result<IdentifierOrUnpack> {
        if self.at_token(&TokenKind::DoubleStar) {
            return Ok(IdentifierOrUnpack::Unpack(self.parse_unpack_expression()?));
        }
        Ok(IdentifierOrUnpack::Identifier(self.parse_identifier()?))
    }

    pub(super) fn at_keyword_path(&self, kw: KeywordId) -> bool {
        self.at_unreserved(kw) && self.peek_identifier(1)
    }

    fn parse_maybe_dashed<T>(
        &mut self,
        plain: impl FnOnce(&mut Self, Identifier) -> Result<T>,
        dashed: impl FnOnce(PathExpression) -> T,
    ) -> Result<T> {
        match self.parse_leading_name()? {
            LeadingName::Plain(first) => plain(self, first),
            LeadingName::Dashed(names) => Ok(dashed(self.finish_dashed_path_expression(names)?)),
        }
    }

    pub(super) fn parse_maybe_dashed_path_expression(&mut self) -> Result<PathExpression> {
        self.parse_maybe_dashed(Self::continue_path_expression, |path| path)
    }

    pub(super) fn finish_dashed_path_expression(
        &mut self,
        names: Vec<Identifier>,
    ) -> Result<PathExpression> {
        let span = names
            .first()
            .expect("a dashed identifier has at least one component")
            .span;
        self.extend_path_expression(PathExpression { names, span })
    }

    pub(super) fn parse_leading_name(&mut self) -> Result<LeadingName> {
        let quoted = matches!(self.kind(), TokenKind::Identifier { quoted: true, .. });
        let first = self.parse_identifier()?;
        if !self.at_token(&TokenKind::Minus) {
            return Ok(LeadingName::Plain(first));
        }
        Ok(LeadingName::Dashed(
            self.parse_dashed_identifier(first, quoted)?,
        ))
    }

    fn parse_dashed_identifier(
        &mut self,
        first: Identifier,
        first_quoted: bool,
    ) -> Result<Vec<Identifier>> {
        let mut parts = vec![trim_float_dot(first.name)];
        let mut span = first.span;
        let mut leading = first_quoted;
        while self.at_token(&TokenKind::Minus) {
            let dash = self.span();
            let left_adjacent = span.end == dash.start;
            self.bump();
            let right_adjacent = dash.end == self.span().start;
            let mut end = self.span();
            let float = self.take_float_literal();
            let is_float = float.is_some();
            let (raw, quoted) = match float {
                Some(text) => (text, false),
                None => self.parse_identifier_or_integer()?,
            };
            let next_component = self.parse_if(is_float, Self::parse_identifier)?;
            if let Some(id) = &next_component {
                end = id.span;
            }
            if !left_adjacent || !right_adjacent || leading || quoted {
                return Err(self.error(dash, "Unexpected \"-\""));
            }
            let component = parts.last_mut().expect("seeded with one component");
            component.push('-');
            component.push_str(raw.strip_suffix('.').unwrap_or(&raw));
            if let Some(id) = next_component {
                parts.push(trim_float_dot(id.name));
            }
            span = span.to(end);
            leading = false;
        }
        Ok(parts
            .into_iter()
            .map(|name| Identifier { name, span })
            .collect())
    }

    fn parse_identifier_or_integer(&mut self) -> Result<(String, bool)> {
        let quoted = matches!(self.kind(), TokenKind::Identifier { quoted: true, .. });
        if let Some(name) = self.take_identifier() {
            return Ok((name, quoted));
        }
        if let Some(text) = self.take_int_literal() {
            return Ok((text, false));
        }
        Err(self.unexpected())
    }

    pub(super) fn parse_maybe_dashed_generalized_path_expression(&mut self) -> Result<Expr> {
        self.parse_maybe_dashed(Self::continue_generalized_path_expression, Expr::Path)
    }

    pub(super) fn parse_generalized_path_expression(&mut self) -> Result<Expr> {
        let name = self.parse_identifier()?;
        self.continue_generalized_path_expression(name)
    }

    fn continue_generalized_path_expression(&mut self, name: Identifier) -> Result<Expr> {
        let mut path = Expr::Path(path_of(name));
        loop {
            match self.kind() {
                TokenKind::Dot => {
                    match self.peek_kind(1) {
                        Some(TokenKind::LParen) => {
                            path = self.parse_dot_generalized_field(path)?;
                            continue;
                        }
                        Some(TokenKind::Identifier { .. }) => {}
                        _ => {
                            self.bump();
                            return Err(self.unexpected());
                        }
                    }
                    self.bump();
                    let field = self.parse_identifier()?;
                    if let Expr::Path(p) = &mut path {
                        p.span = p.span.to(field.span);
                        p.names.push(field);
                    } else {
                        path = Expr::DotIdentifier {
                            span: path.span().to(field.span),
                            expr: Spine::new(path),
                            name: field,
                        };
                    }
                }
                TokenKind::LBracket => {
                    let bracket_loc = self.bump();
                    let position = self.parse_expr(0)?;
                    let close = self.expect_token(&TokenKind::RBracket)?;
                    path = Expr::ArrayElement {
                        span: path.span().to(close),
                        array: Spine::new(path),
                        position: Box::new(position),
                        bracket_loc,
                    };
                }
                _ => return Ok(path),
            }
        }
    }

    fn parse_generalized_extension_path(&mut self) -> Result<Expr> {
        let open = self.bump();
        let inner = self.parse_path_expression()?;
        let close = self.expect_end_of_extension_path()?;
        let mut path = Expr::Parenthesized {
            span: open.to(close),
            inner: Box::new(Expr::Path(inner)),
        };
        while self.at_token(&TokenKind::Dot) {
            if self.peek_token(1, &TokenKind::LParen) {
                path = self.parse_dot_generalized_field(path)?;
                continue;
            }
            self.bump();
            let field = self.parse_identifier()?;
            path = Expr::DotIdentifier {
                span: path.span().to(field.span),
                expr: Spine::new(path),
                name: field,
            };
        }
        Ok(path)
    }

    fn parse_dot_generalized_field(&mut self, base: Expr) -> Result<Expr> {
        self.bump();
        self.bump();
        let field = self.parse_path_expression()?;
        let close = self.expect_end_of_extension_path()?;
        Ok(Expr::DotGeneralizedField {
            span: base.span().to(close),
            expr: Spine::new(base),
            path: field,
        })
    }

    pub(super) fn parse_replace_fields_target(&mut self) -> Result<Expr> {
        if self.at_lparen() {
            self.parse_generalized_extension_path()
        } else {
            self.parse_generalized_path_expression()
        }
    }

    pub(super) fn expect_end_of_extension_path(&mut self) -> Result<Span> {
        match self.kind() {
            TokenKind::RParen => Ok(self.bump()),
            _ => Err(self.expected_dot_or(Expectation::Token(")"))),
        }
    }
}

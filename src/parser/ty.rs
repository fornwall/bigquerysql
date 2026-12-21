use crate::ast::{
    Collate, FunctionTypeArgList, PathExpression, StructField, Type, TypeKind, TypeParameter,
    TypeParameterList,
};
use crate::error::Result;
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;
use crate::parser::Parser;

impl Parser<'_> {
    pub(in crate::parser) fn parse_type(&mut self) -> Result<Type> {
        self.parse_type_accepting_collate(true)
    }

    pub(in crate::parser) fn parse_type_accepting_collate(
        &mut self,
        accepts_collate: bool,
    ) -> Result<Type> {
        self.recurse(|p| {
            let start = p.span();
            let kind = p.parse_raw_type()?;
            let parameters = p.parse_type_parameters()?;
            let collate = if accepts_collate {
                p.parse_collate_clause()?
            } else {
                None
            };
            Ok(Type {
                kind,
                parameters,
                collate,
                span: start.to(p.prev_span()),
            })
        })
    }

    fn parse_raw_type(&mut self) -> Result<TypeKind> {
        let is_template = self.at_nth(1, TokenKind::Lt);
        match self.kind().keyword() {
            Some(kw::ARRAY) => self
                .parse_template(Self::parse_type)
                .map(|element| TypeKind::Array(Box::new(element))),
            Some(kw::RANGE) => self
                .parse_template(Self::parse_type)
                .map(|element| TypeKind::Range(Box::new(element))),
            Some(kw::STRUCT) => self
                .parse_template(|p| p.parse_struct_fields(Self::parse_struct_field))
                .map(TypeKind::Struct),
            Some(kw::MAP) if is_template => self
                .parse_template(|p| p.parse_map_key_and_value(Self::parse_type))
                .map(|(key, value)| TypeKind::Map { key, value }),
            Some(kw::FUNCTION) if is_template => self.parse_function_type(),
            _ => self.parse_simple_type_name().map(TypeKind::Simple),
        }
    }

    pub(super) fn parse_map_key_and_value<T>(
        &mut self,
        mut parse_type: impl FnMut(&mut Self) -> Result<T>,
    ) -> Result<(Box<T>, Box<T>)> {
        let key = Box::new(parse_type(self)?);
        self.expect(TokenKind::Comma)?;
        Ok((key, Box::new(parse_type(self)?)))
    }

    /// The name of a type, which may be the reserved word `INTERVAL`.
    pub(super) fn parse_simple_type_name(&mut self) -> Result<PathExpression> {
        match self.eat_span(kw::INTERVAL) {
            Some(span) => Ok(self.path_from(span)),
            None => self.parse_path_expression(),
        }
    }

    /// A type written without parameters or `COLLATE`, as the `STRUCT<x INT64>` of the
    /// constructor `STRUCT<x INT64>(1)` or the `RANGE<DATE>` of a range literal.
    pub(in crate::parser) fn parse_type_without_suffixes(&mut self) -> Result<Type> {
        self.parse_suffixless_type(Self::parse_raw_type)
    }

    /// The type name that `NEW` constructs, such as `my.package.Message`.
    pub(in crate::parser) fn parse_type_name(&mut self) -> Result<Type> {
        self.parse_suffixless_type(|p| p.parse_simple_type_name().map(TypeKind::Simple))
    }

    fn parse_suffixless_type(
        &mut self,
        f: impl FnOnce(&mut Self) -> Result<TypeKind>,
    ) -> Result<Type> {
        let start = self.span();
        let kind = f(self)?;
        Ok(Type {
            kind,
            parameters: None,
            collate: None,
            span: start.to(self.prev_span()),
        })
    }

    fn parse_struct_field(&mut self) -> Result<StructField> {
        let start = self.span();
        let name = self.parse_if(
            self.at_identifier() && self.at_type_start(1),
            Self::parse_identifier,
        )?;
        let ty = self.parse_type()?;
        let span = start.to(ty.span);
        Ok(StructField { name, ty, span })
    }

    pub(in crate::parser) fn at_type_start(&self, offset: usize) -> bool {
        matches!(
            self.peek_kind(offset),
            TokenKind::Identifier { .. }
                | TokenKind::Keyword(kw::ARRAY | kw::STRUCT | kw::RANGE | kw::INTERVAL)
        )
    }

    fn parse_function_type(&mut self) -> Result<TypeKind> {
        let start = self.span();
        self.parse_template(|p| {
            let args = if let Some(span) = p.eat_pair(TokenKind::LParen, TokenKind::RParen) {
                FunctionTypeArgList {
                    items: Vec::new(),
                    span,
                }
            } else if p.eat(TokenKind::LParen) {
                let types = p.comma_separated(Parser::parse_type)?;
                let span = start.to(p.prev_span());
                p.expect_list_close(TokenKind::RParen)?;
                FunctionTypeArgList { items: types, span }
            } else {
                let ty = p.parse_type()?;
                FunctionTypeArgList {
                    span: ty.span,
                    items: vec![ty],
                }
            };
            p.expect(TokenKind::Arrow)?;
            Ok(TypeKind::Function {
                args,
                result: Box::new(p.parse_type()?),
            })
        })
    }

    pub(in crate::parser) fn parse_type_parameters(&mut self) -> Result<Option<TypeParameterList>> {
        let Some(start) = self.eat_span(TokenKind::LParen) else {
            return Ok(None);
        };
        let mut parameters = vec![self.parse_type_parameter()?];
        while let Some(comma) = self.eat_span(TokenKind::Comma) {
            if self.at(TokenKind::RParen) {
                return Err(self.error(
                    comma,
                    "Trailing comma in type parameter list is not allowed.",
                ));
            }
            parameters.push(self.parse_type_parameter()?);
        }
        let span = start.to(self.prev_span());
        self.expect_list_close(TokenKind::RParen)?;
        Ok(Some(TypeParameterList {
            items: parameters,
            span,
        }))
    }

    fn parse_type_parameter(&mut self) -> Result<TypeParameter> {
        if self.at(kw::MAX) {
            return Ok(TypeParameter::Max { span: self.bump() });
        }
        match self.kind() {
            TokenKind::IntLiteral
            | TokenKind::FloatLiteral
            | TokenKind::StringLiteral
            | TokenKind::BytesLiteral
            | TokenKind::Keyword(kw::TRUE | kw::FALSE) => {
                Ok(TypeParameter::Literal(self.parse_atom()?))
            }
            _ => Err(self.unexpected()),
        }
    }

    pub(in crate::parser) fn parse_default_collate_clause(&mut self) -> Result<Option<Collate>> {
        self.parse_after(kw::DEFAULT, |p| {
            p.parse_collate_clause()?
                .ok_or_else(|| p.expected(kw::COLLATE))
        })
    }

    pub(in crate::parser) fn parse_collate_clause(&mut self) -> Result<Option<Collate>> {
        self.parse_at(kw::COLLATE, |p| {
            let start = p.bump();
            Ok(Collate {
                value: p.parse_string_literal_or_parameter()?,
                span: start.to(p.prev_span()),
            })
        })
    }

    /// Parses `<...>` after the name at the cursor, with `f` between the brackets.
    pub(super) fn parse_template<T>(
        &mut self,
        f: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        self.bump();
        self.expect(TokenKind::Lt)?;
        let element = f(self)?;
        self.expect_template_close()?;
        Ok(element)
    }

    pub(super) fn parse_struct_fields<T>(
        &mut self,
        f: impl FnMut(&mut Self) -> Result<T>,
    ) -> Result<Vec<T>> {
        if self.at_template_close() {
            return Ok(Vec::new());
        }
        if !self.at_type_start(0) {
            return Err(self.expected(TokenKind::Gt));
        }
        self.comma_separated(f)
    }
}

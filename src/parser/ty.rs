use crate::ast::{
    Collate, FunctionTypeArgList, StructField, Type, TypeKind, TypeParameter, TypeParameterList,
};
use crate::error::Result;
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;
use crate::parser::Parser;
use crate::parser::list::ListCloser;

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
        if self.at(kw::ARRAY) {
            let element = self.parse_bracketed_template(Self::parse_type)?;
            return Ok(TypeKind::Array(Box::new(element)));
        }
        if self.at(kw::RANGE) {
            let element = self.parse_bracketed_template(Self::parse_type)?;
            return Ok(TypeKind::Range(Box::new(element)));
        }
        if self.at(kw::STRUCT) {
            return self.parse_struct_type_kind();
        }
        if self.at_nth(1, TokenKind::Lt) {
            if self.at(kw::MAP) {
                return self.parse_map_type_kind();
            }
            if self.at(kw::FUNCTION) {
                return self.parse_function_type();
            }
        }
        self.parse_type_name_kind()
    }

    fn parse_type_name_kind(&mut self) -> Result<TypeKind> {
        if let Some(span) = self.eat_span(kw::INTERVAL) {
            return Ok(TypeKind::Simple(self.path_from(span)));
        }
        Ok(TypeKind::Simple(self.parse_path_expression()?))
    }

    fn parse_map_type_kind(&mut self) -> Result<TypeKind> {
        self.bump();
        self.bump();
        let key = Box::new(self.parse_type()?);
        self.expect(TokenKind::Comma)?;
        let value = Box::new(self.parse_type()?);
        self.expect_template_close()?;
        Ok(TypeKind::Map { key, value })
    }

    fn parse_struct_type_kind(&mut self) -> Result<TypeKind> {
        self.bump();
        self.expect(TokenKind::Lt)?;
        let fields = self.parse_template_field_list(Parser::parse_struct_field)?;
        self.expect_template_close()?;
        Ok(TypeKind::Struct(fields))
    }

    /// A type written without parameters or `COLLATE`, as the `STRUCT<x INT64>` of the
    /// constructor `STRUCT<x INT64>(1)` or the `RANGE<DATE>` of a range literal.
    pub(in crate::parser) fn parse_type_without_suffixes(&mut self) -> Result<Type> {
        self.parse_suffixless_type(Self::parse_raw_type)
    }

    /// The type name that `NEW` constructs, such as `my.package.Message`.
    pub(in crate::parser) fn parse_type_name(&mut self) -> Result<Type> {
        self.parse_suffixless_type(Self::parse_type_name_kind)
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
        let head = self.bump();
        self.bump();
        let args = if self.at(TokenKind::LParen) {
            let lparen = self.bump();
            if self.at(TokenKind::RParen) {
                let rparen = self.bump();
                FunctionTypeArgList {
                    types: Vec::new(),
                    span: lparen.to(rparen),
                }
            } else {
                let types = self.comma_separated(Parser::parse_type)?;
                let end = self.prev_span();
                self.expect_list_close(ListCloser::Paren)?;
                FunctionTypeArgList {
                    types,
                    span: head.to(end),
                }
            }
        } else {
            let ty = self.parse_type()?;
            let span = ty.span;
            FunctionTypeArgList {
                types: vec![ty],
                span,
            }
        };
        self.expect(TokenKind::Arrow)?;
        let result = Box::new(self.parse_type()?);
        self.expect_template_close()?;
        Ok(TypeKind::Function { args, result })
    }

    pub(in crate::parser) fn parse_type_parameters(&mut self) -> Result<Option<TypeParameterList>> {
        if !self.at(TokenKind::LParen) {
            return Ok(None);
        }
        let start = self.bump();
        let mut parameters = vec![self.parse_type_parameter()?];
        loop {
            if self.at(TokenKind::RParen) {
                break;
            }
            if !self.at(TokenKind::Comma) {
                return Err(self.expected_one_of(&[")", ","]));
            }
            let comma = self.bump();
            if self.at(TokenKind::RParen) {
                return Err(self.error(
                    comma,
                    "Trailing comma in type parameter list is not allowed.",
                ));
            }
            parameters.push(self.parse_type_parameter()?);
        }
        let span = start.to(self.prev_span());
        self.bump();
        Ok(Some(TypeParameterList { parameters, span }))
    }

    fn parse_type_parameter(&mut self) -> Result<TypeParameter> {
        if self.at(kw::MAX) {
            return Ok(TypeParameter::Max(self.bump()));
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
        if !self.eat(kw::DEFAULT) {
            return Ok(None);
        }
        match self.parse_collate_clause()? {
            Some(collate) => Ok(Some(collate)),
            None => Err(self.expected(kw::COLLATE)),
        }
    }

    pub(in crate::parser) fn parse_collate_clause(&mut self) -> Result<Option<Collate>> {
        let Some(start) = self.eat_span(kw::COLLATE) else {
            return Ok(None);
        };
        let value = self.parse_string_literal_or_parameter()?;
        let span = start.to(value.span_with_parentheses());
        Ok(Some(Collate { value, span }))
    }

    pub(super) fn parse_bracketed_template<T>(
        &mut self,
        f: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        self.bump();
        self.expect(TokenKind::Lt)?;
        let element = f(self)?;
        self.expect_template_close()?;
        Ok(element)
    }

    pub(super) fn parse_template_field_list<T>(
        &mut self,
        f: impl FnMut(&mut Self) -> Result<T>,
    ) -> Result<Vec<T>> {
        if self.at_template_close() {
            return Ok(Vec::new());
        }
        if !self.at_type_start(0) {
            return Err(self.expected_one_of(&[">"]));
        }
        self.comma_separated(f)
    }
}

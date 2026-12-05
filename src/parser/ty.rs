use crate::ast::{
    Collate, FunctionTypeArgList, StructField, Type, TypeKind, TypeParameter, TypeParameterList,
};
use crate::error::Result;
use crate::lexer::keyword::{id, kw};
use crate::lexer::token::TokenKind;
use crate::parser::Parser;
use crate::parser::expected::Expectation;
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
        if self.at_reserved(kw!("array")) {
            return self.parse_array_type_kind();
        }
        if self.at_reserved(kw!("range")) {
            return self.parse_range_type_kind();
        }
        if self.at_reserved(kw!("struct")) {
            return self.parse_struct_type_kind();
        }
        if self.peek_token(1, &TokenKind::Lt) {
            if self.at_unreserved(kw!("map")) {
                return self.parse_map_type_kind();
            }
            if self.at_unreserved(kw!("function")) {
                return self.parse_function_type();
            }
        }
        self.parse_type_name_kind()
    }

    fn parse_type_name_kind(&mut self) -> Result<TypeKind> {
        if let Some(span) = self.eat_reserved_span(kw!("interval")) {
            return Ok(TypeKind::Simple(self.path_from(span)));
        }
        Ok(TypeKind::Simple(self.parse_path_expression()?))
    }

    fn parse_map_type_kind(&mut self) -> Result<TypeKind> {
        self.bump();
        self.bump();
        let key = Box::new(self.parse_type()?);
        self.expect_token(&TokenKind::Comma)?;
        let value = Box::new(self.parse_type()?);
        self.expect_template_close()?;
        Ok(TypeKind::Map { key, value })
    }

    pub(in crate::parser) fn parse_type_name(&mut self) -> Result<Type> {
        self.parse_suffixless_type(Self::parse_type_name_kind)
    }

    pub(in crate::parser) fn parse_map_type(&mut self) -> Result<Type> {
        self.parse_suffixless_type(Self::parse_map_type_kind)
    }

    fn parse_array_type_kind(&mut self) -> Result<TypeKind> {
        Ok(TypeKind::Array(Box::new(
            self.parse_bracketed_template(Self::parse_type)?,
        )))
    }

    fn parse_range_type_kind(&mut self) -> Result<TypeKind> {
        Ok(TypeKind::Range(Box::new(
            self.parse_bracketed_template(Self::parse_type)?,
        )))
    }

    fn parse_struct_type_kind(&mut self) -> Result<TypeKind> {
        self.bump();
        self.expect_token(&TokenKind::Lt)?;
        let fields = self.parse_template_field_list(Parser::parse_struct_field)?;
        self.expect_template_close()?;
        Ok(TypeKind::Struct(fields))
    }

    pub(in crate::parser) fn parse_array_type(&mut self) -> Result<Type> {
        self.parse_suffixless_type(Self::parse_array_type_kind)
    }

    pub(in crate::parser) fn parse_range_type(&mut self) -> Result<Type> {
        self.parse_suffixless_type(Self::parse_range_type_kind)
    }

    pub(in crate::parser) fn parse_struct_type(&mut self) -> Result<Type> {
        self.parse_suffixless_type(Self::parse_struct_type_kind)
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
            Some(
                TokenKind::Identifier { .. }
                    | TokenKind::Keyword(id::ARRAY | id::STRUCT | id::RANGE | id::INTERVAL)
            )
        )
    }

    fn parse_function_type(&mut self) -> Result<TypeKind> {
        let head = self.bump();
        self.bump();
        let args = if self.at_lparen() {
            let lparen = self.bump();
            if self.at_rparen() {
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
        self.expect_token(&TokenKind::Arrow)?;
        let result = Box::new(self.parse_type()?);
        self.expect_template_close()?;
        Ok(TypeKind::Function { args, result })
    }

    pub(in crate::parser) fn parse_type_parameters(&mut self) -> Result<Option<TypeParameterList>> {
        if !self.at_lparen() {
            return Ok(None);
        }
        let start = self.bump();
        let mut parameters = vec![self.parse_type_parameter()?];
        loop {
            if self.at_rparen() {
                break;
            }
            if !self.at_comma() {
                return Err(
                    self.expected_one_of(&[Expectation::Token(")"), Expectation::Token(",")])
                );
            }
            let comma = self.bump();
            if self.at_rparen() {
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
        if self.at_unreserved(kw!("max")) {
            return Ok(TypeParameter::Max(self.bump()));
        }
        match self.kind() {
            TokenKind::IntLiteral
            | TokenKind::FloatLiteral { .. }
            | TokenKind::StringLiteral { .. }
            | TokenKind::BytesLiteral { .. }
            | TokenKind::Keyword(id::TRUE | id::FALSE) => {
                Ok(TypeParameter::Literal(self.parse_atom()?))
            }
            _ => Err(self.unexpected()),
        }
    }

    pub(in crate::parser) fn parse_default_collate_clause(&mut self) -> Result<Option<Collate>> {
        if !self.eat_reserved(kw!("default")) {
            return Ok(None);
        }
        match self.parse_collate_clause()? {
            Some(collate) => Ok(Some(collate)),
            None => Err(self.expected_kw("collate")),
        }
    }

    pub(in crate::parser) fn parse_collate_clause(&mut self) -> Result<Option<Collate>> {
        let Some(start) = self.eat_reserved_span(kw!("collate")) else {
            return Ok(None);
        };
        let value = self.parse_string_literal_or_parameter()?;
        let span = start.to(value.span());
        Ok(Some(Collate { value, span }))
    }

    pub(super) fn parse_bracketed_template<T>(
        &mut self,
        f: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        self.bump();
        self.expect_token(&TokenKind::Lt)?;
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
            return Err(self.expected_one_of(&[Expectation::Token(">")]));
        }
        self.comma_separated(f)
    }
}

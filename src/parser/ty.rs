use crate::ast::{
    Collate, PathExpression, StructField, Type, TypeKind, TypeParameter, TypeParameterList,
};
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;
use crate::parser::Parser;

impl Parser<'_> {
    pub(crate) fn parse_type(&mut self) -> Type {
        self.parse_type_accepting_collate(true)
    }

    pub(crate) fn parse_type_accepting_collate(&mut self, accepts_collate: bool) -> Type {
        self.recurse(|p| {
            let start = p.span();
            let kind = p.parse_raw_type();
            let parameters = p.parse_type_parameters();
            let collate = if accepts_collate {
                p.parse_collate_clause()
            } else {
                None
            };
            Type {
                kind,
                parameters,
                collate,
                span: start.to(p.prev_span()),
            }
        })
    }

    fn parse_raw_type(&mut self) -> TypeKind {
        let is_template = self.at_nth(1, TokenKind::Lt);
        match self.kind().keyword() {
            Some(kw::ARRAY) => TypeKind::Array(Box::new(self.parse_template(Self::parse_type))),
            Some(kw::RANGE) => TypeKind::Range(Box::new(self.parse_template(Self::parse_type))),
            Some(kw::STRUCT) => TypeKind::Struct(
                self.parse_template(|p| p.parse_struct_fields(Self::parse_struct_field)),
            ),
            Some(kw::MAP) if is_template => {
                let (key, value) =
                    self.parse_template(|p| p.parse_map_key_and_value(Self::parse_type));
                TypeKind::Map { key, value }
            }
            Some(kw::FUNCTION) if is_template => self.parse_function_type(),
            _ => TypeKind::Simple(self.parse_simple_type_name()),
        }
    }

    pub(super) fn parse_map_key_and_value<T>(
        &mut self,
        mut parse_type: impl FnMut(&mut Self) -> T,
    ) -> (Box<T>, Box<T>) {
        let key = Box::new(parse_type(self));
        self.expect(TokenKind::Comma);
        (key, Box::new(parse_type(self)))
    }

    /// The name of a type, which may be the reserved word `INTERVAL`.
    pub(super) fn parse_simple_type_name(&mut self) -> PathExpression {
        match self.eat_span(kw::INTERVAL) {
            Some(span) => self.path_from(span),
            None => self.parse_path_expression(),
        }
    }

    /// A type written without parameters or `COLLATE`, as the `STRUCT<x INT64>` of the
    /// constructor `STRUCT<x INT64>(1)` or the `RANGE<DATE>` of a range literal.
    pub(crate) fn parse_type_without_suffixes(&mut self) -> Type {
        self.parse_suffixless_type(Self::parse_raw_type)
    }

    /// The type name that `NEW` constructs, such as `my.package.Message`.
    pub(crate) fn parse_type_name(&mut self) -> Type {
        self.parse_suffixless_type(|p| TypeKind::Simple(p.parse_simple_type_name()))
    }

    fn parse_suffixless_type(&mut self, f: impl FnOnce(&mut Self) -> TypeKind) -> Type {
        let start = self.span();
        let kind = f(self);
        Type {
            kind,
            parameters: None,
            collate: None,
            span: start.to(self.prev_span()),
        }
    }

    fn parse_struct_field(&mut self) -> StructField {
        let start = self.span();
        let name = self.at_name_and_type().then(|| self.parse_identifier());
        let ty = self.parse_type();
        let span = start.to(ty.span);
        StructField { name, ty, span }
    }

    pub(super) fn at_name_and_type(&self) -> bool {
        self.at_identifier() && self.at_type_start(1)
    }

    pub(crate) fn at_type_start(&self, offset: usize) -> bool {
        matches!(
            self.peek_kind(offset),
            TokenKind::Identifier { .. }
                | TokenKind::Keyword(kw::ARRAY | kw::STRUCT | kw::RANGE | kw::INTERVAL)
        )
    }

    fn parse_function_type(&mut self) -> TypeKind {
        let start = self.span();
        self.parse_template(|p| {
            let args = if let Some(span) = p.eat_pair(TokenKind::LParen, TokenKind::RParen) {
                (Vec::new(), span).into()
            } else if p.eat(TokenKind::LParen) {
                let types = p.comma_separated(Parser::parse_type);
                let span = start.to(p.prev_span());
                p.expect_or(TokenKind::RParen, &[","]);
                (types, span).into()
            } else {
                let ty = p.parse_type();
                vec![ty].into()
            };
            p.expect(TokenKind::Arrow);
            TypeKind::Function {
                args,
                result: Box::new(p.parse_type()),
            }
        })
    }

    pub(crate) fn parse_type_parameters(&mut self) -> Option<TypeParameterList> {
        let start = self.eat_span(TokenKind::LParen)?;
        let mut parameters = vec![self.parse_type_parameter()];
        while let Some(comma) = self.eat_span(TokenKind::Comma) {
            if self.at(TokenKind::RParen) {
                self.fail(
                    comma,
                    "Trailing comma in type parameter list is not allowed.",
                );
            }
            parameters.push(self.parse_type_parameter());
        }
        let span = start.to(self.prev_span());
        self.expect_or(TokenKind::RParen, &[","]);
        Some((parameters, span).into())
    }

    fn parse_type_parameter(&mut self) -> TypeParameter {
        if self.at(kw::MAX) {
            return TypeParameter::Max { span: self.bump() };
        }
        match self.kind() {
            TokenKind::IntLiteral
            | TokenKind::FloatLiteral
            | TokenKind::StringLiteral
            | TokenKind::BytesLiteral
            | TokenKind::Keyword(kw::TRUE | kw::FALSE) => TypeParameter::Literal(self.parse_atom()),
            _ => {
                self.fail_unexpected();
                TypeParameter::Max { span: self.span() }
            }
        }
    }

    pub(crate) fn parse_default_collate_clause(&mut self) -> Option<Collate> {
        self.eat(kw::DEFAULT).then(|| self.parse_collate())
    }

    pub(crate) fn parse_collate_clause(&mut self) -> Option<Collate> {
        self.at(kw::COLLATE).then(|| self.parse_collate())
    }

    fn parse_collate(&mut self) -> Collate {
        let start = self.expect(kw::COLLATE);
        Collate {
            value: self.parse_string_literal_or_parameter(),
            span: start.to(self.prev_span()),
        }
    }

    /// Parses `<...>` after the name at the cursor, with `f` between the brackets.
    pub(super) fn parse_template<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> T {
        self.bump();
        self.expect(TokenKind::Lt);
        let element = f(self);
        self.expect_template_close();
        element
    }

    pub(super) fn parse_struct_fields<T>(&mut self, f: impl FnMut(&mut Self) -> T) -> Vec<T> {
        if self.at_template_close() {
            return Vec::new();
        }
        if !self.at_type_start(0) {
            self.fail_expected(&[">"]);
        }
        self.comma_separated(f)
    }
}

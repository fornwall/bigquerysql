use super::call::FUNCTION_NAME_KEYWORDS;
use super::literal::typed_literal_kind;
use super::{ExprContext, binding_power};
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;
use crate::parser::Parser;
use crate::parser::path::path_of;
use crate::parser::select::aliased_select_column;

impl Parser<'_> {
    pub(super) fn parse_prefix(&mut self, context: ExprContext) -> Result<Expr> {
        let atom = match self.kind() {
            TokenKind::Minus => return self.parse_unary(UnaryOp::Minus, binding_power::UNARY),
            TokenKind::Plus => return self.parse_unary(UnaryOp::Plus, binding_power::UNARY),
            TokenKind::Tilde => return self.parse_unary(UnaryOp::BitNot, binding_power::UNARY),
            TokenKind::Keyword(kw::NOT) => {
                if self.at_nth(1, [kw::BETWEEN, kw::IN, kw::LIKE, kw::DISTINCT]) {
                    return Err(self.unexpected());
                }
                return self.parse_unary(UnaryOp::Not, binding_power::NOT);
            }
            TokenKind::DoubleStar => self.parse_unpack_expression()?,
            _ => self.parse_atom_in(context)?,
        };
        self.parse_postfix(atom, context)
    }

    fn parse_unary(&mut self, op: UnaryOp, binding_power: u8) -> Result<Expr> {
        let start = self.bump();
        let operand = self.parse_expr(binding_power)?;
        if op != UnaryOp::Not {
            self.reject_unparenthesized_not(&operand)?;
        }
        Ok(Expr::Unary {
            op,
            span: start.to(operand.span_with_parentheses()),
            operand: Spine::new(operand),
        })
    }

    pub(crate) fn parse_unpack_expression(&mut self) -> Result<Expr> {
        let start = self.bump();
        let unpack = |operand: Expr| Expr::Unpack {
            span: start.to(operand.span_with_parentheses()),
            operand: Box::new(operand),
        };
        if self.at_column_list_spec() {
            let spec = self.parse_column_list_spec()?;
            return Ok(unpack(spec));
        }
        if self.at(TokenKind::LParen) && self.column_list_spec_starts_at(1) {
            let open = self.bump();
            let spec = self.parse_column_list_spec()?;
            let close = self.expect(TokenKind::RParen)?;
            return Ok(unpack(Expr::Parenthesized {
                inner: Box::new(spec),
                span: open.to(close),
            }));
        }
        let operand = self.parse_expr(binding_power::UNARY)?;
        Ok(unpack(operand))
    }

    pub(crate) fn at_column_list_spec(&self) -> bool {
        self.column_list_spec_starts_at(0)
    }

    fn column_list_spec_starts_at(&self, offset: usize) -> bool {
        self.at_nth(offset, kw::COLUMNS) && self.at_nth(offset + 1, TokenKind::LParen)
    }

    pub(crate) fn parse_column_list_spec(&mut self) -> Result<Expr> {
        let start = self.bump();
        let (expr, close) = self.parse_expr_in_parens()?;
        Ok(Expr::ColumnListSpec {
            expr: Box::new(expr),
            span: start.to(close),
        })
    }

    pub(super) fn parse_postfix(&mut self, mut expr: Expr, context: ExprContext) -> Result<Expr> {
        loop {
            if self.at_pair(TokenKind::Dot, TokenKind::Star) {
                if context == ExprContext::DotStarAllowed {
                    break;
                }
                self.bump();
                return Err(self.unexpected());
            }
            match self.kind() {
                TokenKind::LBrace => expr = self.parse_braced_constructor_suffix(expr)?,
                TokenKind::Dot => {
                    self.bump();
                    if self.at_identifier() || self.at(FUNCTION_NAME_KEYWORDS) {
                        let span = self.bump();
                        let name = self.identifier_from(span);
                        expr = if self.at_chained_call(&expr)? {
                            self.finish_call(path_of(name), Some(expr))?
                        } else {
                            Expr::DotIdentifier {
                                span: expr.span_with_parentheses().to(span),
                                expr: Spine::new(expr),
                                name,
                            }
                        };
                    } else if self.eat(TokenKind::LParen) {
                        let path = self.parse_path_expression()?;
                        let close = self.expect_after_path(TokenKind::RParen)?;
                        expr = if self.at_chained_call(&expr)? {
                            self.finish_call(path, Some(expr))?
                        } else {
                            Expr::DotGeneralizedField {
                                span: expr.span_with_parentheses().to(close),
                                expr: Spine::new(expr),
                                path,
                            }
                        };
                    } else {
                        return Err(self.unexpected());
                    }
                }
                TokenKind::LParen => {
                    let message = if matches!(expr, Expr::FunctionCall { .. }) {
                        "Double function call parentheses"
                    } else {
                        "Function call cannot be applied to this expression. \
                         Function calls require a path, e.g. a.b.c()"
                    };
                    return Err(self.error(self.span(), message));
                }
                TokenKind::DoubleColon | TokenKind::SafeDoubleColon => {
                    expr = self.parse_cast_operator(expr)?;
                }
                TokenKind::LBracket => expr = self.parse_array_element(expr)?,
                _ => break,
            }
        }
        Ok(expr)
    }

    fn parse_cast_operator(&mut self, operand: Expr) -> Result<Expr> {
        let is_safe = self.at(TokenKind::SafeDoubleColon);
        let operator = self.bump();
        let type_name = self.parse_type_accepting_collate(false)?;
        if is_safe
            && matches!(operand, Expr::PositionalParameter { span, .. } if span.end == operator.start)
        {
            return Err(self.error(operator, "?:: must be separated by whitespace or comments"));
        }
        Ok(Expr::CastOperator {
            span: operand.span_with_parentheses().to(type_name.span),
            operand: Spine::new(operand),
            type_name: Box::new(type_name),
            is_safe,
        })
    }

    fn at_chained_call(&self, base: &Expr) -> Result<bool> {
        if !self.at(TokenKind::LParen) {
            return Ok(false);
        }
        if matches!(base, Expr::IntLiteral { .. } | Expr::FloatLiteral { .. }) {
            return Err(self.unexpected());
        }
        Ok(true)
    }

    pub(crate) fn at_expression_start(&self) -> bool {
        matches!(
            self.peek_kind(0),
            TokenKind::Minus
                | TokenKind::Plus
                | TokenKind::Tilde
                | TokenKind::IntLiteral
                | TokenKind::FloatLiteral
                | TokenKind::StringLiteral
                | TokenKind::BytesLiteral
                | TokenKind::Identifier { .. }
                | TokenKind::LParen
                | TokenKind::LBracket
                | TokenKind::LBrace
                | TokenKind::Keyword(
                    kw::NOT
                        | kw::TRUE
                        | kw::FALSE
                        | kw::NULL
                        | kw::CASE
                        | kw::CAST
                        | kw::EXTRACT
                        | kw::INTERVAL
                        | kw::ARRAY
                        | kw::EXISTS
                        | kw::STRUCT
                        | kw::NEW
                )
        ) || self.at_parameter(0)
            || self.at(FUNCTION_NAME_KEYWORDS)
            || self.peek_with_expression(0)
            || self.at(TokenKind::DoubleStar)
    }

    pub(crate) fn at_with_outside_expression(&self) -> bool {
        self.at(kw::WITH) && !self.peek_with_expression(0)
    }

    fn parse_with_expression(&mut self) -> Result<Expr> {
        let start = self.bump();
        self.bump();
        let mut select_list = Vec::new();
        while select_list.is_empty() || (self.at_identifier() && self.at_nth(1, kw::AS)) {
            let name = self.parse_identifier()?;
            let as_span = self.expect(kw::AS)?;
            let value = self.parse_expr(0)?;
            select_list.push(aliased_select_column(value, as_span, name));
            self.expect(TokenKind::Comma)?;
        }
        let expr = self.parse_expr(0)?;
        let rparen = self.expect(TokenKind::RParen)?;
        Ok(Expr::WithExpression {
            select_list: select_list.into(),
            expr: Box::new(expr),
            span: start.to(rparen),
        })
    }

    pub(crate) fn typed_literal_at_cursor(&self) -> Option<TypedLiteralKind> {
        if !matches!(self.kind(), TokenKind::Identifier { quoted: false, .. })
            || !self.at_nth(1, TokenKind::StringLiteral)
        {
            return None;
        }
        typed_literal_kind(self.text(self.span()))
    }

    pub(crate) fn parse_atom(&mut self) -> Result<Expr> {
        self.parse_atom_in(ExprContext::Plain)
    }

    fn parse_atom_in(&mut self, context: ExprContext) -> Result<Expr> {
        let start = self.span();
        if let Some(kind) = self.typed_literal_at_cursor() {
            return self.parse_typed_literal(kind);
        }
        match self.kind() {
            TokenKind::IntLiteral => {
                self.bump();
                let text = self.text(start);
                let hex = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X"));
                let value = match hex {
                    Some(digits) => u64::from_str_radix(digits, 16),
                    None => text.parse(),
                };
                Ok(Expr::IntLiteral {
                    value: value.ok(),
                    span: start,
                })
            }
            TokenKind::FloatLiteral => {
                self.bump();
                Ok(Expr::FloatLiteral { span: start })
            }
            TokenKind::StringLiteral => self.parse_string_literal(),
            TokenKind::BytesLiteral => self.parse_bytes_literal(),
            TokenKind::Keyword(word @ (kw::TRUE | kw::FALSE)) => {
                let value = word == kw::TRUE;
                self.bump();
                Ok(Expr::BoolLiteral { value, span: start })
            }
            TokenKind::Keyword(kw::NULL) => {
                self.bump();
                Ok(Expr::NullLiteral { span: start })
            }
            TokenKind::Keyword(kw::CASE) => self.parse_case(),
            TokenKind::Keyword(kw::CAST) => self.parse_cast(false),
            TokenKind::Keyword(kw::EXTRACT) => self.parse_extract(),
            TokenKind::Keyword(kw::INTERVAL) => self.parse_interval(),
            TokenKind::LBracket => self.parse_array_constructor(start, None),
            TokenKind::Keyword(kw::ARRAY) => self.parse_array_expression(start),
            TokenKind::Keyword(kw::EXISTS) => self.parse_exists_subquery(),
            TokenKind::LBrace => Ok(Expr::BracedConstructor(self.parse_braced_constructor()?)),
            TokenKind::Identifier { quoted: false, .. }
                if self.at(kw::VALUE) && self.value_opens_graph_subquery(context) =>
            {
                self.parse_value_graph_subquery()
            }
            TokenKind::LParen => self.parse_parenthesized(start),
            TokenKind::Keyword(kw::RANGE) if self.at_nth(1, TokenKind::Lt) => {
                self.parse_range_literal()
            }
            TokenKind::Keyword(_) if self.at(FUNCTION_NAME_KEYWORDS) => {
                self.bump();
                if !self.at(TokenKind::LParen) {
                    return Err(self.expected(TokenKind::LParen));
                }
                self.finish_call(self.path_from(start), None)
            }
            TokenKind::Keyword(kw::WITH) if self.peek_with_expression(0) => {
                self.parse_with_expression()
            }
            TokenKind::Keyword(kw::STRUCT) => self.parse_struct_keyword(start),
            TokenKind::Keyword(kw::NEW) => self.parse_new_constructor(start),
            TokenKind::Identifier { quoted: false, .. }
                if self.at_pair(kw::SAFE_CAST, TokenKind::LParen) =>
            {
                self.parse_cast(true)
            }
            TokenKind::Identifier { quoted: false, .. }
                if self.at_pair(kw::REPLACE_FIELDS, TokenKind::LParen) =>
            {
                self.parse_replace_fields()
            }
            TokenKind::Identifier { .. } => self.parse_path_or_call(),
            TokenKind::NamedParameter => self.parse_named_parameter(),
            TokenKind::AtSign if !self.at_hint() => self.parse_named_parameter(),
            TokenKind::PositionalParameter => {
                self.bump();
                let position = self.next_positional_parameter();
                let parameter = Expr::PositionalParameter {
                    position,
                    span: start,
                };
                self.parameters.push(parameter.clone());
                Ok(parameter)
            }
            TokenKind::SystemVariable | TokenKind::DoubleAt => self.parse_system_variable(),
            _ => Err(self.unexpected()),
        }
    }

    #[inline(never)]
    fn parse_array_expression(&mut self, start: Span) -> Result<Expr> {
        match self.peek_kind(1) {
            TokenKind::LBracket => {
                self.bump();
                self.parse_array_constructor(start, None)
            }
            TokenKind::Lt => self.parse_typed_array_constructor(start),
            TokenKind::LBrace => self.parse_array_graph_subquery(start),
            TokenKind::LParen => {
                self.bump();
                self.parse_subquery_after_keyword(SubqueryModifier::Array, start, None)
            }
            _ => {
                self.bump();
                Err(self.expected_one_of(&["(", "<", "[", "{"]))
            }
        }
    }

    #[inline(never)]
    fn parse_typed_array_constructor(&mut self, start: Span) -> Result<Expr> {
        let ty = Box::new(self.parse_type_without_suffixes()?);
        self.parse_array_constructor(start, Some(ty))
    }

    #[inline(never)]
    fn parse_array_graph_subquery(&mut self, start: Span) -> Result<Expr> {
        self.bump();
        let query = self.parse_braced_graph_subquery()?;
        let span = start.to(query.span);
        Ok(Expr::ExpressionSubquery {
            modifier: SubqueryModifier::Array,
            hint: None,
            query,
            span,
        })
    }

    /// Parses `@name` or `@@name`, of which `at_signs` counts the `@`, and returns the span of
    /// the first token. The two are one token unless something separates them.
    fn parse_name_after_at_signs(&mut self, at_signs: usize) -> Result<(Span, Identifier)> {
        let is_one_token = self.at([TokenKind::NamedParameter, TokenKind::SystemVariable]);
        let start = self.bump();
        let name = if is_one_token {
            Span::new(start.start + at_signs, start.end)
        } else if self.at_identifier() || matches!(self.kind(), TokenKind::Keyword(_)) {
            self.bump()
        } else {
            return Err(self.unexpected());
        };
        Ok((start, self.identifier_from(name)))
    }

    pub(crate) fn parse_named_parameter(&mut self) -> Result<Expr> {
        let (start, name) = self.parse_name_after_at_signs(1)?;
        let span = start.to(name.span);
        let parameter = Expr::NamedParameter { name, span };
        self.parameters.push(parameter.clone());
        Ok(parameter)
    }

    pub(crate) fn parse_system_variable(&mut self) -> Result<Expr> {
        let (start, first) = self.parse_name_after_at_signs(2)?;
        let path = self.continue_path_expression(first)?;
        let span = start.to(path.span);
        Ok(Expr::SystemVariable { path, span })
    }

    fn parse_case(&mut self) -> Result<Expr> {
        let start = self.expect(kw::CASE)?;

        let operand = self.parse_if(!self.at(kw::WHEN), |p| p.parse_expr(0).map(Box::new))?;
        let mut when_thens = Vec::new();
        while when_thens.is_empty() || self.at(kw::WHEN) {
            self.expect(kw::WHEN)?;
            let condition = self.parse_expr(0)?;
            self.expect(kw::THEN)?;
            when_thens.push((condition, self.parse_expr(0)?));
        }
        if !self.at([kw::ELSE, kw::END]) {
            return Err(self.expected([kw::ELSE, kw::END]));
        }
        let else_result = self.parse_after(kw::ELSE, |p| p.parse_expr(0).map(Box::new))?;
        Ok(Expr::Case {
            operand,
            when_thens,
            else_result,
            span: start.to(self.expect(kw::END)?),
        })
    }

    fn parse_cast(&mut self, is_safe: bool) -> Result<Expr> {
        let start = self.bump();
        self.expect(TokenKind::LParen)?;
        self.reject_unparenthesized_query(if is_safe {
            "The argument to SAFE_CAST"
        } else {
            "The argument to CAST"
        })?;
        let operand = self.parse_expr(0)?;
        self.finish_cast(start, operand, is_safe, &[")", "FORMAT"])
    }

    /// Parses a cast from its `AS`. `after_type` is what an error names if neither `)` nor
    /// `FORMAT` follows the type.
    pub(super) fn finish_cast(
        &mut self,
        start: Span,
        operand: Expr,
        is_safe: bool,
        after_type: &[&'static str],
    ) -> Result<Expr> {
        self.expect(kw::AS)?;
        let type_name = self.parse_type()?;
        let format = self.parse_at(kw::FORMAT, |p| {
            let start = p.bump();
            Ok(Box::new(FormatClause {
                format: p.parse_expr(0)?,
                time_zone: p.parse_optional_at_time_zone()?,
                span: start.to(p.prev_span()),
            }))
        })?;
        if format.is_none() && !self.at(TokenKind::RParen) {
            return Err(self.expected_one_of(after_type));
        }
        Ok(Expr::Cast {
            operand: Box::new(operand),
            type_name: Box::new(type_name),
            format,
            is_safe,
            span: start.to(self.expect(TokenKind::RParen)?),
        })
    }

    fn parse_optional_at_time_zone(&mut self) -> Result<Option<Expr>> {
        self.parse_after(kw::AT, |p| {
            p.expect_all(&[kw::TIME, kw::ZONE])?;
            p.parse_expr(0)
        })
    }

    fn parse_extract(&mut self) -> Result<Expr> {
        let start = self.bump();
        self.expect(TokenKind::LParen)?;
        let part = self.parse_expr(0)?;
        self.expect(kw::FROM)?;
        let source = self.parse_expr(0)?;
        let time_zone = self.parse_optional_at_time_zone()?;
        if time_zone.is_none() && !self.at(TokenKind::RParen) {
            return Err(self.expected_one_of(&[")", "AT"]));
        }
        Ok(Expr::Extract {
            part: Box::new(part),
            source: Box::new(source),
            time_zone: time_zone.map(Box::new),
            span: start.to(self.expect(TokenKind::RParen)?),
        })
    }

    fn parse_interval(&mut self) -> Result<Expr> {
        let start = self.bump();
        let value = self.parse_expr(0)?;
        let part = self.parse_identifier()?;
        let part_to = self.parse_after(kw::TO, Self::parse_identifier)?;
        Ok(Expr::IntervalExpr {
            span: start.to(part.span).to_end_of(&part_to),
            value: Box::new(value),
            part,
            part_to,
        })
    }
}

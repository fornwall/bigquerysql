use super::call::FUNCTION_NAME_KEYWORDS;
use super::literal::typed_literal_kind;
use super::{ExprEntry, UNARY_NOT_PRECEDENCE, UNARY_PRECEDENCE};
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::{id, kw};
use crate::lexer::token::TokenKind;
use crate::parser::Parser;
use crate::parser::expected::Expectation;
use crate::parser::list::list_span;
use crate::parser::path::path_of;
use crate::parser::select::aliased_select_column;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::parser) enum CastRule {
    General { is_safe: bool },
    RestrictedInt,
}

impl Parser<'_> {
    pub(super) fn parse_prefix(&mut self, entry: ExprEntry) -> Result<Expr> {
        let start = self.span();
        let atom = match self.kind() {
            TokenKind::Minus => return self.parse_unary(UnaryOp::Minus, start, UNARY_PRECEDENCE),
            TokenKind::Plus => return self.parse_unary(UnaryOp::Plus, start, UNARY_PRECEDENCE),
            TokenKind::Tilde => return self.parse_unary(UnaryOp::BitNot, start, UNARY_PRECEDENCE),
            TokenKind::Keyword(id::NOT) if self.at_any_not_special() => {
                return Err(self.unexpected());
            }
            TokenKind::Keyword(id::NOT) => {
                return self.parse_unary(UnaryOp::Not, start, UNARY_NOT_PRECEDENCE);
            }
            TokenKind::DoubleStar => self.parse_unpack_expression()?,
            _ => self.parse_atom_at_braced_field_start(entry == ExprEntry::BracedFieldStart)?,
        };
        self.parse_postfix(atom, entry == ExprEntry::DotStarAllowed)
    }

    fn parse_unary(&mut self, op: UnaryOp, start: Span, rbp: u8) -> Result<Expr> {
        self.bump();
        let operand = self.parse_expr(rbp)?;
        if !matches!(op, UnaryOp::Not) {
            self.reject_unparenthesized_not(&operand)?;
        }
        let span = start.to(operand.span());
        Ok(Expr::Unary {
            op,
            operand: Spine::new(operand),
            span,
        })
    }

    pub(in crate::parser) fn parse_unpack_expression(&mut self) -> Result<Expr> {
        let start = self.bump();
        let unpack = |operand: Expr| Expr::Unpack {
            span: start.to(operand.span()),
            operand: Box::new(operand),
        };
        if self.at_column_list_spec() {
            let spec = self.parse_column_list_spec()?;
            return Ok(unpack(spec));
        }
        if self.at_lparen() && self.column_list_spec_starts_at(1) {
            let open = self.bump();
            let spec = self.parse_column_list_spec()?;
            let close = self.expect_token(&TokenKind::RParen)?;
            return Ok(unpack(Expr::Parenthesized {
                inner: Box::new(spec),
                span: open.to(close),
            }));
        }
        let operand = self.parse_expr(UNARY_PRECEDENCE)?;
        Ok(unpack(operand))
    }

    pub(in crate::parser) fn at_column_list_spec(&self) -> bool {
        self.column_list_spec_starts_at(0)
    }

    fn column_list_spec_starts_at(&self, offset: usize) -> bool {
        self.peek_unreserved(offset, kw!("columns"))
            && self.peek_token(offset + 1, &TokenKind::LParen)
    }

    pub(in crate::parser) fn parse_column_list_spec(&mut self) -> Result<Expr> {
        let start = self.bump();
        let (expr, close) = self.parse_expr_in_parens()?;
        Ok(Expr::ColumnListSpec {
            expr: Box::new(expr),
            span: start.to(close),
        })
    }

    pub(super) fn parse_postfix(&mut self, mut expr: Expr, allow_dot_star: bool) -> Result<Expr> {
        loop {
            if self.at_dot_star() {
                if allow_dot_star {
                    break;
                }
                self.bump();
                return Err(self.unexpected());
            }
            match self.kind() {
                TokenKind::LBrace => {
                    expr = self.parse_braced_constructor_suffix(expr)?;
                }
                TokenKind::Dot => match self.peek_kind(1) {
                    Some(TokenKind::Identifier { .. }) => {
                        self.bump();
                        let name = self.parse_identifier()?;
                        expr = self.finish_dot_name(expr, name)?;
                    }
                    Some(TokenKind::Keyword(kw)) if FUNCTION_NAME_KEYWORDS.contains(kw) => {
                        self.bump();
                        let kw_span = self.bump();
                        let name = self.identifier_from(kw_span);
                        expr = self.finish_dot_name(expr, name)?;
                    }
                    Some(TokenKind::LParen) => {
                        self.bump();
                        self.bump();
                        let path = self.parse_path_expression()?;
                        let close = self.expect_end_of_extension_path()?;
                        if self.at_chained_call(&expr)? {
                            expr = self.finish_chained_call(path, expr)?;
                        } else {
                            let span = expr.span().to(close);
                            expr = Expr::DotGeneralizedField {
                                expr: Spine::new(expr),
                                path,
                                span,
                            };
                        }
                    }
                    _ => {
                        self.bump();
                        return Err(self.unexpected());
                    }
                },
                TokenKind::LParen => {
                    let doubled = matches!(expr, Expr::FunctionCall { .. });
                    return Err(self.error(
                        self.span(),
                        if doubled {
                            "Double function call parentheses"
                        } else {
                            "Function call cannot be applied to this expression. \
                             Function calls require a path, e.g. a.b.c()"
                        },
                    ));
                }
                TokenKind::DoubleColon | TokenKind::SafeDoubleColon => {
                    expr = self.parse_cast_operator(expr)?;
                }
                TokenKind::LBracket => {
                    let bracket_loc = self.bump();
                    let position = self.parse_expr(0)?;
                    let rbracket = self.expect_token(&TokenKind::RBracket)?;
                    let span = expr.span().to(rbracket);
                    expr = Expr::ArrayElement {
                        array: Spine::new(expr),
                        position: Box::new(position),
                        bracket_loc,
                        span,
                    };
                }
                _ => break,
            }
        }
        Ok(expr)
    }

    fn parse_cast_operator(&mut self, operand: Expr) -> Result<Expr> {
        let is_safe = self.at_token(&TokenKind::SafeDoubleColon);
        let operator = self.bump();
        let type_name = self.parse_type_accepting_collate(false)?;
        if is_safe
            && matches!(operand, Expr::PositionalParameter { span, .. } if span.end == operator.start)
        {
            return Err(self.error(operator, "?:: must be separated by whitespace or comments"));
        }
        Ok(Expr::CastOperator {
            span: operand.span().to(type_name.span),
            operand: Spine::new(operand),
            type_name: Box::new(type_name),
            is_safe,
        })
    }

    fn finish_dot_name(&mut self, base: Expr, name: Identifier) -> Result<Expr> {
        if self.at_chained_call(&base)? {
            return self.finish_chained_call(path_of(name), base);
        }
        let span = base.span().to(name.span);
        Ok(Expr::DotIdentifier {
            expr: Spine::new(base),
            name,
            span,
        })
    }

    fn at_chained_call(&self, base: &Expr) -> Result<bool> {
        if !self.at_lparen() {
            return Ok(false);
        }
        if matches!(base, Expr::IntLiteral { .. } | Expr::FloatLiteral { .. }) {
            return Err(self.unexpected());
        }
        Ok(true)
    }

    pub(in crate::parser) fn at_expression_start(&self, offset: usize) -> bool {
        matches!(
            self.peek_kind(offset),
            Some(
                TokenKind::Minus
                    | TokenKind::Plus
                    | TokenKind::Tilde
                    | TokenKind::IntLiteral
                    | TokenKind::FloatLiteral { .. }
                    | TokenKind::StringLiteral { .. }
                    | TokenKind::BytesLiteral { .. }
                    | TokenKind::Identifier { .. }
                    | TokenKind::LParen
                    | TokenKind::LBracket
                    | TokenKind::LBrace
            )
        ) || matches!(
            self.peek_kind(offset),
            Some(TokenKind::Keyword(
                id::NOT
                    | id::TRUE
                    | id::FALSE
                    | id::NULL
                    | id::CASE
                    | id::CAST
                    | id::EXTRACT
                    | id::INTERVAL
                    | id::ARRAY
                    | id::EXISTS
                    | id::STRUCT
                    | id::NEW
            ))
        ) || self.at_parameter(offset)
            || self.at_function_name_keyword(offset)
            || self.at_with_expression(offset)
            || self.peek_token(offset, &TokenKind::DoubleStar)
    }

    pub(in crate::parser) fn at_with_outside_expression(&self) -> bool {
        self.at_reserved(kw!("with")) && !self.at_with_expression(0)
    }

    fn at_with_expression(&self, offset: usize) -> bool {
        self.peek_reserved(offset, kw!("with"))
            && self.peek_token(offset + 1, &TokenKind::LParen)
            && self.peek_identifier(offset + 2)
            && self.peek_reserved(offset + 3, kw!("as"))
    }

    fn parse_with_expression(&mut self) -> Result<Expr> {
        let start = self.bump();
        self.bump();
        let mut select_list = Vec::new();
        loop {
            let name = self.parse_identifier()?;
            let as_kw = self.expect_reserved(kw!("as"))?;
            let value = self.parse_expr(0)?;
            select_list.push(aliased_select_column(value, as_kw, name));
            self.expect_token(&TokenKind::Comma)?;
            if !self.at_with_expression_variable() {
                break;
            }
        }
        let select_list_span = list_span(&select_list, SelectColumn::span);
        let expr = self.parse_expr(0)?;
        let rparen = self.expect_token(&TokenKind::RParen)?;
        Ok(Expr::WithExpression {
            select_list,
            select_list_span,
            expr: Box::new(expr),
            span: start.to(rparen),
        })
    }

    fn at_with_expression_variable(&self) -> bool {
        self.at_identifier() && self.peek_reserved(1, kw!("as"))
    }

    pub(in crate::parser) fn typed_literal_at_cursor(&self) -> Option<TypedLiteralKind> {
        if !matches!(self.kind(), TokenKind::Identifier { quoted: false, .. }) {
            return None;
        }
        if !matches!(self.peek_kind(1), Some(TokenKind::StringLiteral { .. })) {
            return None;
        }
        typed_literal_kind(self.text(self.span()))
    }

    pub(in crate::parser) fn parse_atom(&mut self) -> Result<Expr> {
        self.parse_atom_at_braced_field_start(false)
    }

    fn parse_atom_at_braced_field_start(&mut self, braced_field_start: bool) -> Result<Expr> {
        let start = self.span();
        if let Some(text) = self.take_int_literal() {
            return Ok(Expr::IntLiteral { text, span: start });
        }
        if let Some(text) = self.take_float_literal() {
            return Ok(Expr::FloatLiteral { text, span: start });
        }
        if let Some(kind) = self.typed_literal_at_cursor() {
            return self.parse_typed_literal(kind);
        }
        match self.kind() {
            TokenKind::StringLiteral { .. } => self.parse_string_literal(),
            TokenKind::BytesLiteral { .. } => self.parse_bytes_literal(),
            TokenKind::Keyword(id::TRUE) => {
                self.bump();
                Ok(Expr::BoolLiteral {
                    value: true,
                    span: start,
                })
            }
            TokenKind::Keyword(id::FALSE) => {
                self.bump();
                Ok(Expr::BoolLiteral {
                    value: false,
                    span: start,
                })
            }
            TokenKind::Keyword(id::NULL) => {
                self.bump();
                Ok(Expr::NullLiteral { span: start })
            }
            TokenKind::Keyword(id::CASE) => self.parse_case(),
            TokenKind::Keyword(id::CAST) => self.parse_cast(false),
            TokenKind::Keyword(id::EXTRACT) => self.parse_extract(),
            TokenKind::Keyword(id::INTERVAL) => self.parse_interval(),
            TokenKind::LBracket => self.parse_array_constructor(start, None),
            TokenKind::Keyword(id::ARRAY) => self.parse_array_expression(start),
            TokenKind::Keyword(id::EXISTS) => {
                self.parse_keyword_subquery(SubqueryModifier::Exists, start)
            }
            TokenKind::LBrace => Ok(Expr::BracedConstructor(self.parse_braced_constructor()?)),
            TokenKind::Identifier { quoted: false, .. }
                if self.at_unreserved(kw!("value"))
                    && self.value_opens_graph_subquery(braced_field_start) =>
            {
                self.parse_value_graph_subquery()
            }
            TokenKind::LParen => self.parse_parenthesized(start),
            TokenKind::Keyword(id::RANGE) if self.peek_token(1, &TokenKind::Lt) => {
                self.parse_range_literal()
            }
            TokenKind::Keyword(_) if self.at_keyword_named_call(0) => {
                self.parse_keyword_named_call()
            }
            TokenKind::Keyword(kw) if FUNCTION_NAME_KEYWORDS.contains(kw) => {
                self.bump();
                Err(self.expected_one_of(&[Expectation::Token("(")]))
            }
            TokenKind::Keyword(id::WITH) if self.at_with_expression(0) => {
                self.parse_with_expression()
            }
            TokenKind::Keyword(id::STRUCT) => self.parse_struct_keyword(start),
            TokenKind::Keyword(id::NEW) => self.parse_new_constructor(start),
            TokenKind::Identifier { quoted: false, .. }
                if self.at_unreserved(kw!("safe_cast"))
                    && self.peek_token(1, &TokenKind::LParen) =>
            {
                self.parse_cast(true)
            }
            TokenKind::Identifier { quoted: false, .. }
                if self.at_unreserved(kw!("replace_fields"))
                    && self.peek_token(1, &TokenKind::LParen) =>
            {
                self.parse_replace_fields()
            }
            TokenKind::Identifier { .. } => self.parse_path_or_call(),

            TokenKind::NamedParameter => self.parse_named_parameter(),
            TokenKind::AtSign if !self.at_hint() => self.parse_named_parameter(),
            TokenKind::PositionalParameter => {
                self.bump();
                let position = self.next_positional_parameter();
                Ok(Expr::PositionalParameter {
                    position,
                    span: start,
                })
            }
            TokenKind::SystemVariable | TokenKind::DoubleAt => self.parse_system_variable(),

            _ => Err(self.unexpected()),
        }
    }

    #[inline(never)]
    fn parse_array_expression(&mut self, start: Span) -> Result<Expr> {
        match self.peek_kind(1) {
            Some(TokenKind::LBracket) => {
                self.bump();
                self.parse_array_constructor(start, None)
            }
            Some(TokenKind::Lt) => self.parse_typed_array_constructor(start),
            Some(TokenKind::LBrace) => self.parse_array_graph_subquery(start),
            Some(TokenKind::LParen) => self.parse_keyword_subquery(SubqueryModifier::Array, start),
            _ => {
                self.bump();
                Err(self.expected_one_of(&[
                    Expectation::Token("("),
                    Expectation::Token("<"),
                    Expectation::Token("["),
                    Expectation::Token("{"),
                ]))
            }
        }
    }

    #[inline(never)]
    fn parse_typed_array_constructor(&mut self, start: Span) -> Result<Expr> {
        let ty = Box::new(self.parse_array_type()?);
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

    fn parse_name_after_at_sigil(
        &mut self,
        fused: &TokenKind,
        sigil_len: usize,
    ) -> Result<(Span, Identifier)> {
        let is_fused = self.at_token(fused);
        let start = self.bump();
        let name = if is_fused {
            self.identifier_from(Span::new(start.start + sigil_len, start.end))
        } else {
            self.parse_identifier_after_at_sigil()?
        };
        Ok((start, name))
    }

    pub(in crate::parser) fn parse_named_parameter(&mut self) -> Result<Expr> {
        let (start, name) = self.parse_name_after_at_sigil(&TokenKind::NamedParameter, 1)?;
        let span = start.to(name.span);
        Ok(Expr::NamedParameter { name, span })
    }

    pub(in crate::parser) fn parse_system_variable(&mut self) -> Result<Expr> {
        let (start, first) = self.parse_name_after_at_sigil(&TokenKind::SystemVariable, 2)?;
        let path = self.continue_path_expression(first)?;
        let span = start.to(path.span);
        Ok(Expr::SystemVariable { path, span })
    }

    fn parse_identifier_after_at_sigil(&mut self) -> Result<Identifier> {
        if matches!(self.kind(), TokenKind::Keyword(_)) {
            let span = self.bump();
            return Ok(self.identifier_from(span));
        }
        self.parse_identifier()
    }

    fn parse_case(&mut self) -> Result<Expr> {
        let start = self.expect_reserved(kw!("case"))?;

        let operand = if self.at_reserved(kw!("when")) {
            None
        } else {
            Some(Box::new(self.parse_expr(0)?))
        };

        let mut when_thens = Vec::new();
        loop {
            self.expect_reserved(kw!("when"))?;
            let cond = self.parse_expr(0)?;
            self.expect_reserved(kw!("then"))?;
            let result = self.parse_expr(0)?;
            when_thens.push((cond, result));
            if !self.at_reserved(kw!("when")) {
                break;
            }
        }

        let (else_result, end) = if self.eat_reserved(kw!("else")) {
            let value = Box::new(self.parse_expr(0)?);
            (Some(value), self.expect_reserved(kw!("end"))?)
        } else if self.at_reserved(kw!("end")) {
            (None, self.bump())
        } else {
            return Err(
                self.expected_one_of(&[Expectation::Keyword("else"), Expectation::Keyword("end")])
            );
        };
        Ok(Expr::Case {
            operand,
            when_thens,
            else_result,
            span: start.to(end),
        })
    }

    fn parse_cast(&mut self, is_safe: bool) -> Result<Expr> {
        let start = self.bump();
        self.expect_token(&TokenKind::LParen)?;
        if self.at_reserved(kw!("select")) {
            let name = if is_safe { "SAFE_CAST" } else { "CAST" };
            return Err(self.error_unprefixed(
                self.span(),
                format!(
                    "The argument to {name} is an expression, not a query; to use a query as an \
                     expression, the query must be wrapped with additional parentheses to make it \
                     a scalar subquery expression"
                ),
            ));
        }
        let operand = self.parse_expr(0)?;
        self.finish_cast(start, operand, CastRule::General { is_safe })
    }

    pub(in crate::parser) fn finish_cast(
        &mut self,
        start: Span,
        operand: Expr,
        rule: CastRule,
    ) -> Result<Expr> {
        self.expect_reserved(kw!("as"))?;
        let type_name = self.parse_type()?;
        let format = self
            .parse_at_unreserved(kw!("format"), Self::parse_format_clause)?
            .map(Box::new);
        let rparen = self.expect_rparen_or(
            format.is_some() || rule == CastRule::RestrictedInt,
            Expectation::Keyword("format"),
        )?;
        let is_safe = rule == CastRule::General { is_safe: true };
        let span = start.to(rparen);
        Ok(Expr::Cast {
            operand: Box::new(operand),
            type_name: Box::new(type_name),
            format,
            is_safe,
            span,
        })
    }

    fn parse_optional_at_time_zone(&mut self) -> Result<Option<Expr>> {
        if !self.eat_reserved(kw!("at")) {
            return Ok(None);
        }
        self.expect_unreserved(kw!("time"))?;
        self.expect_unreserved(kw!("zone"))?;
        Ok(Some(self.parse_expr(0)?))
    }

    fn expect_rparen_or(&mut self, required: bool, alternative: Expectation) -> Result<Span> {
        if required {
            return self.expect_token(&TokenKind::RParen);
        }
        if self.at_rparen() {
            return Ok(self.bump());
        }
        Err(self.expected_one_of(&[Expectation::Token(")"), alternative]))
    }

    fn parse_format_clause(&mut self) -> Result<FormatClause> {
        let start = self.bump();
        let format = self.parse_expr(0)?;
        let time_zone = self.parse_optional_at_time_zone()?;
        let end = time_zone.as_ref().map_or_else(|| format.span(), Expr::span);
        Ok(FormatClause {
            format,
            time_zone,
            span: start.to(end),
        })
    }

    fn parse_extract(&mut self) -> Result<Expr> {
        let start = self.bump();
        self.expect_token(&TokenKind::LParen)?;
        let part = self.parse_expr(0)?;
        self.expect_reserved(kw!("from"))?;
        let source = self.parse_expr(0)?;

        let time_zone = self.parse_optional_at_time_zone()?.map(Box::new);
        let rparen = self.expect_rparen_or(time_zone.is_some(), Expectation::Keyword("at"))?;
        let span = start.to(rparen);
        Ok(Expr::Extract {
            part: Box::new(part),
            source: Box::new(source),
            time_zone,
            span,
        })
    }

    fn parse_interval(&mut self) -> Result<Expr> {
        let start = self.bump();
        let value = self.parse_expr(0)?;
        let part = self.parse_identifier()?;
        let (part_to, end) = if self.eat_reserved(kw!("to")) {
            let to = self.parse_identifier()?;
            let end = to.span;
            (Some(to), end)
        } else {
            (None, part.span)
        };
        let span = start.to(end);
        Ok(Expr::IntervalExpr {
            value: Box::new(value),
            part,
            part_to,
            span,
        })
    }
}

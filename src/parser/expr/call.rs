use crate::ascii::EqIgnoreCase as _;
use crate::ast::*;
use crate::error::{Error, Result, Span};
use crate::lexer::keyword::{Keyword, kw};
use crate::lexer::token::TokenKind;
use crate::parser::Parser;
use crate::parser::group_by::GroupByAllSupport;
use crate::parser::list::ListCloser;
use crate::parser::path::path_of;

use super::{AWAITING_BETWEEN_AND, binding_power};

type CallArgs = (bool, Vec<Expr>, Option<Box<CallModifiers>>);

pub(super) const FUNCTION_NAME_KEYWORDS: &[Keyword] = &[
    kw::IF,
    kw::GROUPING,
    kw::LEFT,
    kw::RIGHT,
    kw::COLLATE,
    kw::RANGE,
];

const CURRENT_DATE_TIME_NAMES: &[&str] = &[
    "current_time",
    "current_date",
    "current_datetime",
    "current_timestamp",
];

impl Parser<'_> {
    pub(super) fn parse_path_or_call(&mut self) -> Result<Expr> {
        if self.at_bare_current_date_time() {
            return self.parse_bare_current_date_time();
        }
        let path = self.parse_path_expression_deferring_dot()?;
        if self.at(TokenKind::LParen) {
            self.finish_call(path, None)
        } else {
            Ok(Expr::Path(path))
        }
    }

    fn parse_bare_current_date_time(&mut self) -> Result<Expr> {
        let name = self.parse_identifier()?;
        let span = name.span;
        Ok(Expr::FunctionCall {
            name: path_of(name),
            chained_base: None,
            args: Vec::new(),
            distinct: false,
            modifiers: None,
            hint: None,
            span,
        })
    }

    fn at_name(&self, name: &str) -> bool {
        matches!(self.kind(), TokenKind::Identifier { quoted: false, .. })
            && self.text(self.span()).eq_ignore_case(name)
    }

    fn at_bare_current_date_time(&self) -> bool {
        !self.at_nth(1, TokenKind::LParen)
            && CURRENT_DATE_TIME_NAMES
                .iter()
                .any(|name| self.at_name(name))
    }

    pub(super) fn parse_keyword_named_call(&mut self) -> Result<Expr> {
        let span = self.bump();
        let path = self.path_from(span);
        self.finish_call(path, None)
    }

    pub(super) fn at_function_name_keyword(&self) -> bool {
        FUNCTION_NAME_KEYWORDS.iter().any(|&kw| self.at(kw))
    }

    pub(super) fn at_keyword_named_call(&self) -> bool {
        self.at_function_name_keyword() && self.at_nth(1, TokenKind::LParen)
    }

    pub(super) fn finish_call(&mut self, path: PathExpression, base: Option<Expr>) -> Result<Expr> {
        let start = base.as_ref().map_or(path.span, Expr::span_with_parentheses);
        let call_args = self.parse_call_args()?;
        self.finish_whole_call(start, path, base, call_args)
    }

    #[inline(never)]
    fn finish_whole_call(
        &mut self,
        start: Span,
        path: PathExpression,
        base: Option<Expr>,
        (distinct, args, modifiers): CallArgs,
    ) -> Result<Expr> {
        if self.eat(kw::WITHIN) {
            self.expect(TokenKind::LParen)?;
            return Err(Error::unsupported("`WITHIN` estimator function call"));
        }
        let hint = self.parse_optional_hint()?.map(Box::new);
        let end = self.prev_span();
        let call = Expr::FunctionCall {
            span: start.to(end),
            name: path,
            chained_base: base.map(Spine::new),
            args,
            distinct,
            modifiers,
            hint,
        };
        self.finish_analytic_call(call)
    }

    fn finish_analytic_call(&mut self, call: Expr) -> Result<Expr> {
        if !self.at(kw::OVER) {
            return Ok(call);
        }
        let window = self.parse_over_clause()?;
        Ok(Expr::AnalyticFunctionCall {
            span: call.span_with_parentheses().to(window.span),
            function: Box::new(call),
            window: Box::new(window),
        })
    }

    fn parse_call_args(&mut self) -> Result<CallArgs> {
        self.expect(TokenKind::LParen)?;

        let distinct = self.eat(kw::DISTINCT);

        let args = if self.at_call_modifier() {
            Vec::new()
        } else {
            let mut first = true;
            self.comma_separated_until_naming_closer(TokenKind::RParen, |p| {
                if std::mem::take(&mut first) && p.at(TokenKind::Star) {
                    return Ok(Expr::Star { span: p.bump() });
                }
                p.parse_call_argument()
            })?
        };
        let modifiers = self.parse_call_modifiers(!args.is_empty())?;
        self.expect(TokenKind::RParen)?;
        Ok((distinct, args, modifiers))
    }

    fn at_call_modifier(&self) -> bool {
        [
            kw::IGNORE,
            kw::RESPECT,
            kw::WHERE,
            kw::HAVING,
            kw::GROUP,
            kw::ORDER,
            kw::LIMIT,
        ]
        .iter()
        .any(|&kw| self.at(kw))
            || self.at_with_outside_expression()
    }

    #[inline(never)]
    fn parse_call_modifiers(&mut self, has_args: bool) -> Result<Option<Box<CallModifiers>>> {
        let mut m = CallModifiers::default();

        if self.at(kw::IGNORE) || self.at(kw::RESPECT) {
            let ignore = self.at(kw::IGNORE);
            self.bump();
            self.expect(kw::NULLS)?;
            m.null_handling = Some(if ignore {
                NullHandling::Ignore
            } else {
                NullHandling::Respect
            });
        }
        m.where_clause = self.parse_at_keyword(kw::WHERE, Self::parse_where_clause)?;
        m.having_modifier = self.parse_at_keyword(kw::HAVING, Self::parse_having_modifier)?;
        if self.at(kw::GROUP) {
            m.group_by = Some(self.parse_group_by_clause(GroupByAllSupport::Forbidden)?);
            m.having = self.parse_at_keyword(kw::HAVING, Self::parse_having_clause)?;
        }
        m.clamped_between = self.parse_if(
            has_args && self.at(kw::CLAMPED),
            Self::parse_clamped_between,
        )?;
        m.with_report = self.parse_at_keyword(kw::WITH, Self::parse_with_report)?;
        m.order_by = self.parse_at_keyword(kw::ORDER, Self::parse_order_by_clause)?;
        m.limit_offset = self.parse_at_keyword(kw::LIMIT, Self::parse_limit_offset)?;

        Ok((!m.is_empty()).then(|| Box::new(m)))
    }

    fn parse_having_modifier(&mut self) -> Result<HavingModifier> {
        let start = self.expect(kw::HAVING)?;
        let kind = if self.at(kw::MAX) {
            HavingModifierKind::Max
        } else if self.at(kw::MIN) {
            HavingModifierKind::Min
        } else {
            return Err(self.expected_one_of(&["MAX", "MIN"]));
        };
        self.bump();
        let expr = self.parse_expr(0)?;
        Ok(HavingModifier {
            kind,
            span: start.to(expr.span_with_parentheses()),
            expr,
        })
    }

    fn parse_clamped_between(&mut self) -> Result<ClampedBetweenModifier> {
        let start = self.expect(kw::CLAMPED)?;
        self.expect(kw::BETWEEN)?;
        let low = self.parse_expr(binding_power::COMPARISON)?;
        if !self.eat(kw::AND) {
            return Err(self.expected_one_of(AWAITING_BETWEEN_AND));
        }
        let high = self.parse_expr(0)?;
        Ok(ClampedBetweenModifier {
            span: start.to(high.span_with_parentheses()),
            low,
            high,
        })
    }

    fn parse_with_report(&mut self) -> Result<WithReportModifier> {
        let start = self.expect(kw::WITH)?;
        let report = self.expect(kw::REPORT)?;
        let options = self.parse_if(self.at(TokenKind::LParen), Self::parse_options_list)?;
        let span = start.to(report).to_end_of(&options);
        Ok(WithReportModifier { options, span })
    }

    fn parse_call_argument(&mut self) -> Result<Expr> {
        if self.at(kw::SELECT) {
            return Err(self.error_unprefixed(
                self.span(),
                "Each function argument is an expression, not a query; to use a query as an \
                 expression, the query must be wrapped with additional parentheses to make it a \
                 scalar subquery expression",
            ));
        }
        if self.at_named_argument() {
            return self.parse_named_argument();
        }
        if let Some(arg) = self.parse_keyword_path_argument()? {
            return Ok(arg);
        }
        let expr = self.parse_argument_value()?;
        self.finish_argument_alias(expr)
    }

    fn finish_argument_alias(&mut self, expr: Expr) -> Result<Expr> {
        if matches!(expr, Expr::Lambda { .. }) {
            return Ok(expr);
        }
        let Some(alias) = self.parse_optional_alias_with_required_as()? else {
            return Ok(expr);
        };
        Ok(Expr::ExpressionWithAlias {
            span: expr.span_with_parentheses().to(alias.span),
            expr: Box::new(expr),
            alias,
        })
    }

    pub(in crate::parser) fn at_named_argument(&self) -> bool {
        self.at_identifier() && self.at_nth(1, TokenKind::FatArrow)
    }

    pub(in crate::parser) fn parse_named_argument(&mut self) -> Result<Expr> {
        let name = self.parse_identifier()?;
        self.expect(TokenKind::FatArrow)?;
        let value = if self.at_column_list_spec() {
            self.parse_column_list_spec()?
        } else if self.at_input_table_argument() {
            self.parse_input_table_argument()
        } else if let Some(arg) = self.parse_keyword_path_argument()? {
            arg
        } else {
            self.parse_argument_value()?
        };
        let span = name.span.to(value.span_with_parentheses());
        Ok(Expr::NamedArgument {
            name,
            value: Box::new(value),
            span,
        })
    }

    fn parse_argument_value(&mut self) -> Result<Expr> {
        if self.at(TokenKind::LParen) && self.at_nth(1, TokenKind::RParen) {
            return self.parse_empty_lambda();
        }
        let expr = self.parse_expr(0)?;
        self.finish_argument_value(expr)
    }

    fn parse_empty_lambda(&mut self) -> Result<Expr> {
        let open = self.bump();
        let close = self.bump();
        self.finish_lambda(Expr::StructConstructorWithParens {
            fields: Vec::new(),
            span: open.to(close),
        })
    }

    fn finish_argument_value(&mut self, expr: Expr) -> Result<Expr> {
        if self.at(TokenKind::Arrow) {
            if !matches!(
                expr.unparenthesized(),
                Expr::Path { .. } | Expr::StructConstructorWithParens { .. }
            ) {
                return Err(self.error(
                    expr.span_with_parentheses(),
                    "Expecting lambda argument list",
                ));
            }
            return self.finish_lambda(expr);
        }
        Ok(expr)
    }

    fn finish_lambda(&mut self, params: Expr) -> Result<Expr> {
        if !self.eat(TokenKind::Arrow) {
            return Err(self.expected_one_of(&["->"]));
        }
        let body = self.parse_expr(0)?;
        Ok(Expr::Lambda {
            span: params
                .span_with_parentheses()
                .to(body.span_with_parentheses()),
            params: Box::new(params),
            body: Box::new(body),
        })
    }

    fn parse_keyword_path_argument(&mut self) -> Result<Option<Expr>> {
        let make: fn(PathExpression, Span) -> Expr = if self.at_keyword_path_arg(kw::MODEL) {
            |path, span| Expr::ModelArg { path, span }
        } else if self.at_keyword_path_arg(kw::SEQUENCE) {
            |path, span| Expr::SequenceArg { path, span }
        } else if self.at_keyword_path_arg(kw::FUNCTION) {
            |path, span| Expr::FunctionRefArg { path, span }
        } else {
            return Ok(None);
        };
        let start = self.bump();
        let path = self.parse_path_expression()?;
        let span = start.to(path.span);
        Ok(Some(make(path, span)))
    }

    pub(in crate::parser) fn at_keyword_path_arg(&self, kw: Keyword) -> bool {
        self.at_keyword_path(kw) && !self.at_nth(1, kw::CLAMPED)
    }

    pub(super) fn parse_replace_fields(&mut self) -> Result<Expr> {
        let start = self.bump();
        self.expect(TokenKind::LParen)?;
        let expr = self.parse_expr(0)?;
        self.expect(TokenKind::Comma)?;
        let args = self.comma_separated(|p| {
            let value = p.parse_expr(0)?;
            p.expect(kw::AS)?;
            let path = p.parse_replace_fields_target()?;
            Ok(ReplaceFieldsArg {
                span: value
                    .span_with_parentheses()
                    .to(path.span_with_parentheses()),
                expr: value,
                path,
            })
        })?;
        let close = self.expect_list_close(ListCloser::Paren)?;
        Ok(Expr::ReplaceFields {
            span: start.to(close),
            expr: Box::new(expr),
            args,
        })
    }
}

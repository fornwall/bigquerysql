use crate::ascii::EqIgnoreCase as _;
use crate::ast::*;
use crate::error::Span;
use crate::lexer::keyword::{Keyword, kw};
use crate::lexer::token::TokenKind;
use crate::parser::Parser;

use super::binding_power;

type CallArgs = (bool, Vec<Expr>, Option<Box<CallModifiers>>);

pub(super) const FUNCTION_NAME_KEYWORDS: &[Keyword] = &[
    kw::IF,
    kw::GROUPING,
    kw::LEFT,
    kw::RIGHT,
    kw::COLLATE,
    kw::RANGE,
];

impl Parser<'_> {
    pub(super) fn parse_path_or_call(&mut self) -> Expr {
        const CALLED_WITHOUT_PARENS: &[&str] = &[
            "current_time",
            "current_date",
            "current_datetime",
            "current_timestamp",
        ];
        let is_unquoted = matches!(self.kind(), TokenKind::Identifier { quoted: false, .. });
        if is_unquoted && !self.at_nth(1, TokenKind::LParen) {
            let word = self.text(self.span());
            if CALLED_WITHOUT_PARENS
                .iter()
                .any(|name| word.eq_ignore_case(name))
            {
                let span = self.bump();
                return Expr::FunctionCall {
                    name: self.path_from(span),
                    chained_base: None,
                    args: Vec::new(),
                    distinct: false,
                    modifiers: None,
                    hint: None,
                    span,
                };
            }
        }
        let path = self.parse_path_expression_deferring_dot();
        if self.at(TokenKind::LParen) {
            self.finish_call(path, None)
        } else {
            Expr::Path(path)
        }
    }

    pub(super) fn finish_call(&mut self, path: PathExpression, base: Option<Expr>) -> Expr {
        let start = base.as_ref().map_or(path.span, Expr::span_with_parentheses);
        let call_args = self.parse_call_args();
        self.finish_whole_call(start, path, base, call_args)
    }

    #[inline(never)]
    fn finish_whole_call(
        &mut self,
        start: Span,
        path: PathExpression,
        base: Option<Expr>,
        (distinct, args, modifiers): CallArgs,
    ) -> Expr {
        let hint = self.parse_optional_hint().map(Box::new);
        let is_estimator = hint.is_none() && self.at(kw::WITHIN);
        let call = Expr::FunctionCall {
            name: path,
            chained_base: base.map(Spine::new),
            args,
            distinct,
            modifiers,
            hint,
            span: start.to(self.prev_span()),
        };
        if is_estimator {
            return Expr::EstimatorFunctionCall {
                function: Spine::new(call),
                bounds: self.parse_within_clause(),
                span: start.to(self.prev_span()),
            };
        }
        if !self.at(kw::OVER) {
            return call;
        }
        let window = self.parse_over_clause();
        Expr::AnalyticFunctionCall {
            span: start.to(window.span),
            function: Spine::new(call),
            window: Box::new(window),
        }
    }

    /// Parses `WITHIN ()`, `WITHIN (bound)` or `WITHIN (RANGE [FROM bound] [TO bound])`, and
    /// returns the expressions in the bounds.
    fn parse_within_clause(&mut self) -> Vec<Expr> {
        self.expect(kw::WITHIN);
        let mut bounds = Vec::new();
        self.parenthesized(|p| {
            if p.at_pair(kw::RANGE, [kw::FROM, kw::TO]) {
                p.bump();
                for keyword in [kw::FROM, kw::TO] {
                    if p.eat(keyword) {
                        p.parse_within_bound(true, &mut bounds);
                    }
                }
            } else if !p.at(TokenKind::RParen) {
                p.parse_within_bound(false, &mut bounds);
            }
        });
        bounds
    }

    /// Parses `UNBOUNDED direction` or `expression [PERIOD] [direction]`. The direction is
    /// optional after `PERIOD` only outside `RANGE`.
    fn parse_within_bound(&mut self, in_range: bool, bounds: &mut Vec<Expr>) {
        const DIRECTION: [Keyword; 2] = [kw::FOLLOWING, kw::PRECEDING];
        let needs_direction = if self.eat(kw::UNBOUNDED) {
            true
        } else {
            bounds.push(self.parse_expr(0));
            self.eat(kw::PERIOD) && in_range
        };
        if needs_direction {
            self.expect(DIRECTION);
        } else {
            self.eat(DIRECTION);
        }
    }

    fn parse_call_args(&mut self) -> CallArgs {
        self.expect(TokenKind::LParen);

        let distinct = self.eat(kw::DISTINCT);

        let args = if self.at_call_modifier() {
            Vec::new()
        } else {
            let mut first = true;
            self.comma_separated_until_naming_closer(TokenKind::RParen, |p| {
                if std::mem::take(&mut first) && p.at(TokenKind::Star) {
                    return Expr::Star { span: p.bump() };
                }
                p.parse_call_argument()
            })
        };
        let modifiers = self.parse_call_modifiers(!args.is_empty());
        self.expect(TokenKind::RParen);
        (distinct, args, modifiers)
    }

    fn at_call_modifier(&self) -> bool {
        self.at([
            kw::IGNORE,
            kw::RESPECT,
            kw::WHERE,
            kw::HAVING,
            kw::GROUP,
            kw::ORDER,
            kw::LIMIT,
        ]) || self.at_with_outside_expression()
    }

    #[inline(never)]
    fn parse_call_modifiers(&mut self, has_args: bool) -> Option<Box<CallModifiers>> {
        let mut m = CallModifiers {
            null_handling: self.eat_choice(&[
                (kw::IGNORE, NullHandling::Ignore),
                (kw::RESPECT, NullHandling::Respect),
            ]),
            ..CallModifiers::default()
        };
        if m.null_handling.is_some() {
            self.expect(kw::NULLS);
        }
        m.where_clause = self.at(kw::WHERE).then(|| self.parse_where_clause());
        m.having_modifier = self.at(kw::HAVING).then(|| self.parse_having_modifier());
        if self.at(kw::GROUP) {
            m.group_by = Some(self.parse_group_by_clause());
            m.having = self.at(kw::HAVING).then(|| self.parse_having_clause());
        }
        m.clamped_between =
            (has_args && self.at(kw::CLAMPED)).then(|| self.parse_clamped_between());
        m.with_report = self.at(kw::WITH).then(|| self.parse_with_report());
        m.order_by = self.at(kw::ORDER).then(|| self.parse_order_by_clause());
        m.limit_offset = self.at(kw::LIMIT).then(|| self.parse_limit_offset());

        (!m.is_empty()).then(|| Box::new(m))
    }

    fn parse_having_modifier(&mut self) -> HavingModifier {
        let start = self.expect(kw::HAVING);
        HavingModifier {
            kind: self.expect_choice(&[
                (kw::MAX, HavingModifierKind::Max),
                (kw::MIN, HavingModifierKind::Min),
            ]),
            expr: self.parse_expr(0),
            span: start.to(self.prev_span()),
        }
    }

    fn parse_clamped_between(&mut self) -> ClampedBetweenModifier {
        let start = self.expect(kw::CLAMPED);
        self.expect(kw::BETWEEN);
        let low = self.parse_expr(binding_power::COMPARISON);
        if !self.eat(kw::AND) {
            self.fail_unexpected();
        }
        ClampedBetweenModifier {
            low,
            high: self.parse_expr(0),
            span: start.to(self.prev_span()),
        }
    }

    fn parse_with_report(&mut self) -> WithReportModifier {
        let start = self.expect(kw::WITH);
        self.expect(kw::REPORT);
        WithReportModifier {
            options: self
                .at(TokenKind::LParen)
                .then(|| self.parse_options_list()),
            span: start.to(self.prev_span()),
        }
    }

    fn parse_call_argument(&mut self) -> Expr {
        self.reject_unparenthesized_query("Each function argument");
        if self.at_named_argument() {
            return self.parse_named_argument();
        }
        let expr = self.parse_argument_value(&[kw::MODEL, kw::SEQUENCE, kw::FUNCTION]);
        if matches!(
            expr,
            Expr::Lambda { .. }
                | Expr::ModelArg { .. }
                | Expr::SequenceArg { .. }
                | Expr::FunctionRefArg { .. }
        ) {
            return expr;
        }
        let Some(alias) = self.parse_optional_alias_with_required_as() else {
            return expr;
        };
        Expr::ExpressionWithAlias {
            span: expr.span_with_parentheses().to(alias.span),
            expr: Box::new(expr),
            alias,
        }
    }

    /// Whether a named argument starts here, as the reserved word `PROTO` does in every argument.
    pub(crate) fn at_named_argument(&self) -> bool {
        self.at(kw::PROTO) || self.at_identifier() && self.at_nth(1, TokenKind::FatArrow)
    }

    /// Parses `name =>`.
    pub(crate) fn parse_argument_name(&mut self) -> Identifier {
        let name = match self.eat_span(kw::PROTO) {
            Some(span) => Identifier {
                name: self.text(span).into(),
                span,
            },
            None => self.parse_identifier(),
        };
        self.expect(TokenKind::FatArrow);
        name
    }

    pub(crate) fn parse_named_argument(&mut self) -> Expr {
        let name = self.parse_argument_name();
        let value = if self.at_column_list_spec() {
            self.parse_column_list_spec()
        } else if let Some(span) = self.eat_pair(kw::INPUT, kw::TABLE) {
            Expr::InputTableArgument { span }
        } else {
            self.parse_argument_value(&[kw::MODEL, kw::SEQUENCE, kw::FUNCTION])
        };
        let span = name.span.to(value.span_with_parentheses());
        Expr::NamedArgument {
            name,
            value: Box::new(value),
            span,
        }
    }

    /// Parses `keyword path` for one of `keywords`, a lambda or another expression.
    pub(crate) fn parse_argument_value(&mut self, keywords: &[Keyword]) -> Expr {
        if let Some(&keyword) = keywords.iter().find(|&&kw| self.at_keyword_path_arg(kw)) {
            let start = self.bump();
            let path = self.parse_path_expression();
            let span = start.to(path.span);
            return match keyword {
                kw::MODEL => Expr::ModelArg { path, span },
                kw::SEQUENCE => Expr::SequenceArg { path, span },
                _ => Expr::FunctionRefArg { path, span },
            };
        }
        let expr = match self.eat_pair(TokenKind::LParen, TokenKind::RParen) {
            Some(span) => {
                if !self.at(TokenKind::Arrow) {
                    self.fail_expected(TokenKind::Arrow);
                }
                Expr::StructConstructorWithParens {
                    fields: Vec::new(),
                    span,
                }
            }
            None => self.parse_expr(0),
        };
        if !self.at(TokenKind::Arrow) {
            return expr;
        }
        if !matches!(
            expr.unparenthesized(),
            Expr::Path { .. } | Expr::StructConstructorWithParens { .. }
        ) {
            self.fail(
                expr.span_with_parentheses(),
                "Expecting lambda argument list",
            );
        }
        self.bump();
        let body = self.parse_expr(0);
        Expr::Lambda {
            span: expr
                .span_with_parentheses()
                .to(body.span_with_parentheses()),
            params: Box::new(expr),
            body: Box::new(body),
        }
    }

    pub(crate) fn at_keyword_path_arg(&self, kw: Keyword) -> bool {
        self.at_keyword_path(kw) && !self.at_nth(1, kw::CLAMPED)
    }

    pub(super) fn parse_replace_fields(&mut self) -> Expr {
        let start = self.bump();
        self.expect(TokenKind::LParen);
        let mut operands = vec![self.parse_expr(0)];
        self.expect(TokenKind::Comma);
        self.comma_separated(|p| {
            operands.push(p.parse_expr(0));
            p.expect(kw::AS);
            operands.push(p.parse_replace_fields_target());
        });
        let close = self.expect_list_close(TokenKind::RParen);
        Expr::ReplaceFields {
            operands,
            span: start.to(close),
        }
    }
}

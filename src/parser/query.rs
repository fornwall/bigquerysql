use super::Parser;
use super::expected::Expectation;
use super::expr::IntLiteralContext;
use super::list::list_span;
use super::lookahead::ParenLookback;
use crate::ast::*;
use crate::error::{Error, Result, Span};
use crate::lexer::keyword::{KeywordId, kw};
use crate::lexer::token::TokenKind;

/// Whether GoogleSQL's parser overrides the lexer's lookback after the tokens of a
/// `WITH DEPTH` modifier, as it does at the end of a `WITH RECURSIVE` entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DepthLookback {
    EndOfWithRecursive,
    Plain,
}

/// The end of a `WITH DEPTH` modifier after which GoogleSQL's parser no longer overrode
/// the lexer's lookback, so that a `TABLE` behind `(` there may be a plain word rather than
/// open a query; `forces_plain_table` reads it as [`ParenLookback::ForcesPlain`] does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct DepthModifierWithoutOverride {
    at: usize,
    forces_plain_table: bool,
}

/// Which `ORDER BY` item syntax applies: graph queries also accept `ASCENDING` and
/// `DESCENDING`, and index keys take `OPTIONS`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OrderingItemKind {
    Plain,
    WithOptions,
    Graph,
}

/// A query as its caller stores it, inline or boxed, so that a parenthesized query the
/// parser already boxed is handed over without boxing it again.
pub(super) trait ParsedQuery {
    fn built(query: Query) -> Self;
    fn unwrapped(query: Box<Query>) -> Self;
}

impl ParsedQuery for Query {
    fn built(query: Query) -> Self {
        query
    }

    fn unwrapped(query: Box<Query>) -> Self {
        *query
    }
}

impl ParsedQuery for Box<Query> {
    fn built(query: Query) -> Self {
        Box::new(query)
    }

    fn unwrapped(query: Box<Query>) -> Self {
        query
    }
}

impl Parser<'_> {
    pub(super) fn parse_query_statement(&mut self) -> Result<QueryStatement> {
        let start = self.span();
        let query = self.parse_query()?;
        Ok(QueryStatement {
            query,
            span: start.to(self.prev_span()),
        })
    }

    pub(super) fn parse_query<Q: ParsedQuery>(&mut self) -> Result<Q> {
        self.recurse(Self::parse_query_at)
    }

    pub(super) fn parse_query_after_as(&mut self) -> Result<Query> {
        if self.at_keyword(kw!("graph")) {
            return self.parse_gql_query();
        }
        self.parse_query()
    }

    pub(super) fn parse_parenthesized_query(&mut self) -> Result<(Box<Query>, Span)> {
        self.expect_token(&TokenKind::LParen)?;
        let query = self.parse_query()?;
        let rparen = self.expect_token(&TokenKind::RParen)?;
        Ok((query, rparen))
    }

    fn parse_query_at<Q: ParsedQuery>(&mut self) -> Result<Q> {
        let with_clause = if self.at_keyword(kw!("with")) {
            let clause = self.parse_with_clause_before_query()?;
            if let Some(parens) = self.plain_table_after_depth_modifier() {
                return Err(self.unexpected_table_after_parens(parens));
            }
            Some(clause)
        } else {
            None
        };
        self.parse_query_after_with(with_clause)
    }

    fn parse_query_after_with<Q: ParsedQuery>(
        &mut self,
        with_clause: Option<WithClause>,
    ) -> Result<Q> {
        if with_clause.is_some() && self.at_pipe_operator() {
            return Err(self.error(
                self.span(),
                "A pipe operator cannot follow the WITH clause before the main query; \
                 The main query usually starts with SELECT or FROM here",
            ));
        }

        if self.at_keyword(kw!("from")) {
            return self.parse_from_query(with_clause);
        }

        let body = self.parse_query_body()?;
        self.parse_query_tail(with_clause, body)
    }

    fn parse_query_tail<Q: ParsedQuery>(
        &mut self,
        with_clause: Option<WithClause>,
        body: QueryBody,
    ) -> Result<Q> {
        let order_by = self.parse_at_keyword(kw!("order"), Self::parse_order_by_clause)?;

        let limit_offset = self.parse_at_keyword(kw!("limit"), Self::parse_limit_offset)?;

        self.reject_lock_mode_clause()?;

        let unwrap_parenthesized = with_clause.is_none()
            && order_by.is_none()
            && limit_offset.is_none()
            && !self.at_pipe_operator();
        let body = match body {
            QueryBody::Primary(QueryPrimary::Parenthesized(p)) if unwrap_parenthesized => {
                return Ok(Q::unwrapped(p.query));
            }
            QueryBody::Primary(QueryPrimary::Table(t)) if with_clause.is_none() => {
                QueryBody::Table(t)
            }
            body => body,
        };

        let pipe_operators = self.parse_pipe_operators()?;

        let span = body
            .span()
            .to_end_of(&with_clause)
            .to_end_of(&order_by)
            .to_end_of(&limit_offset)
            .to_opt(pipe_operators.last().map(|op| op.span));
        Ok(Q::built(Query {
            with_clause: with_clause.map(Box::new),
            body,
            order_by: order_by.map(Box::new),
            limit_offset: limit_offset.map(Box::new),
            pipe_operators,
            is_pivot_input: false,
            span,
        }))
    }

    fn parse_from_query<Q: ParsedQuery>(&mut self, with_clause: Option<WithClause>) -> Result<Q> {
        let from_clause = self.parse_from_clause()?;
        let from_span = from_clause.span;

        if let Some(error) = self.bad_keyword_after_from_query() {
            return Err(error);
        }

        self.reject_lock_mode_clause()?;

        let body = QueryBody::From(FromQuery {
            from_clause,
            span: from_span,
        });
        let pipe_operators = self.parse_pipe_operators()?;
        let span = from_span
            .to_end_of(&with_clause)
            .to_opt(pipe_operators.last().map(|op| op.span));
        Ok(Q::built(Query {
            with_clause: with_clause.map(Box::new),
            body,
            order_by: None,
            limit_offset: None,
            pipe_operators,
            is_pivot_input: false,
            span,
        }))
    }

    fn bad_keyword_after_from_query(&self) -> Option<Error> {
        const KEYWORDS: &[(KeywordId, &str, &str, bool)] = &[
            (kw!("where"), "WHERE", "WHERE", false),
            (kw!("select"), "SELECT", "SELECT", false),
            (kw!("group"), "GROUP BY", "AGGREGATE", false),
            (kw!("order"), "ORDER BY", "ORDER BY", true),
            (kw!("union"), "UNION", "UNION", true),
            (kw!("intersect"), "INTERSECT", "INTERSECT", true),
            (kw!("limit"), "LIMIT", "LIMIT", true),
        ];
        const EXCEPT: (KeywordId, &str, &str, bool) = (kw!("except"), "EXCEPT", "EXCEPT", true);

        let &(_, name, operator, allows_parens) = KEYWORDS
            .iter()
            .find(|&&(kw, ..)| self.at_keyword(kw))
            .or_else(|| self.at_token(&TokenKind::ExceptInSetOp).then_some(&EXCEPT))?;
        let tail = if allows_parens {
            " or parentheses around the FROM query"
        } else {
            ""
        };
        Some(self.error(
            self.span(),
            format!(
                "{name} not supported after FROM query; \
                 Consider using pipe operator `|> {operator}`{tail}"
            ),
        ))
    }

    fn reject_lock_mode_clause(&self) -> Result<()> {
        if !self.lock_mode_for_at(0) {
            return Ok(());
        }
        Err(self.error_unprefixed(self.span(), "FOR UPDATE is not supported"))
    }

    pub(super) fn parse_with_clause(&mut self) -> Result<WithClause> {
        let start = self.expect_keyword(kw!("with"))?;
        let recursive = self.eat_keyword(kw!("recursive"));
        let mut entries = vec![self.parse_with_clause_entry()?];
        while self.at_comma() && self.peek_identifier(1) {
            self.bump();
            entries.push(self.parse_with_clause_entry()?);
        }
        let span = start.to(list_span(&entries, WithClauseEntry::span));
        Ok(WithClause {
            recursive,
            entries,
            span,
        })
    }

    fn parse_with_clause_entry(&mut self) -> Result<WithClauseEntry> {
        let heads_with_function = self.at_identifier()
            && !(self.at_keyword(kw!("timestamp")) || self.at_keyword(kw!("version")));
        if !heads_with_function || self.peek_keyword(1, kw!("as")) {
            return self.parse_aliased_query().map(WithClauseEntry::Query);
        }
        let name = self.parse_identifier()?;
        self.expect_token(&TokenKind::LParen)?;
        self.expect_token(&TokenKind::RParen)?;
        self.expect_keyword(kw!("as"))?;
        self.expect_keyword(kw!("group"))?;
        let rows = self.expect_keyword(kw!("rows"))?;
        Ok(WithClauseEntry::GroupRows(AliasedGroupRows {
            span: name.span.to(rows),
            name,
        }))
    }

    fn parse_with_clause_before_query(&mut self) -> Result<WithClause> {
        let with_clause = self.parse_with_clause()?;
        if self.at_comma() {
            self.bump();
            if self.at_keyword(kw!("select")) || self.at_keyword(kw!("from")) {
                return Err(self.error(
                    self.span(),
                    "Trailing comma after the WITH clause before the main query is not allowed",
                ));
            }
            return Err(self.expected_kw("select"));
        }
        Ok(with_clause)
    }

    pub(super) fn parse_aliased_query(&mut self) -> Result<AliasedQuery> {
        let name = self.parse_identifier()?;
        self.expect_keyword(kw!("as"))?;
        self.reject_plain_table_behind_parens(ParenLookback::Lookahead)?;
        let lparen = self.expect_token(&TokenKind::LParen)?;
        let mut query: Box<Query> = self.parse_query()?;
        let rparen = self.expect_token(&TokenKind::RParen)?;
        self.override_lookback_behind_cursor();
        query.span = lparen.to(rparen);

        let modifiers = self
            .parse_if(self.at_with_outside_expression(), |p| {
                p.parse_recursion_depth_modifier(DepthLookback::EndOfWithRecursive)
            })?
            .map(|recursion_depth| AliasedQueryModifiers {
                span: recursion_depth.span,
                recursion_depth,
            });

        Ok(AliasedQuery {
            span: name.span.to(query.span).to_end_of(&modifiers),
            name,
            query,
            modifiers: modifiers.map(Box::new),
        })
    }

    pub(super) fn parse_recursion_depth_modifier(
        &mut self,
        lookback: DepthLookback,
    ) -> Result<RecursionDepthModifier> {
        let mut overriding = lookback == DepthLookback::EndOfWithRecursive;
        let pass_on_override = |p: &mut Self, overriding: bool| {
            if overriding {
                p.override_lookback_behind_cursor();
            }
        };
        let start = self.bump();
        let depth = self.expect_keyword(kw!("depth"))?;
        pass_on_override(self, overriding);
        let alias = self.parse_optional_alias_with_required_as()?;
        if alias.is_some() {
            pass_on_override(self, overriding);
        }

        let after = alias.as_ref().map_or(depth, |a| a.span).end;
        let unwritten = IntOrUnbounded {
            value: None,
            span: Span::new(after, after),
        };

        let ends_in_written_bound = |bound: &IntOrUnbounded| {
            matches!(
                bound.value,
                Some(Expr::NamedParameter { .. } | Expr::SystemVariable { .. })
            )
        };
        let (lower_bound, upper_bound, forces_plain_table) = if self.eat_keyword(kw!("between")) {
            pass_on_override(self, overriding);
            let lower = self.parse_depth_bound(&mut overriding)?;
            pass_on_override(self, overriding);
            self.expect_keyword(kw!("and"))?;
            pass_on_override(self, overriding);
            let upper = self.parse_depth_bound(&mut overriding)?;
            pass_on_override(self, overriding);
            let forces = ends_in_written_bound(&upper);
            (lower, upper, forces)
        } else if self.eat_keyword(kw!("max")) {
            pass_on_override(self, overriding);
            let upper = self.parse_depth_bound(&mut overriding)?;
            pass_on_override(self, overriding);
            let forces = ends_in_written_bound(&upper);
            (unwritten, upper, forces)
        } else {
            (unwritten.clone(), unwritten, true)
        };

        if !overriding {
            self.depth_modifier_without_override = Some(DepthModifierWithoutOverride {
                at: self.mark(),
                forces_plain_table,
            });
        }

        Ok(RecursionDepthModifier {
            span: start.to(upper_bound.span),
            alias,
            lower_bound,
            upper_bound,
        })
    }

    pub(super) fn plain_table_after_depth_modifier(&self) -> Option<usize> {
        let modifier = self
            .depth_modifier_without_override
            .filter(|d| d.at == self.mark())?;
        let parens = self.leading_lparens_at(0);
        if !self.peek_keyword(parens, kw!("table")) {
            return None;
        }
        let retagged = match parens {
            0 => false,
            1 if modifier.forces_plain_table => false,
            _ => self.at_table_clause_open(parens),
        };
        (!retagged).then_some(parens)
    }

    fn parse_depth_bound(&mut self, overriding: &mut bool) -> Result<IntOrUnbounded> {
        if !*overriding {
            return self.parse_possibly_unbounded_int();
        }
        let name_at = match self.kind() {
            TokenKind::NamedParameter | TokenKind::SystemVariable => Some(self.mark()),
            TokenKind::AtSign | TokenKind::DoubleAt => Some(self.mark() + 1),
            _ => None,
        };
        if let Some(at) = name_at {
            self.override_lookback(at);
        }
        let bound = self.parse_possibly_unbounded_int()?;
        *overriding = name_at.is_none_or(|at| self.mark() == at + 1);
        Ok(bound)
    }

    fn parse_possibly_unbounded_int(&mut self) -> Result<IntOrUnbounded> {
        if self.at_keyword(kw!("unbounded")) {
            return Ok(IntOrUnbounded {
                value: None,
                span: self.bump(),
            });
        }
        let value = self.parse_int_literal_or_parameter(IntLiteralContext::Plain)?;
        Ok(IntOrUnbounded {
            span: value.span(),
            value: Some(value),
        })
    }

    pub(super) fn parse_limit_offset(&mut self) -> Result<LimitOffset> {
        let start = self.expect_keyword(kw!("limit"))?;
        let limit = if self.at_keyword(kw!("all")) {
            let all = LimitAll { span: self.bump() };
            Limit {
                expr: None,
                all: Some(all),
                span: start.to(all.span),
            }
        } else {
            let expr = self.parse_expr(0)?;
            Limit {
                span: start.to(expr.span()),
                expr: Some(expr),
                all: None,
            }
        };

        let offset = self.parse_after_keyword(kw!("offset"), |p| p.parse_expr(0))?;

        let span = start.to(limit.span).to_opt(offset.as_ref().map(Expr::span));
        Ok(LimitOffset {
            limit,
            offset,
            span,
        })
    }

    pub(super) fn parse_order_by_clause(&mut self) -> Result<OrderBy> {
        self.parse_order_by_clause_of(false, OrderingItemKind::Plain)
    }

    pub(super) fn parse_order_by_clause_of(
        &mut self,
        trailing_comma: bool,
        kind: OrderingItemKind,
    ) -> Result<OrderBy> {
        let start = self.expect_keyword(kw!("order"))?;
        let hint = self.parse_optional_hint_before_by()?;
        self.expect_keyword(kw!("by"))?;
        let (items, comma) = if trailing_comma {
            self.comma_separated_with_trailing_comma(
                |p| p.parse_ordering_expression(kind),
                Self::at_expression_start,
            )?
        } else {
            (
                self.comma_separated(|p| p.parse_ordering_expression(kind))?,
                None,
            )
        };
        Ok(OrderBy {
            hint,
            span: start.to(list_span(&items, |i| i.span)).to_opt(comma),
            items,
        })
    }

    pub(super) fn parse_ordering_expression(
        &mut self,
        kind: OrderingItemKind,
    ) -> Result<OrderingExpression> {
        let expr = self.parse_expr(0)?;
        let expr_span = expr.span();
        let mut end = expr_span;

        let collate = self.parse_collate_clause()?;
        if let Some(collate) = &collate {
            end = collate.span;
        }

        let graph = matches!(kind, OrderingItemKind::Graph);
        let direction = if self.at_keyword(kw!("asc"))
            || (graph && self.at_keyword(kw!("ascending")))
        {
            end = self.bump();
            OrderingDirection::Asc
        } else if self.at_keyword(kw!("desc")) || (graph && self.at_keyword(kw!("descending"))) {
            end = self.bump();
            OrderingDirection::Desc
        } else {
            OrderingDirection::Unspecified
        };

        let null_order = self.parse_at_keyword(kw!("nulls"), Self::parse_null_order)?;
        end = end.to_end_of(&null_order);

        let options = match kind {
            OrderingItemKind::WithOptions => self.parse_optional_options_list()?,
            _ => None,
        };
        end = end.to_end_of(&options);

        Ok(OrderingExpression {
            expr,
            collate,
            direction,
            null_order,
            options,
            span: expr_span.to(end),
        })
    }

    pub(super) fn parse_null_order(&mut self) -> Result<NullOrder> {
        let start = self.expect_keyword(kw!("nulls"))?;
        let (nulls_first, end) = if self.at_keyword(kw!("first")) {
            (true, self.bump())
        } else if self.at_keyword(kw!("last")) {
            (false, self.bump())
        } else {
            return Err(self
                .expected_one_of(&[Expectation::Keyword("first"), Expectation::Keyword("last")]));
        };
        Ok(NullOrder {
            nulls_first,
            span: start.to(end),
        })
    }
}

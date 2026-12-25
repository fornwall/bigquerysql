use super::Parser;
use super::lookahead::ParenLookback;
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::{Keyword, kw};
use crate::lexer::token::TokenKind;

/// Whether GoogleSQL's parser overrides the lexer's lookback after the tokens of a
/// `WITH DEPTH` modifier, as it does at the end of a `WITH RECURSIVE` entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DepthLookback {
    EndOfWithRecursive,
    Plain,
}

/// The end of a `WITH DEPTH` modifier after which GoogleSQL's parser no longer overrode
/// the lexer's lookback, and how the lexer then reads a `TABLE` there, which may be a plain
/// word rather than open a query.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct DepthModifierWithoutOverride {
    at: usize,
    paren_lookback: ParenLookback,
}

/// Which `ORDER BY` item syntax applies: graph queries also accept `ASCENDING` and
/// `DESCENDING`, and index keys take `OPTIONS`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OrderingItemKind {
    Plain,
    WithOptions,
    Graph,
}

impl Parser<'_> {
    pub(super) fn parse_query(&mut self) -> Result<Box<Query>> {
        self.parse_unboxed_query().map(Box::new)
    }

    pub(super) fn parse_unboxed_query(&mut self) -> Result<Query> {
        self.recurse(Self::parse_query_without_recursion_check)
    }

    pub(super) fn parse_query_after_as(&mut self) -> Result<Query> {
        if self.at(kw::GRAPH) {
            return self.parse_gql_query();
        }
        self.parse_unboxed_query()
    }

    /// Parses a query in parentheses, and returns the span of the `)`.
    pub(super) fn parse_parenthesized_query(&mut self) -> Result<(Box<Query>, Span)> {
        self.expect(TokenKind::LParen)?;
        let query = self.parse_query()?;
        Ok((query, self.expect(TokenKind::RParen)?))
    }

    fn parse_query_without_recursion_check(&mut self) -> Result<Query> {
        let with_clause = self.parse_if(
            self.at_with_outside_expression(),
            Self::parse_with_clause_before_query,
        )?;
        let mut body = if self.at(kw::FROM) {
            let from_clause = self.parse_from_clause()?;
            self.reject_clause_after_from_query()?;
            QueryBody::From(FromQuery {
                span: from_clause.span,
                from_clause,
            })
        } else {
            self.parse_query_body()?
        };
        let order_by = self.parse_at(kw::ORDER, Self::parse_order_by_clause)?;
        let limit_offset = self.parse_at(kw::LIMIT, Self::parse_limit_offset)?;
        if self.lock_mode_for_at(0) {
            return Err(self.error_unprefixed(self.span(), "FOR UPDATE is not supported"));
        }
        if with_clause.is_none() {
            let is_whole_query =
                order_by.is_none() && limit_offset.is_none() && !self.at(TokenKind::PipeOperator);
            body = match body {
                QueryBody::Primary(QueryPrimary::Parenthesized(inner)) if is_whole_query => {
                    return Ok(*inner.query);
                }
                QueryBody::Primary(QueryPrimary::Table { table, .. }) => QueryBody::Table(table),
                body => body,
            };
        }
        let pipe_operators = self.parse_pipe_operators()?;
        let span = body
            .span()
            .to_end_of(&with_clause)
            .to_end_of(&order_by)
            .to_end_of(&limit_offset)
            .to_opt(pipe_operators.last().map(|operator| operator.span));
        Ok(Query {
            with_clause: with_clause.map(Box::new),
            body,
            order_by: order_by.map(Box::new),
            limit_offset: limit_offset.map(Box::new),
            pipe_operators,
            is_pivot_input: false,
            span,
        })
    }

    /// Fails if a clause follows a `FROM` query that only a pipe operator can apply.
    fn reject_clause_after_from_query(&self) -> Result<()> {
        // The keyword, the clause and pipe operator it starts, and whether parentheses around
        // the query would also make it valid.
        const CLAUSES: &[(Keyword, &str, &str, bool)] = &[
            (kw::WHERE, "WHERE", "WHERE", false),
            (kw::SELECT, "SELECT", "SELECT", false),
            (kw::GROUP, "GROUP BY", "AGGREGATE", false),
            (kw::ORDER, "ORDER BY", "ORDER BY", true),
            (kw::UNION, "UNION", "UNION", true),
            (kw::INTERSECT, "INTERSECT", "INTERSECT", true),
            (kw::EXCEPT, "EXCEPT", "EXCEPT", true),
            (kw::LIMIT, "LIMIT", "LIMIT", true),
        ];
        let clause = CLAUSES.iter().find(|clause| self.at(clause.0));
        let Some(&(_, name, operator, allows_parens)) = clause else {
            return Ok(());
        };
        if self.at(kw::EXCEPT) && !self.except_operator_at(0) {
            return Ok(());
        }
        let or_parens = if allows_parens {
            " or parentheses around the FROM query"
        } else {
            ""
        };
        Err(self.error(
            self.span(),
            format!(
                "{name} not supported after FROM query; \
                 Consider using pipe operator `|> {operator}`{or_parens}"
            ),
        ))
    }

    pub(super) fn parse_with_clause(&mut self) -> Result<WithClause> {
        let start = self.expect(kw::WITH)?;
        let recursive = self.eat(kw::RECURSIVE);
        let mut entries = vec![self.parse_with_clause_entry()?];
        while self.at(TokenKind::Comma) && self.identifier_at(1) {
            self.bump();
            entries.push(self.parse_with_clause_entry()?);
        }
        Ok(WithClause {
            recursive,
            entries,
            span: start.to(self.prev_span()),
        })
    }

    fn parse_with_clause_entry(&mut self) -> Result<WithClauseEntry> {
        let is_group_rows = self.at_identifier()
            && !self.at([kw::TIMESTAMP, kw::VERSION])
            && !self.at_nth(1, kw::AS);
        if !is_group_rows {
            return self.parse_aliased_query().map(WithClauseEntry::Query);
        }
        let name = self.parse_identifier()?;
        self.expect(TokenKind::LParen)?;
        self.expect(TokenKind::RParen)?;
        self.expect_all(&[kw::AS, kw::GROUP, kw::ROWS])?;
        Ok(WithClauseEntry::GroupRows(AliasedGroupRows {
            span: name.span.to(self.prev_span()),
            name,
        }))
    }

    fn parse_with_clause_before_query(&mut self) -> Result<WithClause> {
        let with_clause = self.parse_with_clause()?;
        if self.eat(TokenKind::Comma) {
            if self.at([kw::SELECT, kw::FROM]) {
                return Err(self.error(
                    self.span(),
                    "Trailing comma after the WITH clause before the main query is not allowed",
                ));
            }
            return Err(self.expected(kw::SELECT));
        }
        if let Some(parens) = self.plain_table_after_depth_modifier() {
            return Err(self.unexpected_table_after_parens(parens));
        }
        if self.at(TokenKind::PipeOperator) {
            return Err(self.error(
                self.span(),
                "A pipe operator cannot follow the WITH clause before the main query; \
                 The main query usually starts with SELECT or FROM here",
            ));
        }
        Ok(with_clause)
    }

    pub(super) fn parse_aliased_query(&mut self) -> Result<AliasedQuery> {
        let name = self.parse_identifier()?;
        self.expect(kw::AS)?;
        self.reject_plain_table_behind_parens(ParenLookback::Lookahead)?;
        let lparen = self.span();
        let (mut query, rparen) = self.parse_parenthesized_query()?;
        self.override_lookback_behind_cursor();
        query.span = lparen.to(rparen);
        let modifiers = self.parse_if(self.at_with_outside_expression(), |p| {
            let recursion_depth =
                p.parse_recursion_depth_modifier(DepthLookback::EndOfWithRecursive)?;
            Ok(Box::new(AliasedQueryModifiers {
                span: recursion_depth.span,
                recursion_depth,
            }))
        })?;
        Ok(AliasedQuery {
            span: name
                .span
                .to(query.span)
                .to_opt(modifiers.as_ref().map(|modifiers| modifiers.span)),
            name,
            query,
            modifiers,
        })
    }

    pub(super) fn parse_recursion_depth_modifier(
        &mut self,
        lookback: DepthLookback,
    ) -> Result<RecursionDepthModifier> {
        let mut overriding = lookback == DepthLookback::EndOfWithRecursive;
        let override_if = |p: &mut Self, overriding: bool| {
            if overriding {
                p.override_lookback_behind_cursor();
            }
        };
        let start = self.bump();
        self.expect(kw::DEPTH)?;
        override_if(self, overriding);
        let alias = self.parse_optional_alias_with_required_as()?;
        if alias.is_some() {
            override_if(self, overriding);
        }
        let unspecified = IntOrUnbounded {
            value: None,
            span: self.empty_span_after_prev(),
        };
        let mut lower_bound = unspecified.clone();
        let mut upper_bound = unspecified;
        let mut paren_lookback = ParenLookback::ForcesPlain;
        let has_lower = self.at(kw::BETWEEN);
        if self.eat([kw::BETWEEN, kw::MAX]) {
            override_if(self, overriding);
            if has_lower {
                lower_bound = self.parse_depth_bound(&mut overriding)?;
                override_if(self, overriding);
                self.expect(kw::AND)?;
                override_if(self, overriding);
            }
            upper_bound = self.parse_depth_bound(&mut overriding)?;
            override_if(self, overriding);
            let ends_with_name = matches!(
                upper_bound.value,
                Some(Expr::NamedParameter { .. } | Expr::SystemVariable { .. })
            );
            if !ends_with_name {
                paren_lookback = ParenLookback::Lookahead;
            }
        }
        if !overriding {
            self.depth_modifier_without_override = Some(DepthModifierWithoutOverride {
                at: self.mark(),
                paren_lookback,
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
        if self.at(kw::TABLE) {
            return Some(0);
        }
        self.plain_table_behind_parens(modifier.paren_lookback)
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
        if self.at(kw::UNBOUNDED) {
            return Ok(IntOrUnbounded {
                value: None,
                span: self.bump(),
            });
        }
        let value = self.parse_int_literal_or_parameter()?;
        Ok(IntOrUnbounded {
            span: value.span_with_parentheses(),
            value: Some(value),
        })
    }

    pub(super) fn parse_limit_offset(&mut self) -> Result<LimitOffset> {
        let start = self.expect(kw::LIMIT)?;
        let all = self.eat_span(kw::ALL).map(|span| LimitAll { span });
        let expr = self.parse_if(all.is_none(), |p| p.parse_expr(0))?;
        Ok(LimitOffset {
            limit: Limit {
                expr,
                all,
                span: start.to(self.prev_span()),
            },
            offset: self.parse_after(kw::OFFSET, |p| p.parse_expr(0))?,
            span: start.to(self.prev_span()),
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
        let start = self.expect(kw::ORDER)?;
        let hint = self.parse_optional_hint_before_by()?;
        self.expect(kw::BY)?;
        let items = if trailing_comma {
            let (items, _) = self.comma_separated_with_trailing_comma(
                |p| p.parse_ordering_expression(kind),
                Self::at_expression_start,
            )?;
            items
        } else {
            self.comma_separated(|p| p.parse_ordering_expression(kind))?
        };
        Ok(OrderBy {
            hint,
            items,
            span: start.to(self.prev_span()),
        })
    }

    pub(super) fn parse_ordering_expression(
        &mut self,
        kind: OrderingItemKind,
    ) -> Result<OrderingExpression> {
        let in_graph = kind == OrderingItemKind::Graph;
        let expr = self.parse_expr(0)?;
        let start = expr.span_with_parentheses();
        Ok(OrderingExpression {
            expr,
            collate: self.parse_collate_clause()?,
            direction: if self.eat(kw::ASC) || (in_graph && self.eat(kw::ASCENDING)) {
                OrderingDirection::Asc
            } else if self.eat(kw::DESC) || (in_graph && self.eat(kw::DESCENDING)) {
                OrderingDirection::Desc
            } else {
                OrderingDirection::Unspecified
            },
            null_order: self.parse_at(kw::NULLS, Self::parse_null_order)?,
            options: match kind {
                OrderingItemKind::WithOptions => self.parse_optional_options_list()?,
                OrderingItemKind::Plain | OrderingItemKind::Graph => None,
            },
            span: start.to(self.prev_span()),
        })
    }

    pub(super) fn parse_null_order(&mut self) -> Result<NullOrder> {
        let start = self.expect(kw::NULLS)?;
        Ok(NullOrder {
            nulls_first: self.expect_choice(&[(kw::FIRST, true), (kw::LAST, false)])?,
            span: start.to(self.prev_span()),
        })
    }
}

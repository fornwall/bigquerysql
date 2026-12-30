use super::Parser;
use crate::ast::{Hint, Join, JoinCondition, JoinHint, JoinType, Location, Spine, TableExpr};
use crate::error::{Error, Span};
use crate::lexer::keyword::kw;

struct JoinOp {
    join_type: JoinType,
    natural: bool,
    join_hint: Option<JoinHint>,
    hint: Option<Hint>,
    op_loc: Span,
}

impl JoinOp {
    fn is_qualified(&self) -> bool {
        !self.natural && !matches!(self.join_type, JoinType::Cross | JoinType::Comma)
    }

    fn needs_condition(&self) -> bool {
        !self.natural && self.join_type != JoinType::Cross
    }

    fn build(
        self,
        start: usize,
        left: TableExpr,
        right: TableExpr,
        condition: Option<JoinCondition>,
    ) -> Join {
        Join {
            join_type: self.join_type,
            natural: self.natural,
            join_hint: self.join_hint,
            left: Spine::new(left),
            hint: self.hint,
            span: Span::new(start, end_of_join(&right, condition.as_ref())),
            right,
            op_loc: Location { span: self.op_loc },
            condition,
        }
    }
}

fn end_of_join(right: &TableExpr, condition: Option<&JoinCondition>) -> usize {
    condition
        .map_or_else(|| right.span(), JoinCondition::span)
        .end
}

/// A join without its left operand, which is what stands before it.
struct ChainedJoin {
    op: JoinOp,
    right: TableExpr,
    conditions: Vec<JoinCondition>,
}

pub(super) struct JoinChain {
    first: TableExpr,
    rest: Vec<ChainedJoin>,
    span: Span,
    /// How many joins still need a condition.
    unmatched: usize,
    contains_comma: bool,
    rewrite_needed: bool,
    /// The error of a condition too many, which counts only once a join has several conditions.
    deferred: Option<Error>,
}

impl JoinChain {
    pub(super) fn new(first: TableExpr) -> Self {
        JoinChain {
            span: first.span(),
            first,
            rest: Vec::new(),
            unmatched: 0,
            contains_comma: false,
            rewrite_needed: false,
            deferred: None,
        }
    }

    pub(super) fn is_single_table(&self) -> bool {
        self.rest.is_empty()
    }

    fn fold_left_deep(self) -> TableExpr {
        let start = self.span.start;
        self.rest.into_iter().fold(self.first, |left, mut join| {
            let condition = join.conditions.pop();
            TableExpr::Join(Box::new(join.op.build(start, left, join.right, condition)))
        })
    }
}

impl Parser<'_> {
    pub(super) fn at_join_start(&self) -> bool {
        self.join_starts_at(0)
    }

    pub(super) fn join_starts_at(&self, offset: usize) -> bool {
        self.at_nth(
            offset,
            [
                kw::JOIN,
                kw::CROSS,
                kw::RIGHT,
                kw::NATURAL,
                kw::HASH,
                kw::LOOKUP,
            ],
        ) || (self.at_nth(offset, [kw::INNER, kw::LEFT, kw::FULL])
            && !self.set_op_keyword_at(self.past_optional_outer(offset)))
    }

    pub(super) fn parse_join_rest(&mut self, chain: &mut JoinChain) {
        let type_start = if self.at(kw::NATURAL) {
            self.peek_span(1)
        } else {
            self.span()
        };
        let op = self.parse_join_operator();
        let right = self.parse_table_primary();
        let mut conditions = Vec::new();
        while let Some(condition) = self.parse_join_condition() {
            conditions.push(condition);
        }
        if chain.contains_comma {
            self.reject_after_comma(op.join_type, type_start, &conditions);
        }

        let unmatched = chain.unmatched + usize::from(op.needs_condition());
        let surplus = conditions.get(unmatched).map(|condition| {
            let message = format_args!(
                "The number of join conditions is {} but the number of joins that require a join \
                 condition is only {unmatched}. {}",
                conditions.len(),
                unexpected(condition)
            );
            self.error(condition.span(), message)
        });
        chain.deferred = chain.deferred.take().or(surplus);
        if conditions.len() >= 2 {
            chain.rewrite_needed = true;
            self.raise_deferred(chain.deferred.take());
        }
        chain.unmatched = unmatched.saturating_sub(conditions.len());
        chain.span = chain
            .span
            .to(right.span())
            .to_opt(conditions.last().map(JoinCondition::span));
        chain.rest.push(ChainedJoin {
            op,
            right,
            conditions,
        });
    }

    fn parse_join_operator(&mut self) -> JoinOp {
        let op_start = self.span();
        let natural = self.eat(kw::NATURAL);
        let takes_outer = self.at([kw::LEFT, kw::RIGHT, kw::FULL]);
        let join_type = self.eat_choice(&[
            (kw::CROSS, JoinType::Cross),
            (kw::INNER, JoinType::Inner),
            (kw::LEFT, JoinType::Left),
            (kw::RIGHT, JoinType::Right),
            (kw::FULL, JoinType::Full),
        ]);
        if takes_outer {
            self.eat(kw::OUTER);
        }
        let join_hint =
            self.eat_choice(&[(kw::HASH, JoinHint::Hash), (kw::LOOKUP, JoinHint::Lookup)]);
        let op_loc = op_start.to(self.expect(kw::JOIN));
        JoinOp {
            join_type: join_type.unwrap_or(JoinType::Default),
            natural,
            join_hint,
            hint: self.parse_optional_hint(),
            op_loc,
        }
    }

    fn reject_after_comma(
        &mut self,
        join_type: JoinType,
        type_start: Span,
        conditions: &[JoinCondition],
    ) {
        if matches!(join_type, JoinType::Right | JoinType::Full) {
            self.fail(
                type_start,
                format_args!(
                    "{} JOIN must be parenthesized when following a comma join.  \
                     Also, if the preceding comma join is a correlated CROSS JOIN \
                     that unnests an array, then CROSS JOIN syntax must be used in \
                     place of the comma join",
                    join_type.sql_name()
                ),
            );
        }
        if let [_, second, ..] = conditions {
            self.fail(second.span(), unexpected(second));
        }
    }

    fn parse_join_condition(&mut self) -> Option<JoinCondition> {
        if let Some(start) = self.eat_span(kw::ON) {
            let expr = self.parse_expr(0);
            return Some(JoinCondition::On {
                span: start.to(expr.span_with_parentheses()),
                expr,
            });
        }
        if let Some(start) = self.eat_span(kw::USING) {
            let (columns, parens) = self.comma_list_in_parens(Self::parse_identifier);
            return Some(JoinCondition::Using {
                columns,
                span: start.to(parens),
            });
        }
        None
    }

    pub(super) fn push_comma_join(&mut self, chain: &mut JoinChain, comma: Span, right: TableExpr) {
        if chain.rewrite_needed {
            self.fail(
                chain.span,
                "Comma join is not allowed after consecutive ON/USING clauses",
            );
        }
        chain.span = chain.span.to(right.span());
        chain.rest.push(ChainedJoin {
            op: JoinOp {
                join_type: JoinType::Comma,
                natural: false,
                join_hint: None,
                hint: None,
                op_loc: comma,
            },
            right,
            conditions: Vec::new(),
        });
        chain.unmatched = 0;
        chain.contains_comma = true;
        chain.deferred = None;
    }

    /// Parses the join after a `|>`.
    pub(super) fn parse_pipe_join(&mut self) -> Join {
        let pipe = self.prev_span();
        let first_token = self.span();
        let op = self.parse_join_operator();
        let right = self.parse_table_primary();
        let condition = self.parse_join_condition();
        let end = end_of_join(&right, condition.as_ref());
        let start = if op.natural {
            first_token.start
        } else {
            pipe.end
        };
        let lhs = TableExpr::PipeJoinLhsPlaceholder {
            span: Span::new(first_token.start, end),
        };
        op.build(start, lhs, right, condition)
    }

    pub(super) fn finish_join_chain(&mut self, chain: JoinChain) -> TableExpr {
        if self.failure.is_some() {
            chain.first
        } else if chain.rewrite_needed {
            self.match_conditions(chain)
        } else {
            chain.fold_left_deep()
        }
    }

    /// Gives each condition to the nearest join before it that has none.
    fn match_conditions(&mut self, chain: JoinChain) -> TableExpr {
        let start = chain.span.start;
        let mut joined = chain.first;
        let mut open = Vec::new();
        // Both start again where every join has its condition.
        let mut join_count = 0;
        let mut condition_count = 0;
        for ChainedJoin {
            op,
            right,
            conditions,
        } in chain.rest
        {
            let mut conditions = conditions.into_iter();
            let mut depth = 0;
            if op.is_qualified() {
                join_count += 1;
                open.push((joined, op));
                joined = right;
            } else {
                joined =
                    TableExpr::Join(Box::new(op.build(start, joined, right, conditions.next())));
            }
            for condition in conditions {
                condition_count += 1;
                if condition_count == join_count {
                    join_count = 0;
                    condition_count = 0;
                }
                let (left, op) = open.pop().expect("a surplus condition is refused");
                depth += 1;
                self.require_nesting_room(depth);
                joined = TableExpr::Join(Box::new(op.build(start, left, joined, Some(condition))));
            }
        }
        if let Some((_, op)) = open.first() {
            let message = format_args!(
                "The number of join conditions is {condition_count} but the number of joins that \
                 require a join condition is {join_count}. {} JOIN must have an ON or USING clause",
                op.join_type.sql_name()
            );
            self.fail(op.op_loc, message);
        }
        joined
    }
}

fn unexpected(clause: &JoinCondition) -> &'static str {
    match clause {
        JoinCondition::On { .. } => "Unexpected keyword ON",
        JoinCondition::Using { .. } => "Unexpected keyword USING",
    }
}

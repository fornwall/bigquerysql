use super::Parser;
use crate::ast::{Hint, Join, JoinCondition, JoinHint, JoinType, Spine, TableExpr};
use crate::error::{Result, Span};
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
        end: usize,
    ) -> TableExpr {
        TableExpr::Join(Box::new(
            self.build_node(start, left, right, condition, end),
        ))
    }

    fn build_with_next(
        self,
        start: usize,
        left: TableExpr,
        items: &mut std::iter::Peekable<std::vec::IntoIter<JoinItem>>,
    ) -> TableExpr {
        let Some(JoinItem::Operand(right)) = items.next() else {
            unreachable!("an operator is followed by its operand")
        };
        let condition = match items.next_if(|item| matches!(item, JoinItem::Condition(_))) {
            Some(JoinItem::Condition(c)) => Some(c),
            _ => None,
        };
        let end = condition
            .as_ref()
            .map_or_else(|| right.span().end, |c| c.span().end);
        self.build(start, left, right, condition, end)
    }

    fn build_node(
        self,
        start: usize,
        left: TableExpr,
        right: TableExpr,
        condition: Option<JoinCondition>,
        end: usize,
    ) -> Join {
        Join {
            join_type: self.join_type,
            natural: self.natural,
            join_hint: self.join_hint,
            left: Spine::new(left),
            hint: self.hint,
            right,
            op_loc: self.op_loc,
            condition,
            span: Span::new(start, end),
        }
    }
}

enum JoinItem {
    Operand(TableExpr),
    Op(JoinOp),
    Condition(JoinCondition),
}

struct DeferredError {
    at: Span,
    message: String,
}

pub(super) struct JoinChain {
    items: Vec<JoinItem>,
    span: Span,
    unmatched: i64,
    contains_comma: bool,
    rewrite_needed: bool,
    deferred: Option<DeferredError>,
}

impl JoinChain {
    pub(super) fn new(first: TableExpr) -> Self {
        let span = first.span();
        JoinChain {
            items: vec![JoinItem::Operand(first)],
            span,
            unmatched: 0,
            contains_comma: false,
            rewrite_needed: false,
            deferred: None,
        }
    }

    fn fold_left_deep(self) -> TableExpr {
        let start = self.span.start;
        let mut items = self.items.into_iter().peekable();
        let Some(JoinItem::Operand(mut left)) = items.next() else {
            unreachable!("a chain always opens on an operand")
        };
        while let Some(item) = items.next() {
            let JoinItem::Op(op) = item else {
                unreachable!("an operand is followed by an operator")
            };
            left = op.build_with_next(start, left, &mut items);
        }
        left
    }
}

enum Frame {
    Expr(TableExpr, usize),
    Op(JoinOp),
}

impl Parser<'_> {
    pub(super) fn at_join_start(&self) -> bool {
        self.join_starts_at(0)
    }

    pub(super) fn join_starts_at(&self, offset: usize) -> bool {
        if [
            kw!("join"),
            kw!("cross"),
            kw!("right"),
            kw!("natural"),
            kw!("hash"),
            kw!("lookup"),
        ]
        .iter()
        .any(|&kw| self.peek_reserved(offset, kw))
        {
            return true;
        }
        if [kw!("inner"), kw!("left"), kw!("full")]
            .iter()
            .any(|&kw| self.peek_reserved(offset, kw))
        {
            return !self.set_op_keyword_at(self.past_optional_outer(offset));
        }
        false
    }

    pub(super) fn parse_join_rest(&mut self, chain: &mut JoinChain) -> Result<()> {
        let type_start = if self.at_reserved(kw!("natural")) {
            self.peek_span(1)
        } else {
            self.span()
        };
        let op = self.parse_join_operator()?;
        let join_type = op.join_type;
        let right = self.parse_table_primary()?;
        let clauses = self.parse_join_condition_list()?;
        self.reject_right_or_full_after_comma(chain, join_type, type_start)?;
        self.push_qualified_join(chain, op, right, clauses)
    }

    fn parse_join_operator(&mut self) -> Result<JoinOp> {
        let op_start = self.span();
        let natural = self.eat_reserved(kw!("natural"));
        let join_type = self.parse_join_type_base();

        let join_hint = if self.eat_reserved(kw!("hash")) {
            Some(JoinHint::Hash)
        } else if self.eat_reserved(kw!("lookup")) {
            Some(JoinHint::Lookup)
        } else {
            None
        };
        let join_kw = self.expect_reserved(kw!("join"))?;
        let op_loc = op_start.to(join_kw);

        let hint = self.parse_optional_hint()?;
        Ok(JoinOp {
            join_type,
            natural,
            join_hint,
            hint,
            op_loc,
        })
    }

    fn reject_right_or_full_after_comma(
        &self,
        chain: &JoinChain,
        join_type: JoinType,
        type_start: Span,
    ) -> Result<()> {
        if !matches!(join_type, JoinType::Right | JoinType::Full) || !chain.contains_comma {
            return Ok(());
        }
        Err(self.error(
            type_start,
            format!(
                "{} JOIN must be parenthesized when following a comma join.  \
                 Also, if the preceding comma join is a correlated CROSS JOIN \
                 that unnests an array, then CROSS JOIN syntax must be used in \
                 place of the comma join",
                if matches!(join_type, JoinType::Full) {
                    "FULL"
                } else {
                    "RIGHT"
                }
            ),
        ))
    }

    fn parse_join_type_base(&mut self) -> JoinType {
        if self.eat_reserved(kw!("cross")) {
            JoinType::Cross
        } else if self.eat_reserved(kw!("inner")) {
            JoinType::Inner
        } else if self.eat_reserved(kw!("left")) {
            self.eat_reserved(kw!("outer"));
            JoinType::Left
        } else if self.eat_reserved(kw!("right")) {
            self.eat_reserved(kw!("outer"));
            JoinType::Right
        } else if self.eat_reserved(kw!("full")) {
            self.eat_reserved(kw!("outer"));
            JoinType::Full
        } else {
            JoinType::Default
        }
    }

    fn parse_join_condition_list(&mut self) -> Result<Vec<JoinCondition>> {
        let mut clauses = Vec::new();
        while let Some(next) = self.parse_one_join_condition()? {
            clauses.push(next);
        }
        Ok(clauses)
    }

    fn parse_one_join_condition(&mut self) -> Result<Option<JoinCondition>> {
        if let Some(start) = self.eat_reserved_span(kw!("on")) {
            let expr = self.parse_expr(0)?;
            return Ok(Some(JoinCondition::On {
                span: start.to(expr.span()),
                expr,
            }));
        }
        if let Some(start) = self.eat_reserved_span(kw!("using")) {
            let (columns, parens) = self.comma_list_in_parens(Self::parse_identifier)?;
            return Ok(Some(JoinCondition::Using {
                columns,
                span: start.to(parens),
            }));
        }
        Ok(None)
    }

    pub(super) fn push_comma_join(
        &self,
        chain: &mut JoinChain,
        comma: Span,
        right: TableExpr,
    ) -> Result<()> {
        if chain.rewrite_needed {
            return Err(self.error(
                chain.span,
                "Comma join is not allowed after consecutive ON/USING clauses",
            ));
        }
        chain.span = chain.span.to(right.span());
        chain.items.push(JoinItem::Op(JoinOp {
            join_type: JoinType::Comma,
            natural: false,
            join_hint: None,
            hint: None,
            op_loc: comma,
        }));
        chain.items.push(JoinItem::Operand(right));
        chain.unmatched = 0;
        chain.contains_comma = true;
        chain.rewrite_needed = false;
        chain.deferred = None;
        Ok(())
    }

    fn push_qualified_join(
        &self,
        chain: &mut JoinChain,
        op: JoinOp,
        right: TableExpr,
        clauses: Vec<JoinCondition>,
    ) -> Result<()> {
        let clause_count = clauses.len() as i64;

        if let [_, second, ..] = clauses.as_slice()
            && chain.contains_comma
        {
            return Err(self.error(second.span(), unexpected_keyword(second)));
        }

        let unmatched = chain.unmatched + i64::from(op.needs_condition());
        let surplus = if chain.deferred.is_none() && clause_count > unmatched {
            usize::try_from(unmatched)
                .ok()
                .and_then(|i| clauses.get(i))
                .map(|clause| DeferredError {
                    at: clause.span(),
                    message: format!(
                        "The number of join conditions is {clause_count} but the number of joins \
                         that require a join condition is only {unmatched}. {}",
                        unexpected_keyword(clause)
                    ),
                })
        } else {
            None
        };

        chain.span = chain
            .span
            .to(right.span())
            .to_opt(clauses.last().map(JoinCondition::span));
        chain.items.push(JoinItem::Op(op));
        chain.items.push(JoinItem::Operand(right));
        chain
            .items
            .extend(clauses.into_iter().map(JoinItem::Condition));
        chain.unmatched = unmatched - clause_count;
        chain.rewrite_needed |= clause_count >= 2;

        if let Some(pending) = chain.deferred.take().or(surplus) {
            if clause_count >= 2 {
                return Err(self.error(pending.at, pending.message));
            }
            chain.deferred = Some(pending);
        }
        Ok(())
    }

    pub(super) fn parse_pipe_join(&mut self, pipe: Span) -> Result<Join> {
        let first_token = self.span();
        let op = self.parse_join_operator()?;
        let right = self.parse_table_primary()?;
        let condition = self.parse_one_join_condition()?;
        let end = condition
            .as_ref()
            .map_or_else(|| right.span().end, |c| c.span().end);
        let start = if op.natural {
            first_token.start
        } else {
            pipe.end
        };
        let lhs = TableExpr::PipeJoinLhsPlaceholder(Span::new(first_token.start, end));
        Ok(op.build_node(start, lhs, right, condition, end))
    }

    pub(super) fn finish_join_chain(&self, chain: JoinChain) -> Result<TableExpr> {
        if chain.rewrite_needed {
            self.transform_join_chain(chain)
        } else {
            Ok(chain.fold_left_deep())
        }
    }

    fn transform_join_chain(&self, chain: JoinChain) -> Result<TableExpr> {
        let start = chain.span.start;
        let mut stack: Vec<Frame> = Vec::new();
        let mut joins = 0i64;
        let mut conditions = 0i64;
        let mut items = chain.items.into_iter().peekable();
        while let Some(item) = items.next() {
            match item {
                JoinItem::Op(op) if !op.is_qualified() => {
                    let (left, _) = pop_expr(&mut stack);
                    stack.push(Frame::Expr(op.build_with_next(start, left, &mut items), 0));
                }
                JoinItem::Condition(cond) => {
                    conditions += 1;
                    if conditions == joins {
                        joins = 0;
                        conditions = 0;
                    }
                    let (right, depth) = pop_expr(&mut stack);
                    let Some(Frame::Op(op)) = stack.pop() else {
                        unreachable!("a condition always closes an operator")
                    };
                    let (left, _) = pop_expr(&mut stack);
                    let end = cond.span().end;
                    self.require_nesting_room(depth + 1)?;
                    stack.push(Frame::Expr(
                        op.build(start, left, right, Some(cond), end),
                        depth + 1,
                    ));
                }
                JoinItem::Op(op) => {
                    joins += 1;
                    stack.push(Frame::Op(op));
                }
                JoinItem::Operand(t) => stack.push(Frame::Expr(t, 0)),
            }
        }

        if stack.len() == 1 {
            return Ok(pop_expr(&mut stack).0);
        }
        let op = stack
            .iter()
            .find_map(|f| match f {
                Frame::Op(op) if op.is_qualified() => Some(op),
                _ => None,
            })
            .expect("an unbalanced chain leaves an unmatched qualified join");
        Err(self.error(
            op.op_loc,
            format!(
                "The number of join conditions is {conditions} but the number of joins that \
                 require a join condition is {joins}. {} JOIN must have an ON or USING clause",
                op.join_type.sql_name()
            ),
        ))
    }
}

fn pop_expr(stack: &mut Vec<Frame>) -> (TableExpr, usize) {
    let Some(Frame::Expr(t, depth)) = stack.pop() else {
        unreachable!("the rewrite's stack holds an operand here")
    };
    (t, depth)
}

fn unexpected_keyword(clause: &JoinCondition) -> &'static str {
    match clause {
        JoinCondition::On { .. } => "Unexpected keyword ON",
        JoinCondition::Using { .. } => "Unexpected keyword USING",
    }
}

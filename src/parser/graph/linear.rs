use crate::ast::*;
use crate::error::Result;
use crate::lexer::keyword::{Keyword, kw};
use crate::parser::Parser;
use crate::parser::list::list_span;
use crate::parser::query::OrderingItemKind;

const LINEAR_OPERATORS: &[Keyword] = &[
    kw::MATCH,
    kw::OPTIONAL,
    kw::LET,
    kw::FILTER,
    kw::ORDER,
    kw::OFFSET,
    kw::SKIP,
    kw::LIMIT,
    kw::WITH,
    kw::FOR,
    kw::TABLESAMPLE,
    kw::CALL,
];

const DML_OPERATORS: &[Keyword] = &[
    kw::INSERT,
    kw::SET,
    kw::REMOVE,
    kw::DELETE,
    kw::DETACH,
    kw::NODETACH,
];

impl Parser<'_> {
    pub(in crate::parser) fn graph_operation_block_starts_at(&self, offset: usize) -> bool {
        self.at_nth(offset, LINEAR_OPERATORS)
            || self.at_nth(offset, DML_OPERATORS)
            || self.at_nth(offset, kw::RETURN)
    }

    pub(super) fn require_graph_operation_block(&self) -> Result<()> {
        if !self.graph_operation_block_starts_at(0) {
            return Err(self.unexpected());
        }
        Ok(())
    }

    /// Parses the operators of a graph query, of which `operators` are already parsed.
    pub(super) fn parse_graph_operation_block(
        &mut self,
        operators: Vec<GqlOperator>,
    ) -> Result<GqlOperatorList> {
        let mut statements = vec![self.parse_graph_statement(operators)?];
        while self.eat(kw::NEXT) {
            statements.push(self.parse_graph_statement(Vec::new())?);
        }
        Ok(gql_operator_list(statements))
    }

    fn parse_graph_statement(&mut self, operators: Vec<GqlOperator>) -> Result<GqlOperator> {
        let mut operators = self.parse_graph_linear_operators(operators)?;
        if self.at(DML_OPERATORS) {
            operators.push(self.parse_graph_dml_operator()?);
            if self.at(kw::RETURN) {
                operators.push(self.parse_graph_return_operator()?);
            }
            return Ok(GqlOperator::List(gql_operator_list(operators)));
        }
        if !self.at(kw::RETURN) {
            // A first linear query may continue with RETURN or a data-modifying operator, too
            // many to list: BigQuery reports `Unexpected identifier "foo"` after `MATCH (a)`,
            // where only a set operation's later input names RETURN.
            return Err(self.unexpected());
        }
        operators.push(self.parse_graph_return_operator()?);
        let first = gql_operator_list(operators);
        if !self.set_operation_starts_at(0) {
            return Ok(GqlOperator::List(first));
        }
        let mut metadata = Vec::new();
        let mut inputs = vec![first];
        while self.set_operation_starts_at(0) {
            metadata.push(self.parse_graph_set_operation_metadata()?);
            let mut operators = self.parse_graph_linear_operators(Vec::new())?;
            if !self.at(kw::RETURN) {
                return Err(if operators.is_empty() {
                    self.unexpected()
                } else {
                    self.expected(kw::RETURN)
                });
            }
            operators.push(self.parse_graph_return_operator()?);
            inputs.push(gql_operator_list(operators));
        }
        Ok(GqlOperator::SetOperation(Box::new(GqlSetOperation {
            metadata,
            span: list_span(&inputs),
            inputs,
        })))
    }

    fn parse_graph_set_operation_metadata(&mut self) -> Result<SetOperationMetadata> {
        let start = self.span();
        let column_propagation = self.parse_set_operation_outer_mode();
        let (op, op_span) = self.parse_set_operator()?;
        let (all_or_distinct, quantifier_span) = self.parse_all_or_distinct()?;
        Ok(SetOperationMetadata {
            op,
            op_span,
            all_or_distinct,
            quantifier_span,
            hint: None,
            column_match: None,
            column_propagation,
            column_list: None,
            span: start.to(quantifier_span),
        })
    }

    fn parse_graph_dml_operator(&mut self) -> Result<GqlOperator> {
        Ok(match self.kind().keyword() {
            Some(kw::INSERT) => GqlOperator::Insert(Box::new(self.parse_graph_insert_operator()?)),
            Some(kw::SET) => GqlOperator::Set(Box::new(self.parse_graph_set_operator()?)),
            Some(kw::REMOVE) => GqlOperator::Remove(Box::new(self.parse_graph_remove_operator()?)),
            _ => GqlOperator::Delete(Box::new(self.parse_graph_delete_operator()?)),
        })
    }

    /// Parses the operators before a `RETURN` or data-modifying operator, and appends them to
    /// `operators`.
    pub(super) fn parse_graph_linear_operators(
        &mut self,
        mut operators: Vec<GqlOperator>,
    ) -> Result<Vec<GqlOperator>> {
        while self.at(LINEAR_OPERATORS) {
            operators.push(self.parse_graph_linear_operator()?);
        }
        Ok(operators)
    }

    fn parse_graph_linear_operator(&mut self) -> Result<GqlOperator> {
        let start = self.span();
        Ok(match self.kind().keyword() {
            Some(kw::OPTIONAL) => {
                self.bump();
                if self.at(kw::CALL) {
                    return self.parse_graph_call_operator(start, true);
                }
                if !self.at(kw::MATCH) {
                    return Err(self.expected([kw::CALL, kw::MATCH]));
                }
                let mut match_op = self.parse_graph_match_operator()?;
                match_op.optional = true;
                match_op.span = start.to(match_op.span);
                GqlOperator::Match(Box::new(match_op))
            }
            Some(kw::MATCH) => GqlOperator::Match(Box::new(self.parse_graph_match_operator()?)),
            Some(kw::LET) => GqlOperator::Let(Box::new(self.parse_graph_let_operator()?)),
            Some(kw::FILTER) => GqlOperator::Filter(Box::new(self.parse_graph_filter_operator()?)),
            Some(kw::ORDER) => GqlOperator::OrderByAndPage(Box::new(GqlOrderByAndPage {
                order_by: Some(self.parse_order_by_clause_of(false, OrderingItemKind::Graph)?),
                page: None,
                span: start.to(self.prev_span()),
            })),
            Some(kw::OFFSET | kw::SKIP | kw::LIMIT) => {
                GqlOperator::OrderByAndPage(Box::new(GqlOrderByAndPage {
                    order_by: None,
                    page: self.parse_graph_page()?,
                    span: start.to(self.prev_span()),
                }))
            }
            Some(kw::WITH) => GqlOperator::With(self.parse_graph_with_operator()?),
            Some(kw::FOR) => GqlOperator::For(Box::new(self.parse_graph_for_operator()?)),
            Some(kw::TABLESAMPLE) => GqlOperator::Sample(Box::new(GqlSample {
                sample: self.parse_sample_clause(true)?,
                span: start.to(self.prev_span()),
            })),
            _ => return self.parse_graph_call_operator(start, false),
        })
    }
}

pub(super) fn gql_operator_list(ops: Vec<GqlOperator>) -> GqlOperatorList {
    let span = list_span(&ops);
    GqlOperatorList { ops, span }
}

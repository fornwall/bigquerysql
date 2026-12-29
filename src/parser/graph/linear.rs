use crate::ast::visit::list_span;
use crate::ast::*;
use crate::lexer::keyword::{Keyword, kw};
use crate::parser::Parser;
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
    pub(crate) fn graph_operation_block_starts_at(&self, offset: usize) -> bool {
        self.at_nth(offset, LINEAR_OPERATORS)
            || self.at_nth(offset, DML_OPERATORS)
            || self.at_nth(offset, kw::RETURN)
    }

    pub(super) fn require_graph_operation_block(&mut self) {
        if !self.graph_operation_block_starts_at(0) {
            self.fail_unexpected();
        }
    }

    /// Parses the operators of a graph query, of which `operators` are already parsed.
    pub(super) fn parse_graph_operation_block(
        &mut self,
        operators: Vec<GqlOperator>,
    ) -> GqlOperatorList {
        let mut statements = vec![self.parse_graph_statement(operators)];
        while self.eat(kw::NEXT) {
            statements.push(self.parse_graph_statement(Vec::new()));
        }
        statements.into()
    }

    fn parse_graph_statement(&mut self, operators: Vec<GqlOperator>) -> GqlOperator {
        let mut operators = self.parse_graph_linear_operators(operators);
        if self.at(DML_OPERATORS) {
            operators.push(GqlOperator::Dml(Box::new(self.parse_graph_dml_operator())));
            if self.at(kw::RETURN) {
                operators.push(self.parse_graph_return_operator());
            }
            return GqlOperator::List(operators.into());
        }
        if !self.at(kw::RETURN) {
            // A first linear query may continue with RETURN or a data-modifying operator, too
            // many to list: BigQuery reports `Unexpected identifier "foo"` after `MATCH (a)`,
            // where only a set operation's later input names RETURN.
            self.fail_unexpected();
        }
        operators.push(self.parse_graph_return_operator());
        let first = GqlOperatorList::from(operators);
        if !self.set_operation_starts_at(0) {
            return GqlOperator::List(first);
        }
        let mut metadata = Vec::new();
        let mut inputs = vec![first];
        while self.set_operation_starts_at(0) {
            metadata.push(self.parse_graph_set_operation_metadata());
            let mut operators = self.parse_graph_linear_operators(Vec::new());
            if !self.at(kw::RETURN) {
                self.fail_expected_one_of(if operators.is_empty() {
                    &[]
                } else {
                    &["RETURN"]
                });
            }
            operators.push(self.parse_graph_return_operator());
            inputs.push(operators.into());
        }
        GqlOperator::SetOperation(Box::new(GqlSetOperation {
            metadata: metadata.into(),
            span: list_span(&inputs),
            inputs,
        }))
    }

    fn parse_graph_set_operation_metadata(&mut self) -> SetOperationMetadata {
        let start = self.span();
        let column_propagation = self.parse_set_operation_outer_mode();
        let op = self.parse_set_operator();
        let all_or_distinct = self.parse_all_or_distinct();
        SetOperationMetadata {
            op,
            all_or_distinct,
            hint: None,
            column_match: None,
            column_propagation,
            column_list: None,
            span: start.to(self.prev_span()),
        }
    }

    /// Parses the operators before a `RETURN` or data-modifying operator, and appends them to
    /// `operators`.
    pub(super) fn parse_graph_linear_operators(
        &mut self,
        mut operators: Vec<GqlOperator>,
    ) -> Vec<GqlOperator> {
        while self.at(LINEAR_OPERATORS) {
            operators.push(self.parse_graph_linear_operator());
        }
        operators
    }

    fn parse_graph_linear_operator(&mut self) -> GqlOperator {
        let start = self.span();
        match self.kind().keyword() {
            Some(kw::OPTIONAL) => {
                self.bump();
                if self.at(kw::CALL) {
                    return self.parse_graph_call_operator(start, true);
                }
                if !self.at(kw::MATCH) {
                    self.fail_expected([kw::CALL, kw::MATCH]);
                }
                let mut match_op = self.parse_graph_match_operator();
                match_op.optional = true;
                match_op.span = start.to(match_op.span);
                GqlOperator::Match(Box::new(match_op))
            }
            Some(kw::MATCH) => GqlOperator::Match(Box::new(self.parse_graph_match_operator())),
            Some(kw::LET) => GqlOperator::Let(Box::new(self.parse_graph_let_operator())),
            Some(kw::FILTER) => GqlOperator::Filter(Box::new(self.parse_graph_filter_operator())),
            Some(kw::ORDER) => GqlOperator::OrderByAndPage(Box::new(GqlOrderByAndPage {
                order_by: Some(self.parse_order_by_clause_of(false, OrderingItemKind::Graph)),
                page: None,
                span: start.to(self.prev_span()),
            })),
            Some(kw::OFFSET | kw::SKIP | kw::LIMIT) => {
                GqlOperator::OrderByAndPage(Box::new(GqlOrderByAndPage {
                    order_by: None,
                    page: self.parse_graph_page(),
                    span: start.to(self.prev_span()),
                }))
            }
            Some(kw::WITH) => GqlOperator::With(self.parse_graph_with_operator()),
            Some(kw::FOR) => GqlOperator::For(Box::new(self.parse_graph_for_operator())),
            Some(kw::TABLESAMPLE) => GqlOperator::Sample(Box::new(GqlSample {
                sample: self.parse_sample_clause(true),
                span: start.to(self.prev_span()),
            })),
            _ => self.parse_graph_call_operator(start, false),
        }
    }
}

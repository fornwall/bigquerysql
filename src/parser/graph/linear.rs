use crate::ast::{
    GqlInsert, GqlOperator, GqlOperatorList, GqlOrderByAndPage, GqlPage, GqlSample,
    GqlSetOperation, SetOperationMetadata,
};
use crate::error::{Error, Result};
use crate::lexer::keyword::{KeywordId, kw};
use crate::parser::Parser;
use crate::parser::expected::Expectation;
use crate::parser::list::list_span;
use crate::parser::query::OrderingItemKind;

fn page_operator(page: GqlPage) -> GqlOperator {
    let span = page.span;
    GqlOperator::OrderByAndPage(Box::new(GqlOrderByAndPage {
        order_by: None,
        page: Some(page),
        span,
    }))
}

const GRAPH_LINEAR_OP_FIRST: &[KeywordId] = &[
    kw!("match"),
    kw!("optional"),
    kw!("let"),
    kw!("filter"),
    kw!("order"),
    kw!("offset"),
    kw!("skip"),
    kw!("limit"),
    kw!("with"),
    kw!("for"),
    kw!("tablesample"),
    kw!("call"),
];

const GRAPH_BLOCK_ONLY_FIRST: &[KeywordId] = &[kw!("insert"), kw!("return")];

impl Parser<'_> {
    pub(super) fn at_graph_operation_block(&self) -> bool {
        GRAPH_LINEAR_OP_FIRST
            .iter()
            .chain(GRAPH_BLOCK_ONLY_FIRST)
            .any(|&word| self.at_word(word))
    }

    pub(super) fn require_graph_operation_block(&self) -> Result<()> {
        if self.at_graph_operation_block() {
            return Ok(());
        }
        Err(self.unexpected())
    }

    pub(in crate::parser) fn graph_operation_block_first_token_at(&self, offset: usize) -> bool {
        GRAPH_LINEAR_OP_FIRST
            .iter()
            .chain(GRAPH_BLOCK_ONLY_FIRST)
            .chain([kw!("set"), kw!("remove"), kw!("delete")].iter())
            .any(|&word| self.peek_word(offset, word))
    }

    pub(super) fn parse_graph_operation_block(
        &mut self,
        prefix: Vec<GqlOperator>,
        exists_body: bool,
    ) -> Result<GqlOperatorList> {
        let mut ops = vec![self.parse_graph_statement_block(prefix, exists_body)?];
        while self.at_word(kw!("next")) {
            self.bump();
            ops.push(self.parse_graph_statement_block(Vec::new(), false)?);
        }
        Ok(Self::gql_operator_list(ops))
    }

    fn parse_graph_statement_block(
        &mut self,
        prefix: Vec<GqlOperator>,
        exists_body: bool,
    ) -> Result<GqlOperator> {
        let ops = self.parse_graph_linear_operator_list(prefix)?;
        if self.at_word(kw!("insert")) {
            return Ok(GqlOperator::List(
                self.parse_graph_dml_linear_operation(ops)?,
            ));
        }
        let first = self.finish_graph_linear_query_operation(ops, true, exists_body)?;
        if !self.set_operation_starts_at(0) {
            return Ok(GqlOperator::List(first));
        }
        let mut metadata = Vec::new();
        let mut inputs = vec![first];
        while self.set_operation_starts_at(0) {
            metadata.push(self.parse_graph_set_operation_metadata()?);
            let ops = self.parse_graph_linear_operator_list(Vec::new())?;
            inputs.push(self.finish_graph_linear_query_operation(ops, false, false)?);
        }
        let span = list_span(&inputs, |input| input.span);
        Ok(GqlOperator::SetOperation(Box::new(GqlSetOperation {
            metadata,
            inputs,
            span,
        })))
    }

    fn parse_graph_set_operation_metadata(&mut self) -> Result<SetOperationMetadata> {
        let outer_mode = self.parse_set_operation_outer_mode();
        let (op, op_span) = self.parse_query_set_operation_type()?;
        let (all_or_distinct, quantifier_span) = self.parse_all_or_distinct()?;
        let start = outer_mode.as_ref().map_or(op_span, |m| m.span);
        Ok(SetOperationMetadata {
            op,
            op_span,
            all_or_distinct,
            quantifier_span,
            hint: None,
            column_match: None,
            column_propagation: outer_mode,
            column_list: None,
            span: start.to(quantifier_span),
        })
    }

    fn finish_graph_linear_query_operation(
        &mut self,
        mut ops: Vec<GqlOperator>,
        insert_shiftable: bool,
        exists_body: bool,
    ) -> Result<GqlOperatorList> {
        if insert_shiftable
            && !exists_body
            && !ops.is_empty()
            && (self.at_word(kw!("set")) || self.at_word(kw!("remove")))
        {
            return Err(Error::unsupported(
                "graph SET and REMOVE operators (BigQuery parses them; bigquerysql does not yet)",
            ));
        }
        if !self.at_word(kw!("return")) {
            return Err(if ops.is_empty() || (insert_shiftable && exists_body) {
                self.unexpected()
            } else if insert_shiftable {
                self.expected_one_of(&[
                    Expectation::Keyword("insert"),
                    Expectation::Keyword("remove"),
                    Expectation::Keyword("return"),
                    Expectation::Keyword("set"),
                ])
            } else {
                self.expected_kw("return")
            });
        }
        let ret = self.parse_graph_return_operator()?;
        ops.push(GqlOperator::Return(ret));
        Ok(Self::gql_operator_list(ops))
    }

    fn parse_graph_dml_linear_operation(
        &mut self,
        mut ops: Vec<GqlOperator>,
    ) -> Result<GqlOperatorList> {
        let insert = self.parse_graph_insert_operator()?;
        ops.push(GqlOperator::Insert(Box::new(insert)));
        if self.at_word(kw!("return")) {
            let ret = self.parse_graph_return_operator()?;
            ops.push(GqlOperator::Return(ret));
        }
        Ok(Self::gql_operator_list(ops))
    }

    fn parse_graph_insert_operator(&mut self) -> Result<GqlInsert> {
        let start = self.bump();
        let patterns = self.comma_separated(Self::parse_graph_insert_path_pattern)?;
        let end = list_span(&patterns, |p| p.span);
        Ok(GqlInsert {
            patterns,
            span: start.to(end),
        })
    }

    pub(super) fn parse_graph_linear_operator_list(
        &mut self,
        prefix: Vec<GqlOperator>,
    ) -> Result<Vec<GqlOperator>> {
        let mut ops = prefix;
        while self.at_graph_linear_op() {
            ops.push(self.parse_graph_linear_op()?);
        }
        Ok(ops)
    }

    fn at_graph_linear_op(&self) -> bool {
        GRAPH_LINEAR_OP_FIRST.iter().any(|&word| self.at_word(word))
    }

    fn parse_graph_linear_node<T>(
        &mut self,
        parse: fn(&mut Self) -> Result<T>,
        wrap: fn(Box<T>) -> GqlOperator,
    ) -> Result<GqlOperator> {
        Ok(wrap(Box::new(parse(self)?)))
    }

    fn parse_optional_graph_linear_op(&mut self) -> Result<GqlOperator> {
        let start = self.bump();
        if self.at_word(kw!("call")) {
            return self.parse_graph_call_operator_core(Some(start));
        }
        if !self.at_word(kw!("match")) {
            return Err(self
                .expected_one_of(&[Expectation::Keyword("call"), Expectation::Keyword("match")]));
        }
        let mut m = self.parse_graph_match_operator()?;
        m.optional = true;
        m.span = start.to(m.span);
        Ok(GqlOperator::Match(Box::new(m)))
    }

    fn parse_graph_order_operator(&mut self) -> Result<GqlOrderByAndPage> {
        let order_by = self.parse_order_by_clause_of(false, OrderingItemKind::Graph)?;
        let span = order_by.span;
        Ok(GqlOrderByAndPage {
            order_by: Some(order_by),
            page: None,
            span,
        })
    }

    fn parse_graph_sample_operator(&mut self) -> Result<GqlSample> {
        let sample = self.parse_sample_clause_of(true)?;
        let span = sample.span;
        Ok(GqlSample { sample, span })
    }

    fn parse_graph_linear_op(&mut self) -> Result<GqlOperator> {
        if self.at_word(kw!("optional")) {
            return self.parse_optional_graph_linear_op();
        }
        if self.at_word(kw!("match")) {
            return self
                .parse_graph_linear_node(Self::parse_graph_match_operator, GqlOperator::Match);
        }
        if self.at_word(kw!("let")) {
            return self.parse_graph_linear_node(Self::parse_graph_let_operator, GqlOperator::Let);
        }
        if self.at_word(kw!("filter")) {
            return self
                .parse_graph_linear_node(Self::parse_graph_filter_operator, GqlOperator::Filter);
        }
        if self.at_word(kw!("order")) {
            return self.parse_graph_linear_node(
                Self::parse_graph_order_operator,
                GqlOperator::OrderByAndPage,
            );
        }
        if let Some(page) = self.parse_graph_page()? {
            return Ok(page_operator(page));
        }
        if self.at_word(kw!("with")) {
            return Ok(GqlOperator::With(self.parse_graph_with_operator()?));
        }
        if self.at_word(kw!("for")) {
            return self.parse_graph_linear_node(Self::parse_graph_for_operator, GqlOperator::For);
        }
        if self.at_word(kw!("tablesample")) {
            return self
                .parse_graph_linear_node(Self::parse_graph_sample_operator, GqlOperator::Sample);
        }
        self.parse_graph_call_operator_core(None)
    }

    pub(super) fn gql_operator_list(ops: Vec<GqlOperator>) -> GqlOperatorList {
        let span = list_span(&ops, GqlOperator::span);
        GqlOperatorList { ops, span }
    }
}

use super::Parser;
use super::list::list_span;
use super::lookahead::ParenLookback;
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::{id, kw};
use crate::lexer::token::TokenKind;
use crate::parser::expected::Expectation;

impl Parser<'_> {
    pub(super) fn parse_query_body(&mut self) -> Result<QueryBody> {
        let first = self.parse_query_primary()?;

        if !self.set_operation_starts_at(0) {
            return Ok(QueryBody::Primary(first));
        }
        self.parse_set_operation_after(first)
    }

    fn parse_set_operation_after(&mut self, first: QueryPrimary) -> Result<QueryBody> {
        let mut inputs = vec![first];
        let mut metadata = Vec::new();
        loop {
            let entry = self.parse_set_operation_metadata()?;
            if self.at_reserved(kw!("from")) {
                return Err(self.error(
                    self.span(),
                    "Unexpected FROM; FROM queries following a set operation must be parenthesized",
                ));
            }
            let lookback = Self::metadata_paren_lookback(&entry);
            metadata.push(entry);
            if !self.at_query_primary_start(lookback == ParenLookback::OpensQuery) {
                return Err(self.expected_one_of(&[
                    Expectation::Token("("),
                    Expectation::Keyword("select"),
                    Expectation::Keyword("table"),
                    Expectation::Keyword("from"),
                ]));
            }
            self.reject_plain_table_behind_parens(lookback)?;
            inputs.push(self.parse_query_primary()?);

            if !self.set_operation_starts_at(0) {
                break;
            }
        }

        let span = list_span(&inputs, QueryPrimary::span);
        Ok(QueryBody::SetOperation(SetOperation {
            metadata,
            inputs,
            span,
        }))
    }

    fn at_query_primary_start(&self, table_ok: bool) -> bool {
        self.at_lparen()
            || self.at_reserved(kw!("select"))
            || (table_ok && self.at_unreserved(kw!("table")))
    }

    pub(super) fn metadata_paren_lookback(metadata: &SetOperationMetadata) -> ParenLookback {
        match metadata.column_match.as_ref().map(|m| m.mode) {
            None => {
                if metadata
                    .column_propagation
                    .as_ref()
                    .is_some_and(|p| p.mode == ColumnPropagationMode::Strict)
                {
                    ParenLookback::ForcesPlain
                } else {
                    ParenLookback::OpensQuery
                }
            }
            Some(ColumnMatchMode::Corresponding) => ParenLookback::OpensQuery,
            Some(ColumnMatchMode::ByName) => ParenLookback::ForcesPlain,
            Some(ColumnMatchMode::CorrespondingBy | ColumnMatchMode::ByNameOn) => {
                ParenLookback::OpensQuery
            }
        }
    }

    fn parse_query_primary(&mut self) -> Result<QueryPrimary> {
        if self.at_unreserved(kw!("table")) {
            return Ok(QueryPrimary::Table(self.parse_table_clause()?));
        }
        if self.at_lparen() {
            let open = self.span();
            let (query, rparen) = self.parse_parenthesized_query()?;
            if let Some(alias) = self.parse_optional_alias_with_required_as()? {
                return Ok(QueryPrimary::Aliased(Box::new(AliasedQueryExpression {
                    query,
                    span: open.to(alias.span),
                    alias,
                })));
            }
            return Ok(QueryPrimary::Parenthesized(ParenthesizedQuery {
                query,
                span: open.to(rparen),
            }));
        }
        Ok(QueryPrimary::Select(self.parse_select()?))
    }

    pub(super) fn parse_set_operation_metadata(&mut self) -> Result<SetOperationMetadata> {
        let outer_mode = self.parse_set_operation_outer_mode();

        let (op, op_span) = self.parse_query_set_operation_type()?;

        let hint = self.parse_optional_hint()?;

        let (all_or_distinct, quantifier_span) = self.parse_all_or_distinct()?;

        let strict_span = self.eat_unreserved_span(kw!("strict"));

        let column_match = self.parse_set_operation_column_match();

        let column_list = match column_match.as_ref().map(|m| m.mode) {
            Some(ColumnMatchMode::CorrespondingBy | ColumnMatchMode::ByNameOn) => {
                Some(self.parse_set_operation_column_list()?)
            }
            _ => None,
        };

        if let Some(strict) = strict_span {
            if outer_mode.is_some() {
                return Err(self.error(
                    strict,
                    "STRICT cannot be used with outer mode in set operations",
                ));
            }
            if matches!(
                column_match.as_ref().map(|m| m.mode),
                Some(ColumnMatchMode::ByName | ColumnMatchMode::ByNameOn)
            ) {
                return Err(self.error(
                    strict,
                    "STRICT cannot be used with BY NAME in set operations",
                ));
            }
        }

        let column_propagation = match strict_span {
            Some(span) => Some(ColumnPropagation {
                mode: ColumnPropagationMode::Strict,
                span,
            }),
            None => outer_mode,
        };

        let start = match &column_propagation {
            Some(p) if p.mode != ColumnPropagationMode::Strict => p.span,
            _ => op_span,
        };
        let end = match (&column_list, &column_match, &column_propagation) {
            (Some(l), ..) => l.span,
            (None, Some(m), _) => m.span,
            (None, None, Some(p)) if p.mode == ColumnPropagationMode::Strict => p.span,
            _ => quantifier_span,
        };

        Ok(SetOperationMetadata {
            op,
            op_span,
            all_or_distinct,
            quantifier_span,
            hint,
            column_match,
            column_propagation,
            column_list,
            span: start.to(end),
        })
    }

    pub(super) fn parse_query_set_operation_type(&mut self) -> Result<(SetOpType, Span)> {
        match self.set_operator_at(0) {
            Some(op) => Ok((op, self.bump())),
            None => Err(self.expected_one_of(&[
                Expectation::Keyword("except"),
                Expectation::Keyword("intersect"),
                Expectation::Keyword("union"),
            ])),
        }
    }

    pub(super) fn parse_all_or_distinct(&mut self) -> Result<(AllOrDistinct, Span)> {
        if self.at_reserved(kw!("all")) {
            Ok((AllOrDistinct::All, self.bump()))
        } else if self.at_reserved(kw!("distinct")) {
            Ok((AllOrDistinct::Distinct, self.bump()))
        } else {
            Err(self.expected_one_of(&[
                Expectation::Keyword("all"),
                Expectation::Keyword("distinct"),
            ]))
        }
    }

    pub(super) fn parse_set_operation_outer_mode(&mut self) -> Option<ColumnPropagation> {
        if self.set_operator_at(0).is_some() || !self.set_operation_starts_at(0) {
            return None;
        }
        let (mode, takes_outer) = if self.at_reserved(kw!("full")) {
            (ColumnPropagationMode::Full, true)
        } else if self.at_reserved(kw!("outer")) {
            (ColumnPropagationMode::Full, false)
        } else if self.at_reserved(kw!("left")) {
            (ColumnPropagationMode::Left, true)
        } else {
            (ColumnPropagationMode::Inner, false)
        };
        let mut span = self.bump();
        if takes_outer && self.at_reserved(kw!("outer")) {
            span = span.to(self.bump());
        }
        Some(ColumnPropagation { mode, span })
    }

    fn parse_set_operation_column_match(&mut self) -> Option<ColumnMatch> {
        let (mut span, mut mode, longer, extends_with) = if self.at_unreserved(kw!("corresponding"))
        {
            let corresponding = self.bump();
            (
                corresponding,
                ColumnMatchMode::Corresponding,
                ColumnMatchMode::CorrespondingBy,
                kw!("by"),
            )
        } else if self.at_reserved(kw!("by")) && self.peek_unreserved(1, kw!("name")) {
            let by = self.bump();
            let name = self.bump();
            (
                by.to(name),
                ColumnMatchMode::ByName,
                ColumnMatchMode::ByNameOn,
                kw!("on"),
            )
        } else {
            return None;
        };
        if self.at_reserved(extends_with) {
            mode = longer;
            span = span.to(self.bump());
        }
        Some(ColumnMatch { mode, span })
    }

    fn parse_set_operation_column_list(&mut self) -> Result<ColumnMatchList> {
        let open = self.expect_token(&TokenKind::LParen)?;
        let columns = self.comma_separated(Self::parse_identifier_or_unpack)?;
        let close_at = self.mark();
        let close = self.expect_token(&TokenKind::RParen)?;
        self.override_lookback(close_at);
        Ok(ColumnMatchList {
            columns,
            span: open.to(close),
        })
    }

    pub(super) fn set_operation_starts_at(&self, offset: usize) -> bool {
        if self.peek_reserved(offset, kw!("outer")) {
            return true;
        }
        if self.peek_reserved(offset, kw!("full"))
            || self.peek_reserved(offset, kw!("left"))
            || self.peek_reserved(offset, kw!("inner"))
        {
            return self.set_op_keyword_at(self.past_optional_outer(offset));
        }
        self.set_operator_at(offset).is_some()
    }

    fn set_operator_at(&self, offset: usize) -> Option<SetOpType> {
        match self.peek_kind(offset) {
            Some(TokenKind::Keyword(id::UNION)) => Some(SetOpType::Union),
            Some(TokenKind::Keyword(id::INTERSECT)) => Some(SetOpType::Intersect),
            Some(TokenKind::ExceptInSetOp) => Some(SetOpType::Except),
            _ => None,
        }
    }

    pub(super) fn set_op_keyword_at(&self, offset: usize) -> bool {
        matches!(
            self.peek_kind(offset),
            Some(
                TokenKind::Keyword(id::UNION | id::INTERSECT | id::EXCEPT)
                    | TokenKind::ExceptInSetOp
                    | TokenKind::ExceptInUnexpectedContext
            )
        )
    }
}

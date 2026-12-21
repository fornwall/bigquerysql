use super::Parser;
use super::lookahead::ParenLookback;
use crate::ast::visit::list_span;
use crate::ast::*;
use crate::error::Result;
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;

impl SetOperationMetadata {
    /// How the lexer reads a `TABLE` behind parentheses after this set operator.
    pub(super) fn paren_lookback(&self) -> ParenLookback {
        let ends_with_plain_word = match (&self.column_match, &self.column_propagation) {
            (Some(column_match), _) => column_match.mode == ColumnMatchMode::ByName,
            (None, Some(propagation)) => propagation.mode == ColumnPropagationMode::Strict,
            (None, None) => false,
        };
        if ends_with_plain_word {
            ParenLookback::ForcesPlain
        } else {
            ParenLookback::OpensQuery
        }
    }
}

impl Parser<'_> {
    pub(super) fn parse_query_body(&mut self) -> Result<QueryBody> {
        let first = self.parse_query_primary()?;
        if !self.set_operation_starts_at(0) {
            return Ok(QueryBody::Primary(first));
        }
        let mut inputs = vec![first];
        let mut metadata = Vec::new();
        while self.set_operation_starts_at(0) {
            let operator = self.parse_set_operation_metadata()?;
            if self.at(kw::FROM) {
                return Err(self.error(
                    self.span(),
                    "Unexpected FROM; FROM queries following a set operation must be parenthesized",
                ));
            }
            let lookback = operator.paren_lookback();
            metadata.push(operator);
            let table_opens_query = lookback == ParenLookback::OpensQuery;
            if !self.at(TokenKind::LParen)
                && !self.at(kw::SELECT)
                && !(table_opens_query && self.at(kw::TABLE))
            {
                return Err(self.expected_one_of(&["(", "SELECT", "TABLE", "FROM"]));
            }
            self.reject_plain_table_behind_parens(lookback)?;
            inputs.push(self.parse_query_primary()?);
        }
        Ok(QueryBody::SetOperation(Box::new(SetOperation {
            metadata: metadata.into(),
            span: list_span(&inputs),
            inputs,
        })))
    }

    fn parse_query_primary(&mut self) -> Result<QueryPrimary> {
        if self.at(kw::TABLE) {
            let table = self.parse_table_clause()?;
            return Ok(QueryPrimary::Table {
                span: table.span,
                table,
            });
        }
        if self.at(TokenKind::LParen) {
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
        let start = self.span();
        let outer_mode = self.parse_set_operation_outer_mode();
        let op = self.parse_set_operator()?;
        let hint = self.parse_optional_hint()?;
        let all_or_distinct = self.parse_all_or_distinct()?;
        let strict = self.eat_span(kw::STRICT);
        let column_match = self.parse_set_operation_column_match();
        let match_mode = column_match.as_ref().map(|column_match| column_match.mode);
        let has_column_list = matches!(
            match_mode,
            Some(ColumnMatchMode::CorrespondingBy | ColumnMatchMode::ByNameOn)
        );
        let column_list = self.parse_if(has_column_list, Self::parse_set_operation_column_list)?;
        let mut column_propagation = outer_mode;
        if let Some(span) = strict {
            if column_propagation.is_some() {
                return Err(self.error(
                    span,
                    "STRICT cannot be used with outer mode in set operations",
                ));
            }
            if matches!(
                match_mode,
                Some(ColumnMatchMode::ByName | ColumnMatchMode::ByNameOn)
            ) {
                return Err(
                    self.error(span, "STRICT cannot be used with BY NAME in set operations")
                );
            }
            column_propagation = Some(ColumnPropagation {
                mode: ColumnPropagationMode::Strict,
                span,
            });
        }
        Ok(SetOperationMetadata {
            op,
            all_or_distinct,
            hint,
            column_match,
            column_propagation,
            column_list,
            span: start.to(self.prev_span()),
        })
    }

    pub(super) fn parse_set_operator(&mut self) -> Result<SetOperationType> {
        match self.set_operator_at(0) {
            Some(kind) => Ok(SetOperationType {
                kind,
                span: self.bump(),
            }),
            None => Err(self.expected([kw::EXCEPT, kw::INTERSECT, kw::UNION])),
        }
    }

    pub(super) fn parse_all_or_distinct(&mut self) -> Result<SetOperationAllOrDistinct> {
        let kind = self.expect_choice(&[
            (kw::ALL, AllOrDistinct::All),
            (kw::DISTINCT, AllOrDistinct::Distinct),
        ])?;
        Ok(SetOperationAllOrDistinct {
            kind,
            span: self.prev_span(),
        })
    }

    pub(super) fn parse_set_operation_outer_mode(&mut self) -> Option<ColumnPropagation> {
        if !self.set_operation_starts_at(0) {
            return None;
        }
        let start = self.span();
        let takes_outer = self.at([kw::FULL, kw::LEFT]);
        let mode = self.eat_choice(&[
            (kw::FULL, ColumnPropagationMode::Full),
            (kw::OUTER, ColumnPropagationMode::Full),
            (kw::LEFT, ColumnPropagationMode::Left),
            (kw::INNER, ColumnPropagationMode::Inner),
        ])?;
        if takes_outer {
            self.eat(kw::OUTER);
        }
        Some(ColumnPropagation {
            mode,
            span: start.to(self.prev_span()),
        })
    }

    fn parse_set_operation_column_match(&mut self) -> Option<ColumnMatch> {
        let start = self.span();
        let mode = if self.eat(kw::CORRESPONDING) {
            if self.eat(kw::BY) {
                ColumnMatchMode::CorrespondingBy
            } else {
                ColumnMatchMode::Corresponding
            }
        } else if self.eat_pair(kw::BY, kw::NAME).is_some() {
            if self.eat(kw::ON) {
                ColumnMatchMode::ByNameOn
            } else {
                ColumnMatchMode::ByName
            }
        } else {
            return None;
        };
        Some(ColumnMatch {
            mode,
            span: start.to(self.prev_span()),
        })
    }

    fn parse_set_operation_column_list(&mut self) -> Result<IdentifierOrUnpackList> {
        let (items, span) =
            self.parenthesized(|p| p.comma_separated(Self::parse_identifier_or_unpack))?;
        self.override_lookback_behind_cursor();
        Ok(IdentifierOrUnpackList { items, span })
    }

    pub(super) fn set_operation_starts_at(&self, offset: usize) -> bool {
        if self.at_nth(offset, kw::OUTER) {
            return true;
        }
        if self.at_nth(offset, [kw::FULL, kw::LEFT, kw::INNER]) {
            return self.set_op_keyword_at(self.past_optional_outer(offset));
        }
        self.set_operator_at(offset).is_some()
    }

    fn set_operator_at(&self, offset: usize) -> Option<SetOpType> {
        match self.peek_kind(offset) {
            TokenKind::Keyword(kw::UNION) => Some(SetOpType::Union),
            TokenKind::Keyword(kw::INTERSECT) => Some(SetOpType::Intersect),
            _ if self.except_operator_at(offset) => Some(SetOpType::Except),
            _ => None,
        }
    }

    /// Whether the token at `offset` is an `EXCEPT` followed by `ALL`, `DISTINCT` or a hint,
    /// and so a set operator.
    pub(super) fn except_operator_at(&self, offset: usize) -> bool {
        self.at_nth(offset, kw::EXCEPT)
            && (self.at_nth(offset + 1, [kw::ALL, kw::DISTINCT]) || self.at_hint_at(offset + 1))
    }

    pub(super) fn set_op_keyword_at(&self, offset: usize) -> bool {
        self.at_nth(offset, [kw::UNION, kw::INTERSECT, kw::EXCEPT])
    }
}

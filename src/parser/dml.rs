use super::Parser;
use super::lookahead::ParenLookback;
use crate::ast::visit::list_span;
use crate::ast::*;
use crate::error::Result;
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;

impl Parser<'_> {
    pub(super) fn parse_insert_statement(&mut self) -> Result<Statement> {
        self.parse_insert(false).map(Into::into)
    }

    /// Parses an `INSERT`, or in a pipe one without a source.
    pub(super) fn parse_insert(&mut self, in_pipe: bool) -> Result<InsertStatement> {
        let insert_at = self.mark();
        let start = self.bump();
        let insert_mode = self
            .parse_insert_mode(!in_pipe && self.valid_previous_token_to_sql_statement(insert_at))?;
        self.eat(kw::INTO);
        let target = self.parse_maybe_dashed_generalized_path_expression()?;
        let hint = self.parse_optional_hint()?;
        let at_query_named_timestamp = self.at_pair(kw::WITH, kw::TIMESTAMP)
            && self.at_nth(2, kw::AS)
            && !self.identifier_at(3);
        let version_aware = if !in_pipe && at_query_named_timestamp {
            None
        } else {
            self.parse_version_aware_clause()?
        };

        let mut source = None;
        let mut allows_conflict = true;
        let columns = if in_pipe {
            if version_aware.is_none() && self.eat(kw::WITH) {
                return Err(self.expected(kw::TIMESTAMP));
            }
            self.parse_at(TokenKind::LParen, Self::parse_insert_column_list)?
        } else {
            let plain_table = self.plain_table_behind_parens(match version_aware {
                Some(VersionAwareClause::WithTimestamp(_)) => ParenLookback::ForcesPlain,
                None if hint.is_none() => ParenLookback::OpensQuery,
                None | Some(VersionAwareClause::TemporalAt(_)) => ParenLookback::Lookahead,
            });
            if let Some(parens) = plain_table.filter(|&parens| parens >= 2) {
                return Err(self.unexpected_table_after_parens(parens));
            }
            let has_columns = self.at(TokenKind::LParen)
                && if self.at_nth(1, kw::TABLE) {
                    plain_table == Some(1)
                } else {
                    !self.at_query_start(1)
                };
            let columns = self.parse_if(has_columns, Self::parse_insert_column_list)?;
            let is_table = self.at(kw::TABLE) && columns.is_none();
            let paren_source_end = self
                .at(TokenKind::LParen)
                .then(|| self.peek_span(self.past_matching_rparen(0) - 1));
            let query = self.parse_insert_source()?;
            allows_conflict = paren_source_end == Some(self.prev_span())
                || is_table
                || matches!(query, InsertSource::Values(_));
            source = Some(query);
            columns
        };
        let has_conflict = allows_conflict && self.at_pair(kw::ON, kw::CONFLICT);
        Ok(InsertStatement {
            target,
            hint,
            insert_mode,
            version_aware,
            columns,
            source,
            on_conflict: self.parse_if(has_conflict, Self::parse_on_conflict_clause)?,
            assert_rows_modified: self.parse_assert_rows_modified()?,
            returning: self.parse_at(kw::THEN, Self::parse_returning_clause)?,
            span: start.to(self.prev_span()),
        })
    }

    fn parse_on_conflict_clause(&mut self) -> Result<OnConflictClause> {
        let start = self.bump();
        self.bump();
        let target = if self.at(TokenKind::LParen) {
            Some(ConflictTarget::Columns(self.parse_column_list()?))
        } else if self.eat(kw::ON) {
            self.expect_all(&[kw::UNIQUE, kw::CONSTRAINT])?;
            Some(ConflictTarget::Constraint(self.parse_identifier()?))
        } else {
            None
        };
        if target.is_none() && !self.at(kw::DO) {
            return Err(self.expected_one_of(&["(", "DO", "ON"]));
        }
        self.expect(kw::DO)?;
        let action = self.expect_choice(&[
            (kw::NOTHING, ConflictAction::Nothing),
            (kw::UPDATE, ConflictAction::Update),
        ])?;
        let (mut update_items, mut where_expr) = (None, None);
        if action == ConflictAction::Update {
            self.expect(kw::SET)?;
            update_items = Some(self.parse_update_item_list()?);
            where_expr = self.parse_where_expression()?;
        }
        Ok(OnConflictClause {
            target,
            action,
            update_items,
            where_expr,
            span: start.to(self.prev_span()),
        })
    }

    fn parse_insert_mode(&mut self, bare_word: bool) -> Result<InsertMode> {
        let or = self.eat(kw::OR);
        if self.eat(kw::IGNORE) {
            return Ok(InsertMode::Ignore);
        }
        let starts_path = self.at_nth(1, [TokenKind::Dot, TokenKind::LBracket]);
        if or || (bare_word && !starts_path) {
            if self.eat(kw::REPLACE) {
                return Ok(InsertMode::Replace);
            }
            if self.eat(kw::UPDATE) {
                return Ok(InsertMode::Update);
            }
        }
        if or {
            return Err(self.expected([kw::IGNORE, kw::REPLACE, kw::UPDATE]));
        }
        Ok(InsertMode::Default)
    }

    fn at_query_start(&self, offset: usize) -> bool {
        self.at_nth(offset, TokenKind::LParen) || self.peek_query_head(offset)
    }

    fn parse_insert_column_list(&mut self) -> Result<InsertColumnList> {
        let (items, span) =
            self.parenthesized(|p| p.comma_separated(Self::parse_insert_column_item))?;
        self.override_lookback_behind_cursor();
        Ok(InsertColumnList { items, span })
    }

    fn parse_insert_column_item(&mut self) -> Result<InsertColumnItem> {
        let identifier = self.parse_identifier()?;
        let using = self.parse_at(kw::USING, Self::parse_insert_column_using_clause)?;
        Ok(InsertColumnItem {
            span: identifier.span.to(self.prev_span()),
            identifier,
            using: using.map(Box::new),
        })
    }

    fn parse_insert_column_using_clause(&mut self) -> Result<InsertColumnUsingClause> {
        let start = self.bump();
        let is_named = self.at_keyword_path_arg(kw::FUNCTION);
        let named = self.parse_if(is_named, Self::parse_keyword_path_argument)?;
        let function = match named.flatten() {
            Some(function) => function,
            None => self.parse_argument_value()?,
        };
        if !matches!(function, Expr::FunctionRefArg { .. } | Expr::Lambda { .. }) {
            return Err(self.expected(TokenKind::Arrow));
        }
        let default = self.parse_after(kw::DEFAULT, |p| p.parse_expr(0))?;
        Ok(InsertColumnUsingClause {
            function,
            default,
            span: start.to(self.prev_span()),
        })
    }

    pub(super) fn parse_column_list(&mut self) -> Result<ColumnList> {
        let (names, span) = self.parenthesized(|p| p.comma_separated(Self::parse_identifier))?;
        self.override_lookback_behind_cursor();
        Ok(ColumnList { items: names, span })
    }

    fn parse_insert_source(&mut self) -> Result<InsertSource> {
        if self.at(kw::VALUES) {
            return Ok(InsertSource::Values(self.parse_insert_values_row_list()?));
        }
        if self.at(kw::TABLE) {
            let clause = self.parse_table_clause()?;
            let span = clause.span;
            let query = Query::bare(QueryBody::Table(clause), span);
            return Ok(InsertSource::Query(Box::new(query)));
        }
        if !self.at_query_start(0) {
            return Err(self.unexpected());
        }
        Ok(InsertSource::Query(self.parse_query()?))
    }

    fn parse_insert_values_row_list(&mut self) -> Result<InsertValuesRowList> {
        let start = self.bump();
        let rows = self.comma_separated(Self::parse_insert_values_row)?;
        let span = start.to(list_span(&rows));
        Ok(InsertValuesRowList { items: rows, span })
    }

    pub(super) fn parse_insert_values_row(&mut self) -> Result<InsertValuesRow> {
        let (values, span) = self.comma_list_in_parens(Self::parse_expression_or_default)?;
        Ok(InsertValuesRow { values, span })
    }

    fn parse_expression_or_default(&mut self) -> Result<Expr> {
        if self.at(kw::DEFAULT) {
            return Ok(Expr::DefaultLiteral { span: self.bump() });
        }
        self.parse_expr(0)
    }

    pub(super) fn parse_delete_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        self.eat(kw::FROM);
        let DmlTarget {
            target,
            hint,
            alias,
            version_aware,
            with_offset,
        } = self.parse_dml_target()?;
        Ok(DeleteStatement {
            target,
            hint,
            alias,
            version_aware,
            with_offset,
            using: self.parse_at(kw::USING, |p| {
                let start = p.bump();
                Ok(DeleteUsingClause {
                    table: p.parse_from_contents()?,
                    span: start.to(p.prev_span()),
                })
            })?,
            where_expr: self.parse_where_expression()?,
            assert_rows_modified: self.parse_assert_rows_modified()?,
            returning: self.parse_at(kw::THEN, Self::parse_returning_clause)?,
            span: start.to(self.prev_span()),
        }
        .into())
    }

    pub(super) fn parse_update_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        let DmlTarget {
            target,
            hint,
            alias,
            version_aware,
            with_offset,
        } = self.parse_dml_target()?;

        if !self.eat(kw::SET) {
            return Err(self.unexpected());
        }
        Ok(UpdateStatement {
            target,
            hint,
            alias,
            version_aware,
            with_offset,
            items: self.parse_update_item_list()?,
            from: self.parse_at(kw::FROM, Self::parse_from_clause)?,
            where_expr: self.parse_where_expression()?,
            assert_rows_modified: self.parse_assert_rows_modified()?,
            returning: self.parse_at(kw::THEN, Self::parse_returning_clause)?,
            span: start.to(self.prev_span()),
        }
        .into())
    }

    pub(super) fn parse_truncate_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        self.expect(kw::TABLE)?;
        Ok(TruncateStatement {
            target: self.parse_maybe_dashed_path_expression()?,
            where_expr: self.parse_where_expression()?,
            span: start.to(self.prev_span()),
        }
        .into())
    }

    pub(super) fn parse_update_item_list(&mut self) -> Result<UpdateItemList> {
        Ok(self.comma_separated(Self::parse_update_item)?.into())
    }

    fn parse_update_item(&mut self) -> Result<UpdateItem> {
        if !self.at_identifier() {
            let (nested, span) = self.parenthesized(Self::parse_nested_dml_statement)?;
            return Ok(UpdateItem {
                value: UpdateItemValue::Nested(Box::new(nested)),
                span,
            });
        }
        let value = self.parse_update_set_value()?;
        Ok(UpdateItem {
            span: value.span,
            value: UpdateItemValue::SetValue(Box::new(value)),
        })
    }

    fn parse_update_set_value(&mut self) -> Result<UpdateSetValue> {
        let target = self.parse_generalized_path_expression()?;
        if !self.eat(TokenKind::Eq) {
            return Err(self.expected([TokenKind::Dot, TokenKind::Eq, TokenKind::LBracket]));
        }
        let value = self.parse_expression_or_default()?;
        Ok(UpdateSetValue {
            span: target
                .span_with_parentheses()
                .to(value.span_with_parentheses()),
            target,
            value,
        })
    }

    fn parse_nested_dml_statement(&mut self) -> Result<Statement> {
        self.recurse(|p| match p.kind().keyword() {
            Some(kw::INSERT) => p.parse_insert_statement(),
            Some(kw::DELETE) => p.parse_delete_statement(),
            Some(kw::UPDATE) => p.parse_update_statement(),
            _ => Err(p.expected([kw::DELETE, kw::INSERT, kw::UPDATE])),
        })
    }

    fn parse_dml_target(&mut self) -> Result<DmlTarget> {
        let target = self.parse_maybe_dashed_generalized_path_expression()?;
        let hint = self.parse_optional_hint()?;
        let alias = self.parse_optional_alias()?;
        let version_aware = self.parse_version_aware_clause()?;
        if version_aware.is_none() && !self.at_nth(1, kw::OFFSET) && self.eat(kw::WITH) {
            return Err(self.expected([kw::OFFSET, kw::TIMESTAMP]));
        }
        Ok(DmlTarget {
            target,
            hint,
            alias,
            version_aware,
            with_offset: self.parse_with_offset(Self::parse_optional_alias)?,
        })
    }

    /// Parses an optional `WITH OFFSET`, whose optional alias `parse_alias` parses.
    pub(super) fn parse_with_offset(
        &mut self,
        parse_alias: impl FnOnce(&mut Self) -> Result<Option<Alias>>,
    ) -> Result<Option<WithOffset>> {
        self.parse_at(kw::WITH, |p| {
            let start = p.bump();
            p.expect(kw::OFFSET)?;
            Ok(WithOffset {
                alias: parse_alias(p)?,
                span: start.to(p.prev_span()),
            })
        })
    }

    fn parse_where_expression(&mut self) -> Result<Option<Expr>> {
        self.parse_after(kw::WHERE, |p| p.parse_expr(0))
    }

    fn parse_version_aware_clause(&mut self) -> Result<Option<VersionAwareClause>> {
        if let Some(start) = self.eat_span(kw::AT) {
            let (expr, close) = self.parse_expr_in_parens()?;
            return Ok(Some(VersionAwareClause::TemporalAt(TemporalAt {
                expr,
                span: start.to(close),
            })));
        }
        let Some(start) = self.eat_pair(kw::WITH, kw::TIMESTAMP) else {
            return Ok(None);
        };
        let has_alias = self.at_keyword_path(kw::AS);
        let alias = self.parse_if(has_alias, Self::parse_optional_alias)?;
        Ok(Some(VersionAwareClause::WithTimestamp(WithTimestamp {
            alias: alias.flatten(),
            span: start.to(self.prev_span()),
        })))
    }

    fn parse_assert_rows_modified(&mut self) -> Result<Option<AssertRowsModified>> {
        self.parse_at(kw::ASSERT_ROWS_MODIFIED, |p| {
            let start = p.bump();
            Ok(AssertRowsModified {
                value: p.parse_possibly_cast_int_literal_or_parameter()?,
                span: start.to(p.prev_span()),
            })
        })
    }

    /// Parses `THEN RETURN [WITH ACTION [AS alias]] select_list`.
    fn parse_returning_clause(&mut self) -> Result<ReturningClause> {
        let start = self.bump();
        self.expect(kw::RETURN)?;
        let action_name = self.parse_after(kw::WITH, |p| {
            let span = p.expect(kw::ACTION)?;
            let name = p.parse_after(kw::AS, Self::parse_identifier)?;
            Ok(name.unwrap_or_else(|| Identifier {
                name: "ACTION".to_string(),
                span,
            }))
        })?;
        let select_list = self.parse_select_list()?;
        let span = start.to(self.prev_span());
        Ok(ReturningClause {
            select_list,
            action_alias: action_name.map(|name| Alias { name, span }),
            span,
        })
    }
}

struct DmlTarget {
    target: Expr,
    hint: Option<Hint>,
    alias: Option<Alias>,
    version_aware: Option<VersionAwareClause>,
    with_offset: Option<WithOffset>,
}

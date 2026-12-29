use super::Parser;
use super::lookahead::ParenLookback;
use crate::ast::visit::list_span;
use crate::ast::*;
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;

impl Parser<'_> {
    pub(super) fn parse_insert_statement(&mut self) -> Statement {
        self.parse_insert(false).into()
    }

    /// Parses an `INSERT`, or in a pipe one without a source.
    pub(super) fn parse_insert(&mut self, in_pipe: bool) -> InsertStatement {
        let insert_at = self.mark();
        let start = self.bump();
        let insert_mode = self
            .parse_insert_mode(!in_pipe && self.valid_previous_token_to_sql_statement(insert_at));
        self.eat(kw::INTO);
        let target = self.parse_maybe_dashed_generalized_path_expression();
        let hint = self.parse_optional_hint();
        let at_query_named_timestamp = self.at_pair(kw::WITH, kw::TIMESTAMP)
            && self.at_nth(2, kw::AS)
            && !self.identifier_at(3);
        let at_version = self.parse_at_version_clause().map(VersionAwareClause::At);
        let version_aware = if at_version.is_some() || !in_pipe && at_query_named_timestamp {
            at_version
        } else {
            self.parse_with_timestamp()
        };

        let mut source = None;
        let mut allows_conflict = true;
        let columns = if in_pipe {
            if version_aware.is_none() && self.eat(kw::WITH) {
                self.fail_expected(kw::TIMESTAMP);
            }
            self.at(TokenKind::LParen)
                .then(|| self.parse_insert_column_list())
        } else {
            let plain_table = self.plain_table_behind_parens(match version_aware {
                Some(VersionAwareClause::WithTimestamp(_)) => ParenLookback::ForcesPlain,
                None if hint.is_none() => ParenLookback::OpensQuery,
                None | Some(VersionAwareClause::At(_)) => ParenLookback::Lookahead,
            });
            if let Some(parens) = plain_table.filter(|&parens| parens >= 2) {
                self.fail_table_after_parens(parens);
            }
            let has_columns = self.at(TokenKind::LParen)
                && if self.at_nth(1, kw::TABLE) {
                    plain_table == Some(1)
                } else {
                    !self.at_query_start(1)
                };
            let columns = has_columns.then(|| self.parse_insert_column_list());
            let is_table = self.at(kw::TABLE) && columns.is_none();
            let paren_source_end = self
                .at(TokenKind::LParen)
                .then(|| self.peek_span(self.past_matching_rparen(0) - 1));
            let query = self.parse_insert_source();
            allows_conflict = paren_source_end == Some(self.prev_span())
                || is_table
                || matches!(query, InsertSource::Values(_));
            source = Some(query);
            columns
        };
        let has_conflict = allows_conflict && self.at_pair(kw::ON, kw::CONFLICT);
        InsertStatement {
            target,
            hint,
            insert_mode,
            version_aware,
            columns,
            source,
            on_conflict: has_conflict.then(|| self.parse_on_conflict_clause()),
            assert_rows_modified: self.parse_assert_rows_modified(),
            returning: self.at(kw::THEN).then(|| self.parse_returning_clause()),
            span: start.to(self.prev_span()),
        }
    }

    fn parse_on_conflict_clause(&mut self) -> OnConflictClause {
        let start = self.bump();
        self.bump();
        let target = if self.at(TokenKind::LParen) {
            Some(ConflictTarget::Columns(self.parse_column_list()))
        } else if self.eat_all(&[kw::ON, kw::UNIQUE, kw::CONSTRAINT]) {
            Some(ConflictTarget::Constraint(self.parse_identifier()))
        } else {
            None
        };
        if target.is_none() && !self.at(kw::DO) {
            self.fail_expected_one_of(&["(", "DO", "ON"]);
        }
        self.expect(kw::DO);
        let action = self.expect_choice(&[
            (kw::NOTHING, ConflictAction::Nothing),
            (kw::UPDATE, ConflictAction::Update),
        ]);
        let (mut update_items, mut where_expr) = (None, None);
        if action == ConflictAction::Update {
            self.expect(kw::SET);
            update_items = Some(self.parse_update_item_list());
            where_expr = self.parse_where_expression();
        }
        OnConflictClause {
            target,
            action,
            update_items,
            where_expr,
            span: start.to(self.prev_span()),
        }
    }

    fn parse_insert_mode(&mut self, bare_word: bool) -> InsertMode {
        let or = self.eat(kw::OR);
        if self.eat(kw::IGNORE) {
            return InsertMode::Ignore;
        }
        let starts_path = self.at_nth(1, [TokenKind::Dot, TokenKind::LBracket]);
        if or || (bare_word && !starts_path) {
            if self.eat(kw::REPLACE) {
                return InsertMode::Replace;
            }
            if self.eat(kw::UPDATE) {
                return InsertMode::Update;
            }
        }
        if or {
            self.fail_expected([kw::IGNORE, kw::REPLACE, kw::UPDATE]);
        }
        InsertMode::Default
    }

    fn at_query_start(&self, offset: usize) -> bool {
        self.at_nth(offset, TokenKind::LParen) || self.peek_query_head(offset)
    }

    fn parse_insert_column_list(&mut self) -> InsertColumnList {
        let columns = self.parenthesized(|p| p.comma_separated(Self::parse_insert_column_item));
        self.override_lookback_behind_cursor();
        columns.into()
    }

    fn parse_insert_column_item(&mut self) -> InsertColumnItem {
        let identifier = self.parse_identifier();
        let using = self
            .at(kw::USING)
            .then(|| self.parse_insert_column_using_clause());
        InsertColumnItem {
            span: identifier.span.to(self.prev_span()),
            identifier,
            using: using.map(Box::new),
        }
    }

    fn parse_insert_column_using_clause(&mut self) -> InsertColumnUsingClause {
        let start = self.bump();
        let function = self.parse_argument_value(&[kw::FUNCTION]);
        if !matches!(function, Expr::FunctionRefArg { .. } | Expr::Lambda { .. }) {
            self.fail_expected(TokenKind::Arrow);
        }
        let default = self.eat(kw::DEFAULT).then(|| self.parse_expr(0));
        InsertColumnUsingClause {
            function,
            default,
            span: start.to(self.prev_span()),
        }
    }

    pub(super) fn parse_column_list(&mut self) -> ColumnList {
        let names = self.parenthesized(|p| p.comma_separated(Self::parse_identifier));
        self.override_lookback_behind_cursor();
        names.into()
    }

    fn parse_insert_source(&mut self) -> InsertSource {
        if self.at(kw::VALUES) {
            return InsertSource::Values(self.parse_insert_values_row_list());
        }
        if self.at(kw::TABLE) {
            let clause = Box::new(self.parse_table_clause());
            let span = clause.span;
            let query = Query::bare(QueryBody::Table(clause), span);
            return InsertSource::Query(Box::new(query));
        }
        if !self.at_query_start(0) {
            self.fail_unexpected();
        }
        InsertSource::Query(Box::new(self.parse_query()))
    }

    fn parse_insert_values_row_list(&mut self) -> InsertValuesRowList {
        let start = self.bump();
        let rows = self.comma_separated(Self::parse_insert_values_row);
        let span = start.to(list_span(&rows));
        (rows, span).into()
    }

    pub(super) fn parse_insert_values_row(&mut self) -> InsertValuesRow {
        let (values, span) = self.comma_list_in_parens(Self::parse_expression_or_default);
        InsertValuesRow { values, span }
    }

    fn parse_expression_or_default(&mut self) -> Expr {
        if self.at(kw::DEFAULT) {
            return Expr::DefaultLiteral { span: self.bump() };
        }
        self.parse_expr(0)
    }

    pub(super) fn parse_delete_statement(&mut self) -> Statement {
        let start = self.bump();
        self.eat(kw::FROM);
        let DmlTarget {
            target,
            hint,
            alias,
            version_aware,
            with_offset,
        } = self.parse_dml_target();
        DeleteStatement {
            target,
            hint,
            alias,
            version_aware,
            with_offset,
            using: self.at(kw::USING).then(|| {
                let start = self.bump();
                let table = self.parse_from_contents();
                if self.at(kw::USING) {
                    self.fail_expected(kw::JOIN);
                }
                DeleteUsingClause {
                    table,
                    span: start.to(self.prev_span()),
                }
            }),
            where_expr: self.parse_where_expression(),
            assert_rows_modified: self.parse_assert_rows_modified(),
            returning: self.at(kw::THEN).then(|| self.parse_returning_clause()),
            span: start.to(self.prev_span()),
        }
        .into()
    }

    pub(super) fn parse_update_statement(&mut self) -> Statement {
        let start = self.bump();
        let DmlTarget {
            target,
            hint,
            alias,
            version_aware,
            with_offset,
        } = self.parse_dml_target();
        self.expect(kw::SET);
        UpdateStatement {
            target,
            hint,
            alias,
            version_aware,
            with_offset,
            items: self.parse_update_item_list(),
            from: self.at(kw::FROM).then(|| self.parse_from_clause()),
            where_expr: self.parse_where_expression(),
            assert_rows_modified: self.parse_assert_rows_modified(),
            returning: self.at(kw::THEN).then(|| self.parse_returning_clause()),
            span: start.to(self.prev_span()),
        }
        .into()
    }

    pub(super) fn parse_truncate_statement(&mut self) -> Statement {
        let start = self.bump();
        self.expect(kw::TABLE);
        TruncateStatement {
            target: self.parse_maybe_dashed_path_expression(),
            where_expr: self.parse_where_expression(),
            span: start.to(self.prev_span()),
        }
        .into()
    }

    pub(super) fn parse_update_item_list(&mut self) -> UpdateItemList {
        self.comma_separated(Self::parse_update_item).into()
    }

    fn parse_update_item(&mut self) -> UpdateItem {
        if !self.at_identifier() {
            let (nested, span) = self.parenthesized(Self::parse_nested_dml_statement);
            return UpdateItem {
                value: UpdateItemValue::Nested(Box::new(nested)),
                span,
            };
        }
        let value = self.parse_update_set_value();
        UpdateItem {
            span: value.span,
            value: UpdateItemValue::SetValue(Box::new(value)),
        }
    }

    fn parse_update_set_value(&mut self) -> UpdateSetValue {
        let target = self.parse_generalized_path_expression();
        if !self.eat(TokenKind::Eq) {
            self.fail_expected([TokenKind::Dot, TokenKind::Eq, TokenKind::LBracket]);
        }
        let value = self.parse_expression_or_default();
        UpdateSetValue {
            span: target
                .span_with_parentheses()
                .to(value.span_with_parentheses()),
            target,
            value,
        }
    }

    fn parse_nested_dml_statement(&mut self) -> Statement {
        self.recurse(|p| match p.kind().keyword() {
            Some(kw::INSERT) => p.parse_insert_statement(),
            Some(kw::DELETE) => p.parse_delete_statement(),
            Some(kw::UPDATE) => p.parse_update_statement(),
            _ => {
                p.fail_expected([kw::DELETE, kw::INSERT, kw::UPDATE]);
                p.no_statement()
            }
        })
    }

    fn parse_dml_target(&mut self) -> DmlTarget {
        let target = self.parse_maybe_dashed_generalized_path_expression();
        let hint = self.parse_optional_hint();
        let at_version = self.parse_at_version_clause().map(VersionAwareClause::At);
        let alias = self.parse_optional_alias();
        let version_aware = match at_version {
            None => self.parse_with_timestamp(),
            at_version => at_version,
        };
        if version_aware.is_none() && !self.at_nth(1, kw::OFFSET) && self.eat(kw::WITH) {
            self.fail_expected([kw::OFFSET, kw::TIMESTAMP]);
        }
        DmlTarget {
            target,
            hint,
            alias,
            version_aware,
            with_offset: self.parse_with_offset(Self::parse_optional_alias),
        }
    }

    /// Parses an optional `WITH OFFSET`, whose optional alias `parse_alias` parses.
    pub(super) fn parse_with_offset(
        &mut self,
        parse_alias: impl FnOnce(&mut Self) -> Option<Alias>,
    ) -> Option<WithOffset> {
        self.at(kw::WITH).then(|| {
            let start = self.bump();
            self.expect(kw::OFFSET);
            WithOffset {
                alias: parse_alias(self),
                span: start.to(self.prev_span()),
            }
        })
    }

    fn parse_where_expression(&mut self) -> Option<Expr> {
        self.eat(kw::WHERE).then(|| self.parse_expr(0))
    }

    fn parse_with_timestamp(&mut self) -> Option<VersionAwareClause> {
        let start = self.eat_pair(kw::WITH, kw::TIMESTAMP)?;
        if self.at_keyword_path(kw::AS) {
            self.parse_optional_alias();
        }
        Some(VersionAwareClause::WithTimestamp(WithTimestamp {
            span: start.to(self.prev_span()),
        }))
    }

    fn parse_assert_rows_modified(&mut self) -> Option<AssertRowsModified> {
        self.at(kw::ASSERT_ROWS_MODIFIED).then(|| {
            let start = self.bump();
            AssertRowsModified {
                value: self.parse_possibly_cast_int_literal_or_parameter(),
                span: start.to(self.prev_span()),
            }
        })
    }

    /// Parses `THEN RETURN [WITH ACTION [AS alias]] select_list`.
    fn parse_returning_clause(&mut self) -> ReturningClause {
        let start = self.bump();
        self.expect(kw::RETURN);
        let action_name = self.eat(kw::WITH).then(|| {
            let span = self.expect(kw::ACTION);
            let name = self.eat(kw::AS).then(|| self.parse_identifier());
            name.unwrap_or_else(|| Identifier {
                name: "ACTION".into(),
                span,
            })
        });
        let select_list = self.parse_select_list();
        let span = start.to(self.prev_span());
        ReturningClause {
            select_list,
            action_alias: action_name.map(|name| Alias { name, span }),
            span,
        }
    }
}

struct DmlTarget {
    target: Expr,
    hint: Option<Hint>,
    alias: Option<Alias>,
    version_aware: Option<VersionAwareClause>,
    with_offset: Option<WithOffset>,
}

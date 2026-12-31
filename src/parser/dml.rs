use super::lookahead::ParenLookback;
use super::*;
use crate::ast::visit::list_span;

impl Parser<'_> {
    pub(super) fn parse_insert_statement(&mut self) -> Statement {
        let insert_at = self.mark();
        let start = self.bump();
        let insert_mode =
            self.parse_insert_mode(self.valid_previous_token_to_sql_statement(insert_at));
        self.eat(kw::INTO);
        let target = self.parse_maybe_dashed_generalized_path_expression();
        let hint = self.parse_optional_hint();
        let at_query_named_timestamp = self.at_pair(kw::WITH, kw::TIMESTAMP)
            && self.at_nth(2, kw::AS)
            && !self.identifier_at(3);
        let mut lookback = match hint {
            None => ParenLookback::OpensQuery,
            Some(_) => ParenLookback::Lookahead,
        };
        let mut version = self.parse_at_version_clause();
        if version.is_some() {
            lookback = ParenLookback::Lookahead;
        } else if !at_query_named_timestamp {
            version = self.parse_with_timestamp();
            if version.is_some() {
                lookback = ParenLookback::ForcesPlain;
            }
        }
        let plain_table = self.plain_table_behind_parens(lookback);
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
        let source = self.parse_insert_source();
        let allows_conflict = paren_source_end == Some(self.prev_span())
            || is_table
            || matches!(source, InsertSource::Values(_));
        InsertStatement {
            target,
            hint,
            insert_mode,
            version,
            columns,
            source,
            on_conflict: allows_conflict
                .then(|| self.parse_optional_on_conflict_clause())
                .flatten(),
            assert_rows_modified: self.parse_assert_rows_modified(),
            returning: self.parse_optional_returning_clause(),
            span: start.to(self.prev_span()),
        }
        .into()
    }

    /// Parses `|> INSERT`, which has no source.
    pub(super) fn parse_pipe_insert(&mut self) {
        self.bump();
        self.parse_insert_mode(false);
        self.eat(kw::INTO);
        self.parse_maybe_dashed_generalized_path_expression();
        self.parse_optional_hint();
        let version = self.parse_at_version_clause();
        if version.or_else(|| self.parse_with_timestamp()).is_none() && self.eat(kw::WITH) {
            self.fail_expected(&["TIMESTAMP"]);
        }
        self.at(TokenKind::LParen)
            .then(|| self.parse_insert_column_list());
        self.parse_optional_on_conflict_clause();
        self.parse_assert_rows_modified();
        self.parse_optional_returning_clause();
    }

    /// Parses an optional `ON CONFLICT [target] DO {NOTHING | UPDATE SET ... [WHERE ...]}`.
    fn parse_optional_on_conflict_clause(&mut self) -> Option<NotSupported> {
        let start = self.eat_pair(kw::ON, kw::CONFLICT)?;
        if self.at(TokenKind::LParen) {
            self.parse_column_list();
        } else if self.eat_all(&[kw::ON, kw::UNIQUE, kw::CONSTRAINT]) {
            self.parse_identifier();
        } else if !self.at(kw::DO) {
            self.fail_expected(&["(", "DO", "ON"]);
        }
        self.expect(kw::DO);
        let mut values = Vec::new();
        if self.expect_choice(&[(kw::NOTHING, false), (kw::UPDATE, true)]) {
            self.expect(kw::SET);
            for item in self.parse_update_item_list().items {
                if let UpdateItemValue::SetValue(set) = item.value {
                    values.push(set.value);
                }
            }
            values.extend(self.parse_where_expression());
        }
        Some(self.not_supported("OnConflictClause", start, values))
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
            self.fail_expected(&["IGNORE", "REPLACE", "UPDATE"]);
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

    /// Parses `USING {FUNCTION function | lambda} [DEFAULT expression]`.
    fn parse_insert_column_using_clause(&mut self) -> NotSupported {
        let start = self.bump();
        let function = self.parse_argument_value(&[kw::FUNCTION]);
        if !function.is_only_an_argument() {
            self.fail_expected(&["->"]);
        }
        let mut operands = vec![function];
        operands.extend(self.eat(kw::DEFAULT).then(|| self.parse_expr(0)));
        self.not_supported("InsertColumnUsingClause", start, operands)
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
        DeleteStatement {
            target: self.parse_dml_target(),
            using: self.eat_span(kw::USING).map(|start| {
                let table = self.parse_from_contents();
                let ends = self.at([kw::WHERE, kw::ASSERT_ROWS_MODIFIED, kw::THEN])
                    || self.at([TokenKind::RParen, TokenKind::Semicolon, TokenKind::Eof]);
                if !ends {
                    self.fail_expected(&["JOIN"]);
                }
                let span = start.to(self.prev_span());
                let tables = Expr::subquery(Query::from_table(table, span));
                self.not_supported("DeleteUsingClause", start, vec![tables])
            }),
            where_expr: self.parse_where_expression(),
            assert_rows_modified: self.parse_assert_rows_modified(),
            returning: self.parse_optional_returning_clause(),
            span: start.to(self.prev_span()),
        }
        .into()
    }

    pub(super) fn parse_update_statement(&mut self) -> Statement {
        let start = self.bump();
        let target = self.parse_dml_target();
        self.expect(kw::SET);
        UpdateStatement {
            target,
            items: self.parse_update_item_list(),
            from: self.at(kw::FROM).then(|| self.parse_from_clause()),
            where_expr: self.parse_where_expression(),
            assert_rows_modified: self.parse_assert_rows_modified(),
            returning: self.parse_optional_returning_clause(),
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
        self.expect_or(TokenKind::Eq, &[".", "["]);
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
                p.fail_expected(&["DELETE", "INSERT", "UPDATE"]);
                p.no_statement()
            }
        })
    }

    fn parse_dml_target(&mut self) -> DmlTarget {
        let path = self.parse_maybe_dashed_generalized_path_expression();
        let hint = self.parse_optional_hint();
        let at_version = self.parse_at_version_clause();
        let alias = self.parse_optional_alias();
        let version = at_version.or_else(|| self.parse_with_timestamp());
        if version.is_none() && !self.at_nth(1, kw::OFFSET) && self.eat(kw::WITH) {
            self.fail_expected(&["OFFSET", "TIMESTAMP"]);
        }
        let with_offset = self.parse_with_offset(Self::parse_optional_alias);
        DmlTarget {
            span: path.span().to(self.prev_span()),
            path,
            hint,
            alias,
            version,
            with_offset,
        }
    }

    /// Parses an optional `WITH OFFSET`, whose optional alias `parse_alias` parses.
    pub(super) fn parse_with_offset(
        &mut self,
        parse_alias: impl FnOnce(&mut Self) -> Option<Alias>,
    ) -> Option<WithOffset> {
        self.eat_span(kw::WITH).map(|start| {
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

    /// Parses an optional `WITH TIMESTAMP [AS alias]`.
    fn parse_with_timestamp(&mut self) -> Option<NotSupported> {
        let start = self.eat_pair(kw::WITH, kw::TIMESTAMP)?;
        if self.at_keyword_path(kw::AS) {
            self.parse_optional_alias();
        }
        Some(self.not_supported("WithTimestamp", start, Vec::new()))
    }

    fn parse_assert_rows_modified(&mut self) -> Option<ExprClause> {
        let start = self.eat_span(kw::ASSERT_ROWS_MODIFIED)?;
        let count = self.parse_possibly_cast_int_literal_or_parameter();
        Some(self.expr_clause("AssertRowsModified", start, count))
    }

    /// Parses an optional `THEN RETURN [WITH ACTION [AS alias]] select_list`.
    fn parse_optional_returning_clause(&mut self) -> Option<NotSupported> {
        let start = self.eat_span(kw::THEN)?;
        self.expect(kw::RETURN);
        if self.eat(kw::WITH) {
            self.expect(kw::ACTION);
            self.eat(kw::AS).then(|| self.parse_identifier());
        }
        let list = self.parse_select_list();
        let span = list.span;
        let select = QueryPrimary::Select(Box::new(Select::over_list(list, span)));
        let query = Query::bare(QueryBody::Primary(select), span);
        Some(self.not_supported("ReturningClause", start, vec![Expr::subquery(query)]))
    }
}

use super::Parser;
use super::list::list_span;
use super::lookahead::ParenLookback;
use crate::ast::*;
use crate::error::Result;
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;
use crate::parser::expected::Expectation;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum WithOffsetSite {
    TablePath,
    DmlTarget { version_aware_taken: bool },
    IndexUnnest,
    GraphFor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VersionAwareSite {
    Insert,
    PipeInsert,
    DmlTarget,
}

impl Parser<'_> {
    pub(super) fn parse_insert_statement(&mut self) -> Result<Statement> {
        self.parse_insert(false).map(Into::into)
    }

    pub(super) fn parse_insert_statement_in_pipe(&mut self) -> Result<InsertStatement> {
        self.parse_insert(true)
    }

    fn parse_insert(&mut self, in_pipe: bool) -> Result<InsertStatement> {
        let insert_at = self.mark();
        let start = self.bump();
        let insert_mode = self
            .parse_insert_mode(!in_pipe && self.valid_previous_token_to_sql_statement(insert_at))?;
        self.eat_reserved(kw!("into"));
        let target = self.parse_maybe_dashed_generalized_path_expression()?;
        let hint = self.parse_optional_hint()?;
        let version_aware = self.parse_version_aware_clause(if in_pipe {
            VersionAwareSite::PipeInsert
        } else {
            VersionAwareSite::Insert
        })?;

        let (columns, source, allows_conflict) = if in_pipe {
            (
                self.parse_if(self.at_lparen(), Self::parse_insert_column_list)?,
                None,
                true,
            )
        } else {
            let plain_table =
                self.plain_table_behind_parens(0, Self::insert_source_paren(&hint, &version_aware));
            if let Some(parens) = plain_table.filter(|&n| n >= 2) {
                return Err(self.unexpected_table_after_parens(parens));
            }
            let columns = self.parse_if(
                self.at_column_list(plain_table),
                Self::parse_insert_column_list,
            )?;
            let table_source = self.at_unreserved(kw!("table")) && columns.is_none();
            let paren_source_end = self
                .at_lparen()
                .then(|| self.peek_span(self.past_matching_rparen(0) - 1));
            let source = self.parse_insert_source()?;
            let allows_conflict = paren_source_end == Some(self.prev_span())
                || table_source
                || matches!(source, InsertSource::Values(_));
            (columns, Some(source), allows_conflict)
        };
        let on_conflict = self.parse_if(
            self.at_on_conflict() && allows_conflict,
            Self::parse_on_conflict_clause,
        )?;
        let assert_rows_modified = self.parse_assert_rows_modified()?;
        let returning = self.parse_returning_clause()?;

        Ok(InsertStatement {
            target,
            hint,
            insert_mode,
            version_aware,
            columns,
            source,
            on_conflict,
            assert_rows_modified,
            returning,
            span: start.to(self.prev_span()),
        })
    }

    fn at_on_conflict(&self) -> bool {
        self.at_reserved(kw!("on")) && self.peek_unreserved(1, kw!("conflict"))
    }

    fn parse_on_conflict_clause(&mut self) -> Result<OnConflictClause> {
        let start = self.bump();
        self.bump();

        let target = if self.at_lparen() {
            Some(ConflictTarget::Columns(self.parse_column_list()?))
        } else if self.eat_reserved(kw!("on")) {
            self.expect_unreserved(kw!("unique"))?;
            self.expect_unreserved(kw!("constraint"))?;
            Some(ConflictTarget::Constraint(self.parse_identifier()?))
        } else if self.at_unreserved(kw!("do")) {
            None
        } else {
            return Err(self.expected_one_of(&[
                Expectation::Token("("),
                Expectation::Keyword("do"),
                Expectation::Keyword("on"),
            ]));
        };

        self.expect_unreserved(kw!("do"))?;

        if self.eat_unreserved(kw!("nothing")) {
            return Ok(OnConflictClause {
                target,
                action: ConflictAction::Nothing,
                update_items: None,
                where_expr: None,
                span: start.to(self.prev_span()),
            });
        }
        if !self.eat_unreserved(kw!("update")) {
            return Err(self.expected_one_of(&[
                Expectation::Keyword("nothing"),
                Expectation::Keyword("update"),
            ]));
        }
        self.expect_reserved(kw!("set"))?;
        let update_items = self.parse_update_item_list()?;
        let where_expr = self.parse_where_expression()?;

        Ok(OnConflictClause {
            target,
            action: ConflictAction::Update,
            update_items: Some(update_items),
            where_expr,
            span: start.to(self.prev_span()),
        })
    }

    fn parse_insert_mode(&mut self, bare_word: bool) -> Result<InsertMode> {
        let or = self.eat_reserved(kw!("or"));
        if self.eat_reserved(kw!("ignore")) {
            return Ok(InsertMode::Ignore);
        }
        let starts_path = matches!(
            self.peek_kind(1),
            Some(TokenKind::Dot | TokenKind::LBracket)
        );
        if or || (bare_word && !starts_path) {
            if self.eat_unreserved(kw!("replace")) {
                return Ok(InsertMode::Replace);
            }
            if self.eat_unreserved(kw!("update")) {
                return Ok(InsertMode::Update);
            }
        }
        if or {
            return Err(self.expected_one_of(&[
                Expectation::Keyword("ignore"),
                Expectation::Keyword("replace"),
                Expectation::Keyword("update"),
            ]));
        }
        Ok(InsertMode::Default)
    }

    fn insert_source_paren(
        hint: &Option<Hint>,
        version_aware: &Option<VersionAwareClause>,
    ) -> ParenLookback {
        match version_aware {
            Some(VersionAwareClause::WithTimestamp(_)) => ParenLookback::ForcesPlain,
            Some(VersionAwareClause::TemporalAt(_)) => ParenLookback::Lookahead,
            None if hint.is_none() => ParenLookback::OpensQuery,
            None => ParenLookback::Lookahead,
        }
    }

    fn at_column_list(&self, plain_table: Option<usize>) -> bool {
        if !self.at_lparen() {
            return false;
        }
        if self.peek_unreserved(1, kw!("table")) {
            return plain_table == Some(1);
        }
        !self.at_query_start(1)
    }

    fn at_query_start(&self, offset: usize) -> bool {
        self.peek_token(offset, &TokenKind::LParen) || self.peek_query_head(offset)
    }

    fn parse_insert_column_list(&mut self) -> Result<InsertColumnList> {
        let list = self.parse_column_list()?;
        let items = list
            .names
            .into_iter()
            .map(|identifier| InsertColumnItem {
                span: identifier.span,
                identifier,
            })
            .collect();
        Ok(InsertColumnList {
            items,
            span: list.span,
        })
    }

    pub(super) fn parse_column_list(&mut self) -> Result<ColumnList> {
        let lparen = self.expect_token(&TokenKind::LParen)?;
        let names = self.comma_separated(Self::parse_identifier)?;
        let rparen = self.expect_token(&TokenKind::RParen)?;
        self.override_lookback_behind_cursor();
        Ok(ColumnList {
            names,
            span: lparen.to(rparen),
        })
    }

    fn parse_insert_source(&mut self) -> Result<InsertSource> {
        if self.at_unreserved(kw!("values")) {
            return Ok(InsertSource::Values(self.parse_insert_values_row_list()?));
        }
        if self.at_unreserved(kw!("table")) {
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
        let span = start.to(list_span(&rows, |r| r.span));
        Ok(InsertValuesRowList { rows, span })
    }

    pub(super) fn parse_insert_values_row(&mut self) -> Result<InsertValuesRow> {
        let (values, span) = self.comma_list_in_parens(Self::parse_expression_or_default)?;
        Ok(InsertValuesRow { values, span })
    }

    fn parse_expression_or_default(&mut self) -> Result<Expr> {
        if self.at_reserved(kw!("default")) {
            return Ok(Expr::DefaultLiteral { span: self.bump() });
        }
        self.parse_expr(0)
    }

    pub(super) fn parse_delete_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        self.eat_reserved(kw!("from"));
        let DmlTarget {
            target,
            hint,
            alias,
            version_aware,
            with_offset,
        } = self.parse_dml_target()?;
        let using = self.parse_at_reserved(kw!("using"), Self::parse_delete_using_clause)?;
        let where_expr = self.parse_where_expression()?;
        let assert_rows_modified = self.parse_assert_rows_modified()?;
        let returning = self.parse_returning_clause()?;

        let span = start.to(self.prev_span());
        Ok(DeleteStatement {
            target,
            hint,
            alias,
            version_aware,
            with_offset,
            using,
            where_expr,
            assert_rows_modified,
            returning,
            span,
        }
        .into())
    }

    fn parse_delete_using_clause(&mut self) -> Result<DeleteUsingClause> {
        let start = self.expect_reserved(kw!("using"))?;
        let table = self.parse_from_contents()?;
        let span = start.to(table.span());
        Ok(DeleteUsingClause { table, span })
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

        if !self.eat_reserved(kw!("set")) {
            return Err(self.unexpected());
        }
        let items = self.parse_update_item_list()?;

        let from = self.parse_at_reserved(kw!("from"), Self::parse_from_clause)?;
        let where_expr = self.parse_where_expression()?;
        let assert_rows_modified = self.parse_assert_rows_modified()?;
        let returning = self.parse_returning_clause()?;

        let span = start.to(self.prev_span());
        Ok(UpdateStatement {
            target,
            hint,
            alias,
            version_aware,
            with_offset,
            items,
            from,
            where_expr,
            assert_rows_modified,
            returning,
            span,
        }
        .into())
    }

    pub(super) fn parse_truncate_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        self.expect_unreserved(kw!("table"))?;
        let target = self.parse_maybe_dashed_path_expression()?;
        let where_expr = self.parse_where_expression()?;
        let span = start.to(self.prev_span());
        Ok(TruncateStatement {
            target,
            where_expr,
            span,
        }
        .into())
    }

    pub(super) fn parse_update_item_list(&mut self) -> Result<UpdateItemList> {
        let items = self.comma_separated(Self::parse_update_item)?;
        let span = list_span(&items, |i| i.span);
        Ok(UpdateItemList { items, span })
    }

    fn parse_update_item(&mut self) -> Result<UpdateItem> {
        if !self.at_identifier() {
            let open = self.expect_token(&TokenKind::LParen)?;
            let nested = self.parse_nested_dml_statement()?;
            let close = self.expect_token(&TokenKind::RParen)?;
            return Ok(UpdateItem {
                value: UpdateItemValue::Nested(Box::new(nested)),
                span: open.to(close),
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
        if !self.eat_token(&TokenKind::Eq) {
            return Err(self.expected_one_of(&[
                Expectation::Token("."),
                Expectation::Token("="),
                Expectation::Token("["),
            ]));
        }
        let value = self.parse_expression_or_default()?;
        Ok(UpdateSetValue {
            span: target.span().to(value.span()),
            target,
            value,
        })
    }

    fn parse_nested_dml_statement(&mut self) -> Result<Statement> {
        self.recurse(|p| {
            if p.at_unreserved(kw!("insert")) {
                p.parse_insert_statement()
            } else if p.at_unreserved(kw!("delete")) {
                p.parse_delete_statement()
            } else if p.at_unreserved(kw!("update")) {
                p.parse_update_statement()
            } else {
                Err(p.expected_one_of(&[
                    Expectation::Keyword("delete"),
                    Expectation::Keyword("insert"),
                    Expectation::Keyword("update"),
                ]))
            }
        })
    }

    fn parse_dml_target(&mut self) -> Result<DmlTarget> {
        let target = self.parse_maybe_dashed_generalized_path_expression()?;
        let hint = self.parse_optional_hint()?;
        let alias = self.parse_optional_alias()?;
        let version_aware = self.parse_version_aware_clause(VersionAwareSite::DmlTarget)?;
        let with_offset = self.parse_with_offset_of(WithOffsetSite::DmlTarget {
            version_aware_taken: version_aware.is_some(),
        })?;
        Ok(DmlTarget {
            target,
            hint,
            alias,
            version_aware,
            with_offset,
        })
    }

    pub(super) fn parse_with_offset_of(
        &mut self,
        site: WithOffsetSite,
    ) -> Result<Option<WithOffset>> {
        let Some(start) = self.eat_reserved_span(kw!("with")) else {
            return Ok(None);
        };
        if matches!(
            site,
            WithOffsetSite::DmlTarget {
                version_aware_taken: false
            }
        ) && !self.at_unreserved(kw!("offset"))
        {
            return Err(self.expected_one_of(&[
                Expectation::Keyword("offset"),
                Expectation::Keyword("timestamp"),
            ]));
        }
        let offset = self.expect_unreserved(kw!("offset"))?;
        let alias = if matches!(site, WithOffsetSite::GraphFor) {
            self.parse_optional_alias_with_required_as()?
        } else if matches!(site, WithOffsetSite::TablePath) && self.at_pivot_or_unpivot() {
            None
        } else {
            self.parse_optional_alias()?
        };
        let end = alias.as_ref().map_or(offset, |a| a.span);
        Ok(Some(WithOffset {
            alias,
            span: start.to(end),
        }))
    }

    fn parse_where_expression(&mut self) -> Result<Option<Expr>> {
        self.parse_after_reserved(kw!("where"), |p| p.parse_expr(0))
    }

    fn parse_version_aware_clause(
        &mut self,
        site: VersionAwareSite,
    ) -> Result<Option<VersionAwareClause>> {
        if let Some(start) = self.eat_reserved_span(kw!("at")) {
            let (expr, rparen) = self.parse_expr_in_parens()?;
            return Ok(Some(VersionAwareClause::TemporalAt(TemporalAt {
                expr,
                span: start.to(rparen),
            })));
        }
        if !self.at_reserved(kw!("with")) {
            return Ok(None);
        }
        let timestamp = self.peek_unreserved(1, kw!("timestamp"));
        let takes_alias = timestamp && self.peek_reserved(2, kw!("as")) && self.peek_identifier(3);
        let is_clause = timestamp
            && !(matches!(site, VersionAwareSite::Insert)
                && self.peek_reserved(2, kw!("as"))
                && !takes_alias);
        if !is_clause {
            if matches!(site, VersionAwareSite::PipeInsert) {
                self.bump();
                return Err(self.expected_kw("timestamp"));
            }
            return Ok(None);
        }
        let start = self.bump();
        let timestamp = self.bump();
        let alias = if takes_alias {
            self.parse_optional_alias_with_required_as()?
        } else {
            None
        };
        let end = alias.as_ref().map_or(timestamp, |a| a.span);
        Ok(Some(VersionAwareClause::WithTimestamp(WithTimestamp {
            alias,
            span: start.to(end),
        })))
    }

    fn parse_assert_rows_modified(&mut self) -> Result<Option<AssertRowsModified>> {
        let Some(start) = self.eat_reserved_span(kw!("assert_rows_modified")) else {
            return Ok(None);
        };
        let value = self.parse_possibly_cast_int_literal_or_parameter()?;
        Ok(Some(AssertRowsModified {
            span: start.to(value.span()),
            value,
        }))
    }

    fn parse_returning_clause(&mut self) -> Result<Option<ReturningClause>> {
        let Some(start) = self.eat_reserved_span(kw!("then")) else {
            return Ok(None);
        };
        self.expect_unreserved(kw!("return"))?;

        let action_name = if self.eat_reserved(kw!("with")) {
            let action = self.expect_unreserved(kw!("action"))?;
            if self.eat_reserved(kw!("as")) {
                Some(self.parse_identifier()?)
            } else {
                Some(Identifier {
                    name: "ACTION".to_string(),
                    span: action,
                })
            }
        } else {
            None
        };

        let (columns, select_list_span) = self.parse_select_list()?;
        let span = start.to(self.prev_span());
        Ok(Some(ReturningClause {
            columns,
            select_list_span,
            action_alias: action_name.map(|name| Alias { name, span }),
            span,
        }))
    }
}

struct DmlTarget {
    target: Expr,
    hint: Option<Hint>,
    alias: Option<Alias>,
    version_aware: Option<VersionAwareClause>,
    with_offset: Option<WithOffset>,
}

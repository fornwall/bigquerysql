use super::Parser;
use super::list::list_span;
use crate::ast::*;
use crate::error::Result;
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;

impl Parser<'_> {
    pub(super) fn parse_statement(&mut self) -> Result<Statement> {
        if self.at_hint() {
            let hint = self.parse_optional_hint()?.expect("at_hint saw a hint");
            self.override_lookback_behind_cursor();
            self.override_script_label_lookback();
            let statement = self.parse_statement_body()?;
            let span = hint.span.to(statement.span);
            return Ok(HintedStatement {
                hint,
                statement: Box::new(statement),
                span,
            }
            .into());
        }
        self.parse_statement_body()
    }

    fn parse_statement_body(&mut self) -> Result<Statement> {
        self.reject_table_clause_unknown_to_lexer()?;
        if self.at(TokenKind::PipeOperator) {
            self.parse_subpipeline_statement()
        } else if self.peek_query_head(0) || self.at(TokenKind::LParen) || self.at(kw::TABLE) {
            Ok(self.parse_query_statement()?.into())
        } else if self.at(kw::GRAPH) {
            let query = self.parse_gql_query()?;
            let span = query.span;
            Ok(QueryStatement { query, span }.into())
        } else if self.at(kw::CREATE) {
            self.parse_create_statement()
        } else if self.at(kw::DROP) {
            self.parse_drop_statement()
        } else if self.at(kw::UNDROP) {
            self.parse_undrop_statement()
        } else if self.at(kw::LOAD) {
            self.parse_load_data_statement()
        } else if self.at(kw::ALTER) {
            self.parse_alter_statement()
        } else if self.at(kw::GRANT) {
            self.parse_grant_statement()
        } else if self.at(kw::REVOKE) {
            self.parse_revoke_statement()
        } else if self.at(kw::INSERT) {
            self.parse_insert_statement()
        } else if self.at(kw::DELETE) {
            self.parse_delete_statement()
        } else if self.at(kw::UPDATE) {
            self.parse_update_statement()
        } else if self.at(kw::TRUNCATE) {
            self.parse_truncate_statement()
        } else if self.at(kw::MERGE) {
            self.parse_merge_statement()
        } else if self.at(kw::SET) {
            self.parse_set_statement()
        } else if self.at(kw::START) && self.at_nth(1, kw::BATCH) {
            self.parse_start_batch_statement()
        } else if self.at(kw::BEGIN) || self.at(kw::START) {
            self.parse_begin_statement()
        } else if self.at(kw::RUN) {
            self.parse_run_statement()
        } else if self.at(kw::ABORT) {
            self.parse_abort_batch_statement()
        } else if self.at(kw::CLONE) {
            self.parse_clone_data_statement()
        } else if self.at(kw::EXPLAIN) {
            self.parse_explain_statement()
        } else if self.at(kw::ANALYZE) {
            self.parse_analyze_statement()
        } else if self.at(kw::DEFINE) {
            self.parse_define_statement()
        } else if self.at(kw::RENAME) {
            self.parse_rename_statement()
        } else if self.at(kw::COMMIT) {
            self.parse_commit_statement()
        } else if self.at(kw::ROLLBACK) {
            self.parse_rollback_statement()
        } else if self.at(kw::ASSERT) {
            self.parse_assert_statement()
        } else if self.at(kw::CALL) {
            let stmt = self.parse_call_statement()?;
            self.reject_statement_pipe_suffix(stmt)
        } else if self.at(kw::EXECUTE) {
            let stmt = self.parse_execute_immediate_statement()?;
            self.reject_statement_pipe_suffix(stmt)
        } else if self.at(kw::IMPORT) {
            self.parse_import_statement()
        } else if self.at(kw::MODULE) {
            self.parse_module_statement()
        } else if self.at(kw::EXPORT) {
            self.parse_export_statement()
        } else if self.at(kw::DESCRIBE) || self.at(kw::DESC) {
            self.parse_describe_statement()
        } else if self.at(kw::SHOW) {
            self.parse_show_statement()
        } else {
            Err(self.unexpected())
        }
    }

    fn reject_table_clause_unknown_to_lexer(&self) -> Result<()> {
        if self.valid_previous_token_to_sql_statement(self.mark()) {
            return Ok(());
        }
        let parens = self.leading_lparens_at(0);
        if !self.at_nth(parens, kw::TABLE) {
            return Ok(());
        }
        if parens >= 2 && self.at_table_clause_open(parens) {
            return Ok(());
        }
        Err(self.unexpected_table_after_parens(parens))
    }

    pub(super) fn reject_statement_pipe_suffix(&mut self, stmt: Statement) -> Result<Statement> {
        if !self.at(TokenKind::PipeOperator) {
            return Ok(stmt);
        }
        let pipe_ops = self.span();
        if let Err(e) = self.parse_pipe_operators()
            && !e.is_unsupported()
        {
            return Err(e);
        }
        Err(self.error_unprefixed(
            pipe_ops.to(self.prev_span()),
            "Pipe operators are not supported on this statement",
        ))
    }
    pub(super) fn parse_explain_statement(&mut self) -> Result<Statement> {
        let explain_at = self.mark();
        let start = self.bump();
        if self.valid_previous_token_to_sql_statement(explain_at) {
            self.override_lookback(explain_at);
        } else {
            self.statement_start_unknown_to_lexer = Some(self.mark());
        }
        let statement = self.recurse(Self::parse_statement)?;
        let span = start.to(statement.span);
        Ok(ExplainStatement {
            statement: Box::new(statement),
            span,
        }
        .into())
    }
}

impl Parser<'_> {
    pub(super) fn parse_assert_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        let expr = self.parse_expr(0)?;
        let mut end = expr.span_with_parentheses();

        let description = if self.eat(kw::AS) {
            let description = self.expect_string_literal()?;
            end = description.span_with_parentheses();
            Some(description)
        } else {
            None
        };

        let span = start.to(end);
        Ok(AssertStatement {
            expr,
            description,
            span,
        }
        .into())
    }

    pub(super) fn parse_call_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        let name = self.parse_path_expression()?;

        if !self.eat(TokenKind::LParen) {
            return Err(self.expected_one_of(&[".", "("]));
        }
        let args =
            self.comma_separated_until_naming_closer(TokenKind::RParen, Self::parse_tvf_argument)?;
        let end = self.expect(TokenKind::RParen)?;

        let span = start.to(end);
        Ok(CallStatement { name, args, span }.into())
    }

    pub(super) fn parse_execute_immediate_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        self.expect(kw::IMMEDIATE)?;
        let sql = self.parse_expr(0)?;
        let mut end = sql.span_with_parentheses();

        let into_clause = if let Some(into_start) = self.eat_span(kw::INTO) {
            let first = self.parse_identifier()?;
            let identifiers = self.continue_identifier_list(first)?;
            let span = into_start.to(identifiers.span);
            end = span;
            Some(ExecuteIntoClause { identifiers, span })
        } else {
            None
        };

        let using_clause = if self.eat(kw::USING) {
            let args = self.comma_separated(Self::parse_execute_using_argument)?;
            let span = list_span(&args, |a| a.span);
            end = span;
            Some(ExecuteUsingClause { args, span })
        } else {
            None
        };

        let span = start.to(end);
        Ok(ExecuteImmediateStatement {
            sql,
            into_clause,
            using_clause,
            span,
        }
        .into())
    }

    fn parse_execute_using_argument(&mut self) -> Result<ExecuteUsingArgument> {
        let expr = self.parse_expr(0)?;
        let alias = if self.eat(kw::AS) {
            let name = self.parse_identifier()?;
            Some(Alias {
                span: name.span,
                name,
            })
        } else {
            None
        };
        let span = expr.span_with_parentheses().to_end_of(&alias);
        Ok(ExecuteUsingArgument { expr, alias, span })
    }
}

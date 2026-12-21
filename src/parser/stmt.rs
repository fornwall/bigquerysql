use super::Parser;
use crate::ast::visit::list_span;
use crate::ast::*;
use crate::error::Result;
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;

impl Parser<'_> {
    pub(super) fn parse_statement(&mut self) -> Result<Statement> {
        let Some(hint) = self.parse_optional_hint()? else {
            return self.parse_statement_without_hint();
        };
        self.override_lookback_behind_cursor();
        self.override_script_label_lookback();
        let statement = self.parse_statement_without_hint()?;
        Ok(HintedStatement {
            span: hint.span.to(statement.span),
            hint,
            statement: Box::new(statement),
        }
        .into())
    }

    fn parse_statement_without_hint(&mut self) -> Result<Statement> {
        self.reject_table_clause_unknown_to_lexer()?;
        if self.peek_query_head(0) || self.at(TokenKind::LParen) || self.at(kw::TABLE) {
            let start = self.span();
            return Ok(QueryStatement {
                query: *self.parse_query()?,
                span: start.to(self.prev_span()),
            }
            .into());
        }
        if self.at(TokenKind::PipeOperator) {
            return self.parse_subpipeline_statement();
        }
        match self.kind().keyword() {
            Some(kw::GRAPH) => {
                let query = self.parse_gql_query()?;
                let span = query.span;
                Ok(QueryStatement { query, span }.into())
            }
            Some(kw::CREATE) => self.parse_create_statement(),
            Some(kw::DROP) => self.parse_drop_statement(),
            Some(kw::UNDROP) => self.parse_undrop_statement(),
            Some(kw::LOAD) => self.parse_load_data_statement(),
            Some(kw::ALTER) => self.parse_alter_statement(),
            Some(kw::GRANT) => self.parse_grant_statement(),
            Some(kw::REVOKE) => self.parse_revoke_statement(),
            Some(kw::INSERT) => self.parse_insert_statement(),
            Some(kw::DELETE) => self.parse_delete_statement(),
            Some(kw::UPDATE) => self.parse_update_statement(),
            Some(kw::TRUNCATE) => self.parse_truncate_statement(),
            Some(kw::MERGE) => self.parse_merge_statement(),
            Some(kw::SET) => self.parse_set_statement(),
            Some(kw::START) if self.at_nth(1, kw::BATCH) => self.parse_start_batch_statement(),
            Some(kw::BEGIN | kw::START) => self.parse_begin_statement(),
            Some(kw::RUN) => self.parse_run_statement(),
            Some(kw::ABORT) => self.parse_abort_batch_statement(),
            Some(kw::CLONE) => self.parse_clone_data_statement(),
            Some(kw::EXPLAIN) => self.parse_explain_statement(),
            Some(kw::ANALYZE) => self.parse_analyze_statement(),
            Some(kw::DEFINE) => self.parse_define_statement(),
            Some(kw::RENAME) => self.parse_rename_statement(),
            Some(kw::COMMIT) => self.parse_commit_statement(),
            Some(kw::ROLLBACK) => self.parse_rollback_statement(),
            Some(kw::ASSERT) => self.parse_assert_statement(),
            Some(kw::CALL) => self.parse_call_statement(),
            Some(kw::EXECUTE) => self.parse_execute_immediate_statement(),
            Some(kw::IMPORT) => self.parse_import_statement(),
            Some(kw::MODULE) => self.parse_module_statement(),
            Some(kw::EXPORT) => self.parse_export_statement(),
            Some(kw::DESCRIBE | kw::DESC) => self.parse_describe_statement(),
            Some(kw::SHOW) => self.parse_show_statement(),
            _ => Err(self.unexpected()),
        }
    }

    fn reject_table_clause_unknown_to_lexer(&self) -> Result<()> {
        if self.valid_previous_token_to_sql_statement(self.mark()) {
            return Ok(());
        }
        let parens = self.leading_lparens_at(0);
        if !self.at_nth(parens, kw::TABLE) || (parens >= 2 && self.at_table_clause_open(parens)) {
            return Ok(());
        }
        Err(self.unexpected_table_after_parens(parens))
    }

    /// Fails if pipe operators follow `statement`, after parsing them.
    pub(super) fn reject_statement_pipe_suffix(
        &mut self,
        statement: Statement,
    ) -> Result<Statement> {
        if !self.at(TokenKind::PipeOperator) {
            return Ok(statement);
        }
        let start = self.span();
        if let Err(error) = self.parse_pipe_operators()
            && !error.is_unsupported()
        {
            return Err(error);
        }
        Err(self.error_unprefixed(
            start.to(self.prev_span()),
            "Pipe operators are not supported on this statement",
        ))
    }

    fn parse_explain_statement(&mut self) -> Result<Statement> {
        let explain_at = self.mark();
        let start = self.bump();
        if self.valid_previous_token_to_sql_statement(explain_at) {
            self.override_lookback(explain_at);
        } else {
            self.statement_start_unknown_to_lexer = Some(self.mark());
        }
        let statement = self.recurse(Self::parse_statement)?;
        Ok(ExplainStatement {
            span: start.to(statement.span),
            statement: Box::new(statement),
        }
        .into())
    }

    fn parse_assert_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        Ok(AssertStatement {
            expr: self.parse_expr(0)?,
            description: self.parse_after(kw::AS, Self::expect_string_literal)?,
            span: start.to(self.prev_span()),
        }
        .into())
    }

    fn parse_call_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        let statement = CallStatement {
            name: self.parse_path_expression()?,
            args: {
                self.require_after_path(TokenKind::LParen)?;
                self.parenthesized(Self::parse_tvf_arguments)?.0
            },
            span: start.to(self.prev_span()),
        };
        self.reject_statement_pipe_suffix(statement.into())
    }

    fn parse_execute_immediate_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        self.expect(kw::IMMEDIATE)?;
        let statement = ExecuteImmediateStatement {
            sql: self.parse_expr(0)?,
            into_clause: self.parse_at(kw::INTO, |p| {
                let start = p.bump();
                let identifiers = p.parse_identifier_list()?;
                Ok(ExecuteIntoClause {
                    span: start.to(identifiers.span),
                    identifiers,
                })
            })?,
            using_clause: self.parse_after(kw::USING, |p| {
                let args = p.comma_separated(Self::parse_execute_using_argument)?;
                let span = list_span(&args);
                Ok(ExecuteUsingClause { args, span })
            })?,
            span: start.to(self.prev_span()),
        };
        self.reject_statement_pipe_suffix(statement.into())
    }

    fn parse_execute_using_argument(&mut self) -> Result<ExecuteUsingArgument> {
        let expr = self.parse_expr(0)?;
        let name = self.parse_after(kw::AS, Self::parse_identifier)?;
        let alias = name.map(Alias::without_as);
        Ok(ExecuteUsingArgument {
            span: expr.span_with_parentheses().to_end_of(&alias),
            expr,
            alias,
        })
    }
}

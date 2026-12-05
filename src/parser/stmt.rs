use super::Parser;
use crate::ast::*;
use crate::error::Result;
use crate::lexer::keyword::kw;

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
        self.reject_table_clause_at_unlookbacked_head()?;
        if self.at_pipe_operator() {
            self.parse_subpipeline_statement()
        } else if self.peek_query_head(0) || self.at_lparen() || self.at_unreserved(kw!("table")) {
            Ok(self.parse_query_statement()?.into())
        } else if self.at_unreserved(kw!("graph")) {
            let query = self.parse_gql_query()?;
            let span = query.span;
            Ok(QueryStatement { query, span }.into())
        } else if self.at_reserved(kw!("create")) {
            self.parse_create_statement()
        } else if self.at_unreserved(kw!("drop")) {
            self.parse_drop_statement()
        } else if self.at_unreserved(kw!("undrop")) {
            self.parse_undrop_statement()
        } else if self.at_unreserved(kw!("load")) {
            self.parse_load_data_statement()
        } else if self.at_unreserved(kw!("alter")) {
            self.parse_alter_statement()
        } else if self.at_unreserved(kw!("grant")) {
            self.parse_grant_statement()
        } else if self.at_unreserved(kw!("revoke")) {
            self.parse_revoke_statement()
        } else if self.at_unreserved(kw!("insert")) {
            self.parse_insert_statement()
        } else if self.at_unreserved(kw!("delete")) {
            self.parse_delete_statement()
        } else if self.at_unreserved(kw!("update")) {
            self.parse_update_statement()
        } else if self.at_unreserved(kw!("truncate")) {
            self.parse_truncate_statement()
        } else if self.at_reserved(kw!("merge")) {
            self.parse_merge_statement()
        } else if self.at_reserved(kw!("set")) {
            self.parse_set_statement()
        } else if self.at_unreserved(kw!("start")) && self.peek_unreserved(1, kw!("batch")) {
            self.parse_start_batch_statement()
        } else if self.at_unreserved(kw!("begin")) || self.at_unreserved(kw!("start")) {
            self.parse_begin_statement()
        } else if self.at_unreserved(kw!("run")) {
            self.parse_run_statement()
        } else if self.at_unreserved(kw!("abort")) {
            self.parse_abort_batch_statement()
        } else if self.at_unreserved(kw!("clone")) {
            self.parse_clone_data_statement()
        } else if self.at_unreserved(kw!("explain")) {
            self.parse_explain_statement()
        } else if self.at_unreserved(kw!("analyze")) {
            self.parse_analyze_statement()
        } else if self.at_reserved(kw!("define")) {
            self.parse_define_statement()
        } else if self.at_unreserved(kw!("rename")) {
            self.parse_rename_statement()
        } else if self.at_unreserved(kw!("commit")) {
            self.parse_commit_statement()
        } else if self.at_unreserved(kw!("rollback")) {
            self.parse_rollback_statement()
        } else if self.at_unreserved(kw!("assert")) {
            self.parse_assert_statement()
        } else if self.at_unreserved(kw!("call")) {
            let stmt = self.parse_call_statement()?;
            self.reject_statement_pipe_suffix(stmt)
        } else if self.at_unreserved(kw!("execute")) {
            let stmt = self.parse_execute_immediate_statement()?;
            self.reject_statement_pipe_suffix(stmt)
        } else if self.at_unreserved(kw!("import")) {
            self.parse_import_statement()
        } else if self.at_unreserved(kw!("module")) {
            self.parse_module_statement()
        } else if self.at_unreserved(kw!("export")) {
            self.parse_export_statement()
        } else if self.at_unreserved(kw!("describe")) || self.at_reserved(kw!("desc")) {
            self.parse_describe_statement()
        } else if self.at_unreserved(kw!("show")) {
            self.parse_show_statement()
        } else {
            Err(self.unexpected())
        }
    }

    fn reject_table_clause_at_unlookbacked_head(&self) -> Result<()> {
        if self.valid_previous_token_to_sql_statement(self.mark()) {
            return Ok(());
        }
        let parens = self.leading_lparens_at(0);
        if !self.peek_unreserved(parens, kw!("table")) {
            return Ok(());
        }
        if parens >= 2 && self.at_table_clause_open(parens) {
            return Ok(());
        }
        Err(self.unexpected_table_after_parens(parens))
    }

    pub(super) fn reject_statement_pipe_suffix(&mut self, stmt: Statement) -> Result<Statement> {
        if !self.at_pipe_operator() {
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
            self.unlookbacked_stmt_head = Some(self.mark());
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

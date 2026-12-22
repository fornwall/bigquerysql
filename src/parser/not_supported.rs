//! Statements GoogleSQL has and BigQuery lacks, read for the syntax errors in them alone.

use super::Parser;
use super::create::CreateHead;
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;

impl Parser<'_> {
    /// The statement from `start` up to the cursor, which GoogleSQL calls `name`.
    pub(super) fn not_supported(&self, name: &'static str, start: Span) -> Statement {
        let span = start.to(self.prev_span());
        NotSupportedStatement { name, span }.into()
    }

    pub(super) fn parse_start_batch(&mut self) -> Result<Statement> {
        let start = self.bump();
        self.bump();
        self.parse_if(self.at_identifier(), Self::parse_identifier)?;
        Ok(self.not_supported("StartBatchStatement", start))
    }

    pub(super) fn parse_abort_batch(&mut self) -> Result<Statement> {
        let start = self.bump();
        self.expect(kw::BATCH)?;
        Ok(self.not_supported("AbortBatchStatement", start))
    }

    /// Parses `RUN BATCH`, or `RUN` of a script or path.
    pub(super) fn parse_run(&mut self) -> Result<Statement> {
        let start = self.bump();
        if self.eat(kw::BATCH) {
            return Ok(self.not_supported("RunBatchStatement", start));
        }
        if self.at(TokenKind::StringLiteral) {
            self.parse_string_literal()?;
            self.parse_at(TokenKind::LParen, Self::parse_run_args)?;
        } else {
            self.parse_path_expression()?;
            self.require_after_path(TokenKind::LParen)?;
            self.parse_run_args()?;
        }
        Err(self.error_unprefixed(start, "RUN statement is not supported."))
    }

    fn parse_run_args(&mut self) -> Result<()> {
        self.expect(TokenKind::LParen)?;
        while !self.at(TokenKind::RParen) {
            self.parse_identifier()?;
            self.expect([TokenKind::Eq, TokenKind::FatArrow])?;
            self.expect_string_literal()?;
            if !self.eat(TokenKind::Comma) {
                break;
            }
        }
        self.expect(TokenKind::RParen)?;
        Ok(())
    }

    pub(super) fn parse_describe(&mut self) -> Result<Statement> {
        let start = self.bump();
        if self.at_identifier() && (self.identifier_at(1) || self.at_nth(1, TokenKind::Slash)) {
            self.parse_identifier()?;
        }
        self.parse_maybe_dashed_path_expression()?;
        self.parse_after(kw::FROM, Self::parse_maybe_dashed_path_expression)?;
        self.reject_statement_pipe_suffix(self.not_supported("DescribeStatement", start))
    }

    pub(super) fn parse_show(&mut self) -> Result<Statement> {
        let start = self.bump();
        if self.eat_pair(kw::MATERIALIZED, kw::VIEWS).is_none() {
            self.parse_identifier()?;
        }
        self.parse_after(kw::FROM, Self::parse_maybe_dashed_path_expression)?;
        self.parse_after(kw::LIKE, Self::expect_string_literal)?;
        self.reject_statement_pipe_suffix(self.not_supported("ShowStatement", start))
    }

    pub(super) fn parse_import(&mut self) -> Result<Statement> {
        let start = self.bump();
        self.expect([kw::MODULE, kw::PROTO])?;
        if self.at(TokenKind::StringLiteral) {
            self.parse_string_literal()?;
        } else {
            self.parse_path_expression()?;
        }
        self.parse_after([kw::AS, kw::INTO], Self::parse_identifier)?;
        self.parse_optional_options_list()?;
        Ok(self.not_supported("ImportStatement", start))
    }

    pub(super) fn parse_module(&mut self) -> Result<Statement> {
        let start = self.bump();
        self.parse_path_expression()?;
        self.parse_optional_options_list()?;
        Ok(self.not_supported("ModuleStatement", start))
    }

    /// Parses `DEFINE TABLE`, or fails on `DEFINE MACRO`.
    pub(super) fn parse_define(&mut self) -> Result<Statement> {
        let start = self.bump();
        if self.eat([kw::PUBLIC, kw::PRIVATE]) && !self.at(kw::MACRO) {
            return Err(self.expected(kw::MACRO));
        }
        if self.at(kw::MACRO) {
            return Err(self.error(
                start,
                "DEFINE MACRO statements are not supported because macro expansions are disabled",
            ));
        }
        if !self.eat(kw::TABLE) {
            return Err(self.expected([kw::MACRO, kw::TABLE]));
        }
        self.parse_path_expression()?;
        self.require_after_path(TokenKind::LParen)?;
        self.parse_options_list()?;
        Ok(self.not_supported("DefineTableStatement", start))
    }

    pub(super) fn parse_rename(&mut self) -> Result<Statement> {
        let start = self.bump();
        self.parse_identifier()?;
        self.parse_path_expression()?;
        self.expect_after_path(kw::TO)?;
        self.parse_path_expression()?;
        Ok(self.not_supported("RenameStatement", start))
    }

    pub(super) fn parse_analyze(&mut self) -> Result<Statement> {
        let start = self.bump();
        self.parse_optional_options_list()?;
        self.parse_if(self.at_identifier(), |p| {
            p.comma_separated(|p| {
                p.parse_maybe_dashed_path_expression()?;
                p.parse_at(TokenKind::LParen, Self::parse_column_list)
            })
        })?;
        Ok(self.not_supported("AnalyzeStatement", start))
    }

    pub(super) fn parse_explain(&mut self) -> Result<Statement> {
        let explain_at = self.mark();
        let start = self.bump();
        if self.valid_previous_token_to_sql_statement(explain_at) {
            self.override_lookback(explain_at);
        } else {
            self.statement_start_unknown_to_lexer = Some(self.mark());
        }
        self.recurse(Self::parse_statement)?;
        Ok(self.not_supported("ExplainStatement", start))
    }

    pub(super) fn parse_clone_data(&mut self) -> Result<Statement> {
        let start = self.bump();
        self.expect_all(&[kw::DATA, kw::INTO])?;
        self.parse_maybe_dashed_path_expression()?;
        self.expect(kw::FROM)?;
        self.parse_clone_data_source()?;
        while self.eat_all(&[kw::UNION, kw::ALL])? {
            self.parse_clone_data_source()?;
        }
        Ok(self.not_supported("CloneDataStatement", start))
    }

    pub(super) fn parse_create_database(&mut self, head: CreateHead) -> Result<Statement> {
        self.parse_path_expression()?;
        self.parse_optional_options_list()?;
        Ok(self.not_supported("CreateDatabaseStatement", head.start))
    }

    pub(super) fn parse_create_sequence(&mut self, head: CreateHead) -> Result<Statement> {
        self.parse_if_not_exists()?;
        self.parse_path_expression()?;
        self.parse_optional_options_list()?;
        Ok(self.not_supported("CreateSequenceStatement", head.start))
    }

    pub(super) fn parse_create_constant(&mut self, head: CreateHead) -> Result<Statement> {
        self.parse_if_not_exists()?;
        self.parse_path_expression()?;
        self.expect_after_path(TokenKind::Eq)?;
        self.parse_expr(0)?;
        Ok(self.not_supported("CreateConstantStatement", head.start))
    }

    pub(super) fn parse_create_live_table(&mut self, head: CreateHead) -> Result<Statement> {
        self.parse_if_not_exists()?;
        self.parse_maybe_dashed_path_expression()?;
        self.parse_optional_table_element_list()?;
        self.parse_default_collate_clause()?;
        self.parse_optional_partition_and_cluster_by()?;
        self.parse_optional_with_connection_clause()?;
        self.parse_optional_options_list()?;
        self.parse_after(kw::AS, Self::parse_query_after_as)?;
        if let Some(scope_span) = head.scope_span {
            return Err(self.error(
                scope_span,
                "TEMP, TEMPORARY, PUBLIC, or PRIVATE modifiers are not supported for LIVE TABLE",
            ));
        }
        Ok(self.not_supported("CreateLiveTableStatement", head.start))
    }

    /// Parses what follows `CREATE PROPERTY GRAPH TYPE`.
    pub(super) fn parse_create_property_graph_type(
        &mut self,
        head: CreateHead,
    ) -> Result<Statement> {
        self.parse_if_not_exists()?;
        self.parse_path_expression()?;
        self.expect_after_path(kw::NODE)?;
        self.expect(kw::TYPES)?;
        self.parse_graph_element_types()?;
        self.parse_after(kw::EDGE, |p| {
            p.expect(kw::TYPES)?;
            p.parse_graph_element_types()
        })?;
        self.parse_optional_options_list()?;
        Ok(self.not_supported("CreatePropertyGraphTypeStatement", head.start))
    }

    fn parse_graph_element_types(&mut self) -> Result<()> {
        self.expect(TokenKind::LParen)?;
        if !self.at(TokenKind::RParen) {
            self.comma_separated_with_trailing_comma(Self::parse_graph_element_type, |p| {
                !p.at(TokenKind::RParen)
            })?;
        }
        self.expect_list_close(TokenKind::RParen)?;
        Ok(())
    }

    fn parse_graph_element_type(&mut self) -> Result<()> {
        self.parse_identifier()?;
        self.parse_after(kw::FROM, Self::parse_identifier)?;
        self.parse_after(kw::TO, Self::parse_identifier)?;
        self.parse_optional_options_list()?;
        self.parse_after(kw::PROPERTIES, |p| {
            p.comma_list_in_parens(|p| {
                p.parse_identifier()?;
                p.parse_type()?;
                p.parse_optional_options_list()
            })
        })?;
        Ok(())
    }

    pub(super) fn parse_alter_row_access_policy(&mut self, start: Span) -> Result<Statement> {
        self.parse_existing_row_access_policy()?;
        self.comma_separated(Self::parse_row_access_policy_alter_action)?;
        Ok(self.not_supported("AlterRowAccessPolicyStatement", start))
    }

    pub(super) fn parse_alter_all_row_access_policies(&mut self, start: Span) -> Result<Statement> {
        self.expect_all(&[kw::ALL, kw::ROW, kw::ACCESS, kw::POLICIES, kw::ON])?;
        self.parse_path_expression()?;
        self.parse_row_access_policy_alter_action()?;
        Ok(self.not_supported("AlterAllRowAccessPoliciesStatement", start))
    }

    fn parse_row_access_policy_alter_action(&mut self) -> Result<()> {
        match self.kind().keyword() {
            Some(kw::GRANT) => self.parse_grant_to_clause().map(drop),
            Some(kw::FILTER) => self.parse_filter_using_clause().map(drop),
            Some(kw::REVOKE) => {
                self.expect_all(&[kw::REVOKE, kw::FROM])?;
                if self.eat(kw::ALL) {
                    return Ok(());
                }
                if !self.at(TokenKind::LParen) {
                    return Err(self.expected_one_of(&["(", "ALL"]));
                }
                self.parenthesized(Self::parse_grantee_list).map(drop)
            }
            Some(kw::RENAME) => {
                self.expect_all(&[kw::RENAME, kw::TO])?;
                self.parse_identifier().map(drop)
            }
            _ if self.text(self.prev_span()) == "," => {
                Err(self.expected([kw::FILTER, kw::GRANT, kw::RENAME, kw::REVOKE]))
            }
            _ => Err(self.unexpected()),
        }
    }

    pub(super) fn parse_create_privilege_restriction(
        &mut self,
        head: CreateHead,
    ) -> Result<Statement> {
        self.expect_all(&[kw::PRIVILEGE, kw::RESTRICTION])?;
        self.parse_if_not_exists()?;
        self.parse_restricted_privileges()?;
        self.parse_at(kw::RESTRICT, Self::parse_restrict_to_clause)?;
        Ok(self.not_supported("CreatePrivilegeRestrictionStatement", head.start))
    }

    pub(super) fn parse_alter_privilege_restriction(&mut self, start: Span) -> Result<Statement> {
        self.expect_all(&[kw::PRIVILEGE, kw::RESTRICTION])?;
        self.parse_if_exists()?;
        self.parse_restricted_privileges()?;
        self.comma_separated(Self::parse_privilege_restriction_alter_action)?;
        Ok(self.not_supported("AlterPrivilegeRestrictionStatement", start))
    }

    pub(super) fn parse_drop_privilege_restriction(&mut self, start: Span) -> Result<Statement> {
        self.expect_all(&[kw::PRIVILEGE, kw::RESTRICTION])?;
        self.parse_if_exists()?;
        self.parse_restricted_privileges()?;
        Ok(self.not_supported("DropPrivilegeRestrictionStatement", start))
    }

    /// Parses `ON privileges ON object_type name`.
    fn parse_restricted_privileges(&mut self) -> Result<()> {
        self.expect(kw::ON)?;
        self.parse_privilege_list()?;
        self.expect(kw::ON)?;
        self.parse_identifier()?;
        self.parse_path_expression()?;
        Ok(())
    }

    fn parse_privilege_restriction_alter_action(&mut self) -> Result<()> {
        if self.at(kw::RESTRICT) {
            return self.parse_restrict_to_clause();
        }
        if self.eat(kw::ADD) {
            self.parse_if_not_exists()?;
        } else if self.eat(kw::REMOVE) {
            self.parse_if_exists()?;
        } else {
            return Err(self.expected([kw::ADD, kw::REMOVE, kw::RESTRICT]));
        }
        self.parse_restrictees()
    }

    fn parse_restrict_to_clause(&mut self) -> Result<()> {
        self.expect_all(&[kw::RESTRICT, kw::TO])?;
        self.parse_restrictees()
    }

    fn parse_restrictees(&mut self) -> Result<()> {
        self.parenthesized(|p| {
            if p.at(TokenKind::RParen) {
                return Ok(());
            }
            if !p.at_string_literal_or_parameter() {
                return Err(p.unexpected());
            }
            p.parse_grantee_list().map(drop)
        })?;
        Ok(())
    }
}

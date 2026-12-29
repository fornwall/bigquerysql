//! Statements GoogleSQL has and BigQuery lacks, read for the syntax errors in them alone.

use super::Parser;
use super::create::CreateHead;
use crate::ast::*;
use crate::error::Span;
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;

impl Parser<'_> {
    /// The statement from `start` up to the cursor, which GoogleSQL calls `name`.
    pub(super) fn not_supported(&self, name: &'static str, start: Span) -> Statement {
        let span = start.to(self.prev_span());
        NotSupportedStatement { name, span }.into()
    }

    pub(super) fn parse_start_batch(&mut self) -> Statement {
        let start = self.bump();
        self.bump();
        self.at_identifier().then(|| self.parse_identifier());
        self.not_supported("StartBatchStatement", start)
    }

    pub(super) fn parse_abort_batch(&mut self) -> Statement {
        let start = self.bump();
        self.expect(kw::BATCH);
        self.not_supported("AbortBatchStatement", start)
    }

    /// Parses `RUN BATCH`, or `RUN` of a script or path.
    pub(super) fn parse_run(&mut self) -> Statement {
        let start = self.bump();
        if self.eat(kw::BATCH) {
            return self.not_supported("RunBatchStatement", start);
        }
        if self.at(TokenKind::StringLiteral) {
            self.parse_string_literal();
            self.at(TokenKind::LParen).then(|| self.parse_run_args());
        } else {
            self.parse_path_expression();
            self.require_after_path(TokenKind::LParen);
            self.parse_run_args();
        }
        self.fail_unprefixed(start, "RUN statement is not supported.");
        self.no_statement()
    }

    fn parse_run_args(&mut self) {
        self.expect(TokenKind::LParen);
        if !self.at(TokenKind::RParen) {
            let argument = |p: &mut Self| {
                p.parse_identifier();
                p.expect([TokenKind::Eq, TokenKind::FatArrow]);
                p.expect_string_literal();
            };
            self.comma_separated_with_trailing_comma(argument, |p| !p.at(TokenKind::RParen));
        }
        self.expect(TokenKind::RParen);
    }

    pub(super) fn parse_describe(&mut self) -> Statement {
        let start = self.bump();
        if self.at_identifier() && (self.identifier_at(1) || self.at_nth(1, TokenKind::Slash)) {
            self.parse_identifier();
        }
        self.parse_maybe_dashed_path_expression();
        self.eat(kw::FROM)
            .then(|| self.parse_maybe_dashed_path_expression());
        self.reject_statement_pipe_suffix(self.not_supported("DescribeStatement", start))
    }

    pub(super) fn parse_show(&mut self) -> Statement {
        let start = self.bump();
        if self.eat_pair(kw::MATERIALIZED, kw::VIEWS).is_none() {
            self.parse_identifier();
        }
        self.eat(kw::FROM)
            .then(|| self.parse_maybe_dashed_path_expression());
        self.eat(kw::LIKE).then(|| self.expect_string_literal());
        self.reject_statement_pipe_suffix(self.not_supported("ShowStatement", start))
    }

    pub(super) fn parse_import(&mut self) -> Statement {
        let start = self.bump();
        self.expect([kw::MODULE, kw::PROTO]);
        if self.at(TokenKind::StringLiteral) {
            self.parse_string_literal();
        } else {
            self.parse_path_expression();
        }
        self.eat([kw::AS, kw::INTO])
            .then(|| self.parse_identifier());
        self.parse_optional_options_list();
        self.not_supported("ImportStatement", start)
    }

    pub(super) fn parse_module(&mut self) -> Statement {
        let start = self.bump();
        self.parse_path_expression();
        self.parse_optional_options_list();
        self.not_supported("ModuleStatement", start)
    }

    /// Parses `DEFINE TABLE`, or fails on `DEFINE MACRO`.
    pub(super) fn parse_define(&mut self) -> Statement {
        let start = self.bump();
        if self.eat([kw::PUBLIC, kw::PRIVATE]) && !self.at(kw::MACRO) {
            self.fail_expected(kw::MACRO);
        }
        if self.at(kw::MACRO) {
            self.fail(
                start,
                "DEFINE MACRO statements are not supported because macro expansions are disabled",
            );
        }
        if !self.eat(kw::TABLE) {
            self.fail_expected([kw::MACRO, kw::TABLE]);
        }
        self.parse_path_expression();
        self.require_after_path(TokenKind::LParen);
        self.parse_options_list();
        self.not_supported("DefineTableStatement", start)
    }

    pub(super) fn parse_rename(&mut self) -> Statement {
        let start = self.bump();
        self.parse_identifier();
        self.parse_path_expression();
        self.expect_after_path(kw::TO);
        self.parse_path_expression();
        self.not_supported("RenameStatement", start)
    }

    pub(super) fn parse_analyze(&mut self) -> Statement {
        let start = self.bump();
        self.parse_optional_options_list();
        self.at_identifier().then(|| {
            self.comma_separated(|p| {
                p.parse_maybe_dashed_path_expression();
                p.at(TokenKind::LParen).then(|| p.parse_column_list())
            })
        });
        self.not_supported("AnalyzeStatement", start)
    }

    pub(super) fn parse_explain(&mut self) -> Statement {
        let explain_at = self.mark();
        let start = self.bump();
        if self.valid_previous_token_to_sql_statement(explain_at) {
            self.override_lookback(explain_at);
        } else {
            self.statement_start_unknown_to_lexer = Some(self.mark());
        }
        self.recurse(Self::parse_statement);
        self.not_supported("ExplainStatement", start)
    }

    pub(super) fn parse_clone_data(&mut self) -> Statement {
        let start = self.bump();
        self.expect_all(&[kw::DATA, kw::INTO]);
        self.parse_maybe_dashed_path_expression();
        self.expect(kw::FROM);
        self.parse_clone_data_source();
        while self.eat_all(&[kw::UNION, kw::ALL]) {
            self.parse_clone_data_source();
        }
        self.not_supported("CloneDataStatement", start)
    }

    pub(super) fn parse_create_database(&mut self, head: CreateHead) -> Statement {
        self.parse_path_expression();
        self.parse_optional_options_list();
        self.not_supported("CreateDatabaseStatement", head.start)
    }

    pub(super) fn parse_create_sequence(&mut self, head: CreateHead) -> Statement {
        self.parse_if_not_exists();
        self.parse_path_expression();
        self.parse_optional_options_list();
        self.not_supported("CreateSequenceStatement", head.start)
    }

    pub(super) fn parse_create_constant(&mut self, head: CreateHead) -> Statement {
        self.parse_if_not_exists();
        self.parse_path_expression();
        self.expect_after_path(TokenKind::Eq);
        self.parse_expr(0);
        self.not_supported("CreateConstantStatement", head.start)
    }

    pub(super) fn parse_create_live_table(&mut self, head: CreateHead) -> Statement {
        self.parse_if_not_exists();
        self.parse_maybe_dashed_path_expression();
        self.parse_optional_table_element_list();
        self.parse_default_collate_clause();
        self.parse_optional_partition_and_cluster_by();
        self.parse_optional_with_connection_clause();
        self.parse_optional_options_list();
        self.eat(kw::AS).then(|| self.parse_query_after_as());
        if let Some(scope_span) = head.scope_span {
            self.fail(
                scope_span,
                "TEMP, TEMPORARY, PUBLIC, or PRIVATE modifiers are not supported for LIVE TABLE",
            );
        }
        self.not_supported("CreateLiveTableStatement", head.start)
    }

    /// Parses what follows `CREATE PROPERTY GRAPH TYPE`.
    pub(super) fn parse_create_property_graph_type(&mut self, head: CreateHead) -> Statement {
        self.parse_if_not_exists();
        self.parse_path_expression();
        self.expect_after_path(kw::NODE);
        self.expect(kw::TYPES);
        self.parse_graph_element_types();
        self.eat(kw::EDGE).then(|| {
            self.expect(kw::TYPES);
            self.parse_graph_element_types();
        });
        self.parse_optional_options_list();
        self.not_supported("CreatePropertyGraphTypeStatement", head.start)
    }

    fn parse_graph_element_types(&mut self) {
        self.expect(TokenKind::LParen);
        if !self.at(TokenKind::RParen) {
            self.comma_separated_with_trailing_comma(Self::parse_graph_element_type, |p| {
                !p.at(TokenKind::RParen)
            });
        }
        self.expect_list_close(TokenKind::RParen);
    }

    fn parse_graph_element_type(&mut self) {
        self.parse_identifier();
        self.eat(kw::FROM).then(|| self.parse_identifier());
        self.eat(kw::TO).then(|| self.parse_identifier());
        self.parse_optional_options_list();
        self.eat(kw::PROPERTIES).then(|| {
            self.comma_list_in_parens(|p| {
                p.parse_identifier();
                p.parse_type();
                p.parse_optional_options_list()
            })
        });
    }

    pub(super) fn parse_alter_row_access_policy(&mut self, start: Span) -> Statement {
        self.parse_existing_row_access_policy();
        self.comma_separated(Self::parse_row_access_policy_alter_action);
        self.not_supported("AlterRowAccessPolicyStatement", start)
    }

    pub(super) fn parse_alter_all_row_access_policies(&mut self, start: Span) -> Statement {
        self.expect_all(&[kw::ALL, kw::ROW, kw::ACCESS, kw::POLICIES, kw::ON]);
        self.parse_path_expression();
        self.parse_row_access_policy_alter_action();
        self.not_supported("AlterAllRowAccessPoliciesStatement", start)
    }

    fn parse_row_access_policy_alter_action(&mut self) {
        match self.kind().keyword() {
            Some(kw::GRANT) => {
                self.parse_grant_to_clause();
            }
            Some(kw::FILTER) => {
                self.parse_filter_using_clause();
            }
            Some(kw::REVOKE) => {
                self.expect_all(&[kw::REVOKE, kw::FROM]);
                if self.eat(kw::ALL) {
                    return;
                }
                if !self.at(TokenKind::LParen) {
                    self.fail_expected_one_of(&["(", "ALL"]);
                }
                self.parenthesized(Self::parse_grantee_list);
            }
            Some(kw::RENAME) => {
                self.expect_all(&[kw::RENAME, kw::TO]);
                self.parse_identifier();
            }
            _ if self.text(self.prev_span()) == "," => {
                self.fail_expected([kw::FILTER, kw::GRANT, kw::RENAME, kw::REVOKE]);
            }
            _ => self.fail_unexpected(),
        }
    }

    pub(super) fn parse_create_privilege_restriction(&mut self, head: CreateHead) -> Statement {
        self.expect_all(&[kw::PRIVILEGE, kw::RESTRICTION]);
        self.parse_if_not_exists();
        self.parse_restricted_privileges();
        self.at(kw::RESTRICT)
            .then(|| self.parse_restrict_to_clause());
        self.not_supported("CreatePrivilegeRestrictionStatement", head.start)
    }

    pub(super) fn parse_alter_privilege_restriction(&mut self, start: Span) -> Statement {
        self.expect_all(&[kw::PRIVILEGE, kw::RESTRICTION]);
        self.parse_if_exists();
        self.parse_restricted_privileges();
        self.comma_separated(Self::parse_privilege_restriction_alter_action);
        self.not_supported("AlterPrivilegeRestrictionStatement", start)
    }

    pub(super) fn parse_drop_privilege_restriction(&mut self, start: Span) -> Statement {
        self.expect_all(&[kw::PRIVILEGE, kw::RESTRICTION]);
        self.parse_if_exists();
        self.parse_restricted_privileges();
        self.not_supported("DropPrivilegeRestrictionStatement", start)
    }

    /// Parses `ON privileges ON object_type name`.
    fn parse_restricted_privileges(&mut self) {
        self.expect(kw::ON);
        self.parse_privilege_list();
        self.expect(kw::ON);
        self.parse_identifier();
        self.parse_path_expression();
    }

    fn parse_privilege_restriction_alter_action(&mut self) {
        if self.at(kw::RESTRICT) {
            return self.parse_restrict_to_clause();
        }
        if self.eat(kw::ADD) {
            self.parse_if_not_exists();
        } else if self.eat(kw::REMOVE) {
            self.parse_if_exists();
        } else {
            self.fail_expected([kw::ADD, kw::REMOVE, kw::RESTRICT]);
        }
        self.parse_restrictees();
    }

    fn parse_restrict_to_clause(&mut self) {
        self.expect_all(&[kw::RESTRICT, kw::TO]);
        self.parse_restrictees();
    }

    fn parse_restrictees(&mut self) {
        self.parenthesized(|p| {
            if p.at(TokenKind::RParen) {
                return;
            }
            if !p.at_string_literal_or_parameter() {
                p.fail_unexpected();
            }
            p.parse_grantee_list();
        });
    }
}

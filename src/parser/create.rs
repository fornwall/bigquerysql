use super::Parser;
use crate::ast::*;
use crate::bigquery::entity::Entity;
use crate::error::{Result, Span};
use crate::lexer::keyword::{Keyword, kw};
use crate::lexer::token::TokenKind;

impl Parser<'_> {
    pub(super) fn parse_replaceable_named_object(
        &mut self,
        start: Span,
    ) -> Result<(bool, PathExpression, Option<OptionsList>, Span)> {
        let is_if_not_exists = self.parse_if_not_exists()?;
        let name = self.parse_path_expression()?;
        let options = self.parse_optional_options_list()?;
        Ok((is_if_not_exists, name, options, start.to(self.prev_span())))
    }

    pub(super) fn parse_create_statement(&mut self) -> Result<Statement> {
        let (start, is_or_replace, scope, scope_span) = self.parse_create_head()?;

        if self.at(kw::EXTERNAL) {
            if self.at_nth(1, kw::TABLE) && self.at_nth(2, kw::FUNCTION) {
                return Err(self.error(
                    self.span(),
                    "CREATE EXTERNAL TABLE FUNCTION is not supported",
                ));
            }
            self.bump();
            if self.eat(kw::TABLE) {
                return self.parse_create_external_table_tail(start, scope, is_or_replace);
            }
            if self.eat(kw::SCHEMA) {
                return self.parse_create_external_schema_tail(start, scope, is_or_replace);
            }
            return Err(self.expected_one_of(&["SCHEMA", "TABLE"]));
        }

        if self.at(kw::RECURSIVE) || self.at(kw::VIEW) {
            return self.parse_create_view_tail(start, ViewKind::View, scope, is_or_replace);
        }
        if self.at(kw::MATERIALIZED) || self.at(kw::APPROX) {
            self.reject_create_scope(scope)?;
            let kind = if self.at(kw::MATERIALIZED) {
                ViewKind::Materialized
            } else {
                ViewKind::Approx
            };
            self.bump();
            return self.parse_create_view_tail(start, kind, scope, is_or_replace);
        }

        if self.eat(kw::FUNCTION) {
            return self.parse_create_function_tail(start, scope, is_or_replace, false);
        }
        if self.eat(kw::AGGREGATE) {
            self.expect(kw::FUNCTION)?;
            return self.parse_create_function_tail(start, scope, is_or_replace, true);
        }

        if self.eat(kw::PROCEDURE) {
            return self.parse_create_procedure_tail(start, scope, is_or_replace);
        }

        if self.eat(kw::MODEL) {
            return self.parse_create_model_tail(start, scope, is_or_replace);
        }

        if self.eat(kw::LIVE) {
            self.expect(kw::TABLE)?;
            return self.parse_create_live_table_tail(start, scope_span, is_or_replace);
        }

        if self.eat(kw::CONSTANT) {
            return self.parse_create_constant_tail(start, scope, is_or_replace);
        }

        if self.at(kw::ROW) {
            self.reject_create_scope(scope)?;
            return self.parse_create_row_access_policy_tail(start, is_or_replace);
        }

        if self.at_create_index_head() {
            self.reject_create_scope(scope)?;
            return self.parse_create_index_tail(start, is_or_replace);
        }

        if self.at(kw::SCHEMA) || self.at(kw::SEQUENCE) {
            self.reject_create_scope(scope)?;
            let is_schema = self.at(kw::SCHEMA);
            self.bump();
            return if is_schema {
                self.parse_create_schema_tail(start, is_or_replace)
            } else {
                self.parse_create_sequence_tail(start, is_or_replace)
            };
        }
        if self.at(kw::DATABASE) {
            self.reject_create_scope(scope)?;
            if is_or_replace {
                return Err(self.unexpected());
            }
            self.bump();
            return self.parse_create_database_tail(start);
        }
        if self.at(kw::CONNECTION) {
            self.reject_create_scope(scope)?;
            self.bump();
            return self.parse_create_connection_tail(start, is_or_replace);
        }

        if self.at(kw::LOCALITY) {
            return self.parse_create_locality_group(scope, is_or_replace);
        }
        if self.at(kw::PRIVILEGE) {
            self.reject_create_scope(scope)?;
            return self.parse_create_privilege_restriction_tail(start, is_or_replace);
        }
        if self.at(kw::PROPERTY) {
            return self.parse_create_property_graph_tail(start, scope, is_or_replace);
        }
        if self.at(kw::SNAPSHOT) {
            self.reject_create_scope(scope)?;
            self.bump();
            return self.parse_create_snapshot_tail(start, is_or_replace);
        }

        if !self.at(kw::TABLE) {
            if self.at_generic_entity_type() {
                if scope != CreateScope::Default
                    && Entity::of(self.text(self.span()))
                        .is_some_and(|entity| !entity.create_parses_a_scope())
                {
                    return Err(self.unexpected());
                }
                return self.parse_create_entity_tail(start, scope, is_or_replace);
            }
            return Err(self.unexpected());
        }
        self.bump();

        if self.eat(kw::FUNCTION) {
            return self.parse_create_table_function_tail(start, scope, is_or_replace);
        }

        self.parse_create_table_tail(start, scope, is_or_replace)
    }

    pub(super) fn parse_create_head(&mut self) -> Result<(Span, bool, CreateScope, Option<Span>)> {
        let start = self.expect(kw::CREATE)?;
        let is_or_replace = if self.eat(kw::OR) {
            self.expect(kw::REPLACE)?;
            true
        } else {
            false
        };
        let (scope, scope_span) = if self.at(kw::TEMP) || self.at(kw::TEMPORARY) {
            (CreateScope::Temporary, Some(self.bump()))
        } else if self.at(kw::PUBLIC) {
            (CreateScope::Public, Some(self.bump()))
        } else if self.at(kw::PRIVATE) {
            (CreateScope::Private, Some(self.bump()))
        } else {
            (CreateScope::Default, None)
        };
        Ok((start, is_or_replace, scope, scope_span))
    }

    fn parse_create_locality_group(
        &mut self,
        scope: CreateScope,
        is_or_replace: bool,
    ) -> Result<Statement> {
        self.reject_create_scope(scope)?;
        if is_or_replace {
            return Err(self.unexpected());
        }
        let locality = self.bump();
        self.expect(kw::GROUP)?;
        self.parse_path_expression()?;
        self.parse_optional_options_list()?;
        Err(self.error_unprefixed(locality, "CREATE LOCALITY GROUP is not supported"))
    }

    fn reject_create_scope(&self, scope: CreateScope) -> Result<()> {
        if scope == CreateScope::Default {
            return Ok(());
        }
        Err(self.unexpected())
    }

    pub(super) fn parse_create_schema_tail(
        &mut self,
        start: Span,
        is_or_replace: bool,
    ) -> Result<Statement> {
        let is_if_not_exists = self.parse_if_not_exists()?;
        let name = self.parse_path_expression()?;
        let collate = self.parse_default_collate_clause()?;
        let options = self.parse_optional_options_list()?;

        let span = start.to(self.prev_span());
        Ok(CreateSchemaStatement {
            name,
            collate,
            options,
            is_or_replace,
            is_if_not_exists,
            span,
        }
        .into())
    }

    pub(super) fn parse_create_external_schema_tail(
        &mut self,
        start: Span,
        scope: CreateScope,
        is_or_replace: bool,
    ) -> Result<Statement> {
        let is_if_not_exists = self.parse_if_not_exists()?;
        let name = self.parse_path_expression()?;

        let with_connection = self.parse_optional_with_connection_clause()?;

        let Some(options) = self.parse_optional_options_list()? else {
            return Err(self.expected(kw::OPTIONS));
        };

        let span = start.to(options.span);
        Ok(CreateExternalSchemaStatement {
            name,
            with_connection,
            options,
            scope,
            is_or_replace,
            is_if_not_exists,
            span,
        }
        .into())
    }

    pub(super) fn parse_create_database_tail(&mut self, start: Span) -> Result<Statement> {
        let name = self.parse_path_expression()?;
        let options = self.parse_optional_options_list()?;

        let span = start.to(self.prev_span());
        Ok(CreateDatabaseStatement {
            name,
            options,
            span,
        }
        .into())
    }

    pub(super) fn parse_create_sequence_tail(
        &mut self,
        start: Span,
        is_or_replace: bool,
    ) -> Result<Statement> {
        let (is_if_not_exists, name, options, span) = self.parse_replaceable_named_object(start)?;
        Ok(CreateSequenceStatement {
            name,
            options,
            is_or_replace,
            is_if_not_exists,
            span,
        }
        .into())
    }

    pub(super) fn parse_create_constant_tail(
        &mut self,
        start: Span,
        scope: CreateScope,
        is_or_replace: bool,
    ) -> Result<Statement> {
        let is_if_not_exists = self.parse_if_not_exists()?;
        let name = self.parse_path_expression()?;

        if !self.eat(TokenKind::Eq) {
            return Err(self.expected_one_of(&[".", "="]));
        }

        let value = self.parse_expr(0)?;

        let span = start.to(value.span());
        Ok(CreateConstantStatement {
            name,
            value,
            scope,
            is_or_replace,
            is_if_not_exists,
            span,
        }
        .into())
    }

    pub(super) fn parse_security_clause(&mut self, prefix: Keyword) -> Result<SqlSecurity> {
        if !self.eat(prefix) {
            return Ok(SqlSecurity::Unspecified);
        }
        self.expect(kw::SECURITY)?;
        if self.eat(kw::INVOKER) {
            return Ok(SqlSecurity::Invoker);
        }
        if self.eat(kw::DEFINER) {
            return Ok(SqlSecurity::Definer);
        }
        Err(self.expected_one_of(&["DEFINER", "INVOKER"]))
    }

    pub(super) fn parse_if_exists(&mut self) -> Result<bool> {
        if !self.eat(kw::IF) {
            return Ok(false);
        }
        self.expect(kw::EXISTS)?;
        Ok(true)
    }

    pub(super) fn parse_if_not_exists(&mut self) -> Result<bool> {
        if !self.eat(kw::IF) {
            return Ok(false);
        }
        self.expect(kw::NOT)?;
        self.expect(kw::EXISTS)?;
        Ok(true)
    }
}

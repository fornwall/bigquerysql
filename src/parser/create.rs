use super::Parser;
use crate::ast::*;
use crate::bigquery::entity::Entity;
use crate::error::{Result, Span};
use crate::lexer::keyword::{Keyword, kw};
use crate::lexer::token::TokenKind;

/// `CREATE [OR REPLACE] [TEMP | TEMPORARY | PUBLIC | PRIVATE]`, which starts every `CREATE`
/// statement.
#[derive(Clone, Copy)]
pub(super) struct CreateHead {
    pub start: Span,
    pub is_or_replace: bool,
    pub scope: CreateScope,
    pub scope_span: Option<Span>,
}

impl Parser<'_> {
    pub(super) fn parse_create_statement(&mut self) -> Result<Statement> {
        let head = self.parse_create_head()?;
        let object = self.span();
        match self.kind().keyword() {
            Some(kw::EXTERNAL) => {
                if self.at_nth(1, kw::TABLE) && self.at_nth(2, kw::FUNCTION) {
                    return Err(
                        self.error(object, "CREATE EXTERNAL TABLE FUNCTION is not supported")
                    );
                }
                self.bump();
                if self.eat(kw::TABLE) {
                    self.parse_create_external_table(head)
                } else if self.eat(kw::SCHEMA) {
                    self.parse_create_external_schema(head)
                } else {
                    Err(self.expected([kw::SCHEMA, kw::TABLE]))
                }
            }
            Some(kw::RECURSIVE | kw::VIEW) => self.parse_create_view(head, ViewKind::View),
            Some(kw::MATERIALIZED) => {
                self.reject_create_scope(head)?;
                self.bump();
                self.parse_create_view(head, ViewKind::Materialized)
            }
            Some(kw::APPROX) => {
                self.reject_create_scope(head)?;
                self.bump();
                self.parse_create_view(head, ViewKind::Approx)
            }
            Some(kw::FUNCTION) => {
                self.bump();
                self.parse_create_function(head, false)
            }
            Some(kw::AGGREGATE) => {
                self.bump();
                self.expect(kw::FUNCTION)?;
                self.parse_create_function(head, true)
            }
            Some(kw::PROCEDURE) => {
                self.bump();
                self.parse_create_procedure(head)
            }
            Some(kw::MODEL) => {
                self.bump();
                self.parse_create_model(head)
            }
            Some(kw::LIVE) => {
                self.bump();
                self.expect(kw::TABLE)?;
                self.parse_create_live_table(head)
            }
            Some(kw::CONSTANT) => {
                self.bump();
                self.parse_create_constant(head)
            }
            Some(kw::ROW) => {
                self.reject_create_scope(head)?;
                self.parse_create_row_access_policy(head)
            }
            Some(kw::UNIQUE | kw::NULL_FILTERED | kw::SEARCH | kw::VECTOR | kw::AI | kw::INDEX) => {
                self.reject_create_scope(head)?;
                self.parse_create_index(head)
            }
            Some(kw::SCHEMA) => {
                self.reject_create_scope(head)?;
                self.bump();
                self.parse_create_schema(head)
            }
            Some(kw::SEQUENCE) => {
                self.reject_create_scope(head)?;
                self.bump();
                self.parse_create_sequence(head)
            }
            Some(kw::DATABASE) => {
                self.reject_create_scope(head)?;
                self.reject_or_replace(head)?;
                self.bump();
                self.parse_create_database(head)
            }
            Some(kw::CONNECTION) => {
                self.reject_create_scope(head)?;
                self.bump();
                self.parse_create_connection(head)
            }
            Some(kw::LOCALITY) => {
                self.reject_create_scope(head)?;
                self.reject_or_replace(head)?;
                self.bump();
                self.expect(kw::GROUP)?;
                self.parse_path_expression()?;
                self.parse_optional_options_list()?;
                Err(self.error_unprefixed(object, "CREATE LOCALITY GROUP is not supported"))
            }
            Some(kw::PRIVILEGE) => {
                self.reject_create_scope(head)?;
                self.parse_create_privilege_restriction(head)
            }
            Some(kw::PROPERTY) => self.parse_create_property_graph(head),
            Some(kw::SNAPSHOT) => {
                self.reject_create_scope(head)?;
                self.bump();
                self.parse_create_snapshot(head)
            }
            Some(kw::TABLE) => {
                self.bump();
                if self.eat(kw::FUNCTION) {
                    self.parse_create_table_function(head)
                } else {
                    self.parse_create_table(head)
                }
            }
            _ if self.at_generic_entity_type() => {
                if Entity::of(self.text(object)).is_some_and(Entity::has_own_grammar) {
                    self.reject_create_scope(head)?;
                }
                self.parse_create_entity(head)
            }
            _ => Err(self.unexpected()),
        }
    }

    pub(super) fn parse_create_head(&mut self) -> Result<CreateHead> {
        let start = self.expect(kw::CREATE)?;
        let is_or_replace = self.eat(kw::OR);
        if is_or_replace {
            self.expect(kw::REPLACE)?;
        }
        let scope = self.eat_choice(&[
            (kw::TEMP, CreateScope::Temporary),
            (kw::TEMPORARY, CreateScope::Temporary),
            (kw::PUBLIC, CreateScope::Public),
            (kw::PRIVATE, CreateScope::Private),
        ]);
        Ok(CreateHead {
            start,
            is_or_replace,
            scope: scope.unwrap_or(CreateScope::Default),
            scope_span: scope.map(|_| self.prev_span()),
        })
    }

    fn reject_create_scope(&self, head: CreateHead) -> Result<()> {
        if head.scope == CreateScope::Default {
            return Ok(());
        }
        Err(self.unexpected())
    }

    fn reject_or_replace(&self, head: CreateHead) -> Result<()> {
        if !head.is_or_replace {
            return Ok(());
        }
        Err(self.unexpected())
    }

    fn parse_create_schema(&mut self, head: CreateHead) -> Result<Statement> {
        Ok(CreateSchemaStatement {
            is_or_replace: head.is_or_replace,
            is_if_not_exists: self.parse_if_not_exists()?,
            name: self.parse_path_expression()?,
            collate: self.parse_default_collate_clause()?,
            options: self.parse_optional_options_list()?,
            span: head.start.to(self.prev_span()),
        }
        .into())
    }

    fn parse_create_external_schema(&mut self, head: CreateHead) -> Result<Statement> {
        Ok(CreateExternalSchemaStatement {
            scope: head.scope,
            is_or_replace: head.is_or_replace,
            is_if_not_exists: self.parse_if_not_exists()?,
            name: self.parse_path_expression()?,
            with_connection: self.parse_optional_with_connection_clause()?,
            options: {
                self.expect(kw::OPTIONS)?;
                self.parse_options_list()?
            },
            span: head.start.to(self.prev_span()),
        }
        .into())
    }

    fn parse_create_database(&mut self, head: CreateHead) -> Result<Statement> {
        Ok(CreateDatabaseStatement {
            name: self.parse_path_expression()?,
            options: self.parse_optional_options_list()?,
            span: head.start.to(self.prev_span()),
        }
        .into())
    }

    fn parse_create_sequence(&mut self, head: CreateHead) -> Result<Statement> {
        Ok(CreateSequenceStatement {
            is_or_replace: head.is_or_replace,
            is_if_not_exists: self.parse_if_not_exists()?,
            name: self.parse_path_expression()?,
            options: self.parse_optional_options_list()?,
            span: head.start.to(self.prev_span()),
        }
        .into())
    }

    fn parse_create_connection(&mut self, head: CreateHead) -> Result<Statement> {
        Ok(CreateConnectionStatement {
            is_or_replace: head.is_or_replace,
            is_if_not_exists: self.parse_if_not_exists()?,
            name: self.parse_path_expression()?,
            options: self.parse_optional_options_list()?,
            span: head.start.to(self.prev_span()),
        }
        .into())
    }

    fn parse_create_constant(&mut self, head: CreateHead) -> Result<Statement> {
        Ok(CreateConstantStatement {
            scope: head.scope,
            is_or_replace: head.is_or_replace,
            is_if_not_exists: self.parse_if_not_exists()?,
            name: self.parse_path_expression()?,
            value: {
                self.expect_after_path(TokenKind::Eq)?;
                self.parse_expr(0)?
            },
            span: head.start.to(self.prev_span()),
        }
        .into())
    }

    pub(super) fn parse_security_clause(&mut self, prefix: Keyword) -> Result<SqlSecurity> {
        if !self.eat(prefix) {
            return Ok(SqlSecurity::Unspecified);
        }
        self.expect(kw::SECURITY)?;
        self.expect_choice(&[
            (kw::INVOKER, SqlSecurity::Invoker),
            (kw::DEFINER, SqlSecurity::Definer),
        ])
    }

    pub(super) fn parse_if_exists(&mut self) -> Result<bool> {
        let present = self.eat(kw::IF);
        if present {
            self.expect(kw::EXISTS)?;
        }
        Ok(present)
    }

    pub(super) fn parse_if_not_exists(&mut self) -> Result<bool> {
        let present = self.eat(kw::IF);
        if present {
            self.expect_all(&[kw::NOT, kw::EXISTS])?;
        }
        Ok(present)
    }
}

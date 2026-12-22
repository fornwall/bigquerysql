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
        let keyword = self.kind().keyword();
        let takes_scope = matches!(
            keyword,
            Some(
                kw::AGGREGATE
                    | kw::CONSTANT
                    | kw::EXTERNAL
                    | kw::FUNCTION
                    | kw::LIVE
                    | kw::MODEL
                    | kw::PROCEDURE
                    | kw::PROPERTY
                    | kw::RECURSIVE
                    | kw::TABLE
                    | kw::VIEW
            )
        ) || (self.at_generic_entity_type()
            && !Entity::of(self.text(object)).is_some_and(Entity::has_own_grammar));
        let takes_or_replace = !matches!(keyword, Some(kw::DATABASE | kw::LOCALITY));
        if (head.scope != CreateScope::Default && !takes_scope)
            || (head.is_or_replace && !takes_or_replace)
        {
            return Err(self.unexpected());
        }
        let parse_after_keyword: fn(&mut Self, CreateHead) -> Result<Statement> = match keyword {
            Some(kw::EXTERNAL) => {
                if self.at_nth(1, kw::TABLE) && self.at_nth(2, kw::FUNCTION) {
                    return Err(
                        self.error(object, "CREATE EXTERNAL TABLE FUNCTION is not supported")
                    );
                }
                |p, head| {
                    if p.eat(kw::TABLE) {
                        p.parse_create_external_table(head)
                    } else if p.eat(kw::SCHEMA) {
                        p.parse_create_external_schema(head)
                    } else {
                        Err(p.expected([kw::SCHEMA, kw::TABLE]))
                    }
                }
            }
            Some(kw::RECURSIVE | kw::VIEW) => return self.parse_create_view(head, ViewKind::View),
            Some(kw::MATERIALIZED) => |p, head| p.parse_create_view(head, ViewKind::Materialized),
            Some(kw::APPROX) => |p, head| p.parse_create_view(head, ViewKind::Approx),
            Some(kw::FUNCTION) => |p, head| p.parse_create_function(head, false),
            Some(kw::AGGREGATE) => |p, head| {
                p.expect(kw::FUNCTION)?;
                p.parse_create_function(head, true)
            },
            Some(kw::PROCEDURE) => Self::parse_create_procedure,
            Some(kw::MODEL) => Self::parse_create_model,
            Some(kw::LIVE) => |p, head| {
                p.expect(kw::TABLE)?;
                p.parse_create_live_table(head)
            },
            Some(kw::CONSTANT) => Self::parse_create_constant,
            Some(kw::ROW) => return self.parse_create_row_access_policy(head),
            Some(kw::UNIQUE | kw::NULL_FILTERED | kw::SEARCH | kw::VECTOR | kw::AI | kw::INDEX) => {
                return self.parse_create_index(head);
            }
            Some(kw::SCHEMA) => Self::parse_create_schema,
            Some(kw::SEQUENCE) => Self::parse_create_sequence,
            Some(kw::DATABASE) => Self::parse_create_database,
            Some(kw::CONNECTION) => Self::parse_create_connection,
            Some(kw::LOCALITY) => |p, _| {
                let locality = p.prev_span();
                p.expect(kw::GROUP)?;
                p.parse_path_expression()?;
                p.parse_optional_options_list()?;
                Err(p.error_unprefixed(locality, "CREATE LOCALITY GROUP is not supported"))
            },
            Some(kw::PRIVILEGE) => return self.parse_create_privilege_restriction(head),
            Some(kw::PROPERTY) => return self.parse_create_property_graph(head),
            Some(kw::SNAPSHOT) => Self::parse_create_snapshot,
            Some(kw::TABLE) => |p, head| {
                if p.eat(kw::FUNCTION) {
                    p.parse_create_table_function(head)
                } else {
                    p.parse_create_table(head)
                }
            },
            _ if self.at_generic_entity_type() => return self.parse_create_entity(head),
            _ => return Err(self.unexpected()),
        };
        self.bump();
        parse_after_keyword(self, head)
    }

    pub(super) fn parse_create_head(&mut self) -> Result<CreateHead> {
        let start = self.expect(kw::CREATE)?;
        let is_or_replace = self.eat_all(&[kw::OR, kw::REPLACE])?;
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
        self.eat_all(&[kw::IF, kw::EXISTS])
    }

    pub(super) fn parse_if_not_exists(&mut self) -> Result<bool> {
        self.eat_all(&[kw::IF, kw::NOT, kw::EXISTS])
    }
}

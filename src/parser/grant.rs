use super::Parser;
use super::create::CreateHead;
use crate::ast::visit::list_span;
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::{Keyword, kw};
use crate::lexer::token::TokenKind;

impl Parser<'_> {
    pub(super) fn parse_grant_statement(&mut self) -> Result<Statement> {
        Ok(self.parse_privileges_statement(kw::TO)?.into())
    }

    pub(super) fn parse_revoke_statement(&mut self) -> Result<Statement> {
        let revoke = self.parse_privileges_statement(kw::FROM)?;
        Ok(RevokeStatement {
            privileges: revoke.privileges,
            object_type: revoke.object_type,
            target: revoke.target,
            grantees: revoke.grantees,
            span: revoke.span,
        }
        .into())
    }

    /// Parses a `GRANT` or `REVOKE`, whose grantees follow `before_grantees`.
    fn parse_privileges_statement(&mut self, before_grantees: Keyword) -> Result<GrantStatement> {
        let start = self.bump();
        let privileges = self.parse_privileges()?;
        self.expect(kw::ON)?;
        let (object_type, target) = self.parse_grant_object(before_grantees)?;
        Ok(GrantStatement {
            privileges,
            object_type,
            target,
            grantees: self.parse_grantee_list()?,
            span: start.to(self.prev_span()),
        })
    }

    pub(super) fn parse_create_privilege_restriction(
        &mut self,
        head: CreateHead,
    ) -> Result<Statement> {
        self.expect_all(&[kw::PRIVILEGE, kw::RESTRICTION])?;
        let is_if_not_exists = self.parse_if_not_exists()?;
        let (privileges, object_type, name) = self.parse_restricted_privileges()?;
        Ok(CreatePrivilegeRestrictionStatement {
            privileges,
            object_type,
            name,
            restrict_to: self.parse_at(kw::RESTRICT, Self::parse_restrict_to_clause)?,
            is_or_replace: head.is_or_replace,
            is_if_not_exists,
            span: head.start.to(self.prev_span()),
        }
        .into())
    }

    pub(super) fn parse_alter_privilege_restriction(&mut self, start: Span) -> Result<Statement> {
        self.expect_all(&[kw::PRIVILEGE, kw::RESTRICTION])?;
        let is_if_exists = self.parse_if_exists()?;
        let (privileges, object_type, name) = self.parse_restricted_privileges()?;
        Ok(AlterPrivilegeRestrictionStatement {
            privileges,
            object_type,
            name,
            actions: self
                .parse_alter_action_list(Self::parse_privilege_restriction_alter_action)?,
            is_if_exists,
            span: start.to(self.prev_span()),
        }
        .into())
    }

    pub(super) fn parse_drop_privilege_restriction(&mut self, start: Span) -> Result<Statement> {
        self.expect_all(&[kw::PRIVILEGE, kw::RESTRICTION])?;
        let is_if_exists = self.parse_if_exists()?;
        let (privileges, object_type, name) = self.parse_restricted_privileges()?;
        Ok(DropPrivilegeRestrictionStatement {
            privileges,
            object_type,
            name,
            is_if_exists,
            span: start.to(self.prev_span()),
        }
        .into())
    }

    /// Parses `ON privileges ON object_type name`.
    fn parse_restricted_privileges(&mut self) -> Result<(Privileges, Identifier, PathExpression)> {
        self.expect(kw::ON)?;
        let privileges = self.parse_privilege_list()?;
        self.expect(kw::ON)?;
        let object_type = self.parse_identifier()?;
        Ok((privileges, object_type, self.parse_path_expression()?))
    }

    fn parse_privilege_restriction_alter_action(&mut self) -> Result<AlterAction> {
        if self.at(kw::RESTRICT) {
            return self.parse_restrict_to_clause().map(AlterAction::RestrictTo);
        }
        if let Some(start) = self.eat_span(kw::ADD) {
            return Ok(AlterAction::AddToRestricteeList(
                AddToRestricteeListClause {
                    is_if_not_exists: self.parse_if_not_exists()?,
                    restrictees: self.parse_possibly_empty_grantee_list()?,
                    span: start.to(self.prev_span()),
                },
            ));
        }
        if let Some(start) = self.eat_span(kw::REMOVE) {
            return Ok(AlterAction::RemoveFromRestricteeList(
                RemoveFromRestricteeListClause {
                    is_if_exists: self.parse_if_exists()?,
                    restrictees: self.parse_possibly_empty_grantee_list()?,
                    span: start.to(self.prev_span()),
                },
            ));
        }
        Err(self.expected([kw::ADD, kw::REMOVE, kw::RESTRICT]))
    }

    fn parse_restrict_to_clause(&mut self) -> Result<RestrictToClause> {
        let start = self.bump();
        self.expect(kw::TO)?;
        Ok(RestrictToClause {
            restrictees: self.parse_possibly_empty_grantee_list()?,
            span: start.to(self.prev_span()),
        })
    }

    fn parse_possibly_empty_grantee_list(&mut self) -> Result<GranteeList> {
        let (grantees, span) = self.parenthesized(|p| {
            if p.at(TokenKind::RParen) {
                return Ok(Vec::new());
            }
            if !p.at_string_literal_or_parameter() {
                return Err(p.unexpected());
            }
            p.comma_separated(Self::parse_string_literal_or_parameter)
        })?;
        Ok(GranteeList {
            items: grantees,
            span,
        })
    }

    /// Parses the object of a `GRANT` or `REVOKE` and the keyword after it: up to two words
    /// that name its type, and its path.
    fn parse_grant_object(
        &mut self,
        before_grantees: Keyword,
    ) -> Result<(Vec<Identifier>, PathExpression)> {
        let mut object_type = Vec::new();
        let mut name = self.parse_identifier()?;
        while object_type.len() < 2 && !self.at(TokenKind::Dot) && !self.at(before_grantees) {
            if !self.at_identifier() {
                self.require_after_path(before_grantees)?;
            }
            object_type.push(name);
            name = self.parse_identifier()?;
        }
        let target = self.continue_path_expression(name)?;
        self.expect_after_path(before_grantees)?;
        Ok((object_type, target))
    }

    fn parse_privileges(&mut self) -> Result<Privileges> {
        let start = self.span();
        if !self.eat(kw::ALL) {
            return self.parse_privilege_list();
        }
        self.eat(kw::PRIVILEGES);
        Ok(Privileges {
            privileges: Vec::new(),
            span: start.to(self.prev_span()),
        })
    }

    fn parse_privilege_list(&mut self) -> Result<Privileges> {
        let privileges = self.comma_separated(Self::parse_privilege)?;
        let span = list_span(&privileges);
        Ok(Privileges { privileges, span })
    }

    fn parse_privilege(&mut self) -> Result<Privilege> {
        let start = self.span();
        Ok(Privilege {
            action: match self.eat_span(kw::SELECT) {
                Some(span) => self.identifier_from(span),
                None => self.parse_identifier()?,
            },
            paths: self.parse_at(TokenKind::LParen, |p| {
                let (paths, span) = p.comma_list_in_parens(Self::parse_path_expression)?;
                Ok(PathExpressionList { items: paths, span })
            })?,
            span: start.to(self.prev_span()),
        })
    }
}

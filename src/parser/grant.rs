use super::Parser;
use crate::ast::visit::list_span;
use crate::ast::*;
use crate::error::Result;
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

    pub(super) fn parse_privilege_list(&mut self) -> Result<Privileges> {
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
                Ok(p.comma_list_in_parens(Self::parse_path_expression)?.into())
            })?,
            span: start.to(self.prev_span()),
        })
    }
}

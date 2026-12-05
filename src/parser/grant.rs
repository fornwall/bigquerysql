use super::Parser;
use super::list::list_span;
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::{KeywordId, kw};
use crate::lexer::token::TokenKind;
use crate::parser::expected::Expectation;
use crate::parser::list::ListCloser;

impl Parser<'_> {
    fn parse_grant_or_revoke_body(&mut self, terminator: KeywordId) -> Result<GrantStatement> {
        let start = self.bump();
        let privileges = self.parse_privileges()?;
        self.expect_reserved(kw!("on"))?;
        let (object_type, target) = self.parse_grant_object(terminator)?;
        let grantees = self.parse_grantee_list()?;
        let span = start.to(grantees.span);
        Ok(GrantStatement {
            privileges,
            object_type,
            target,
            grantees,
            span,
        })
    }

    pub(super) fn parse_grant_statement(&mut self) -> Result<Statement> {
        Ok(self.parse_grant_or_revoke_body(kw!("to"))?.into())
    }

    pub(super) fn parse_revoke_statement(&mut self) -> Result<Statement> {
        let GrantStatement {
            privileges,
            object_type,
            target,
            grantees,
            span,
        } = self.parse_grant_or_revoke_body(kw!("from"))?;
        Ok(RevokeStatement {
            privileges,
            object_type,
            target,
            grantees,
            span,
        }
        .into())
    }

    fn parse_privilege_restriction_head(
        &mut self,
        existence_guard: fn(&mut Self) -> Result<bool>,
    ) -> Result<(bool, Privileges, Identifier, PathExpression)> {
        self.bump();
        self.expect_unreserved(kw!("restriction"))?;
        let guarded = existence_guard(self)?;
        self.expect_reserved(kw!("on"))?;
        let privileges = self.parse_privilege_list()?;
        self.expect_reserved(kw!("on"))?;
        let object_type = self.parse_identifier()?;
        let name = self.parse_path_expression()?;
        Ok((guarded, privileges, object_type, name))
    }

    pub(super) fn parse_create_privilege_restriction_tail(
        &mut self,
        start: Span,
        is_or_replace: bool,
    ) -> Result<Statement> {
        let (is_if_not_exists, privileges, object_type, name) =
            self.parse_privilege_restriction_head(Self::parse_if_not_exists)?;
        let restrict_to =
            self.parse_at_unreserved(kw!("restrict"), Self::parse_restrict_to_clause)?;
        let span = start.to(restrict_to.as_ref().map_or(name.span, |c| c.span));
        Ok(CreatePrivilegeRestrictionStatement {
            privileges,
            object_type,
            name,
            restrict_to,
            is_or_replace,
            is_if_not_exists,
            span,
        }
        .into())
    }

    pub(super) fn parse_alter_privilege_restriction(&mut self, start: Span) -> Result<Statement> {
        let (is_if_exists, privileges, object_type, name) =
            self.parse_privilege_restriction_head(Self::parse_if_exists)?;
        let actions =
            self.parse_alter_action_list(Self::parse_privilege_restriction_alter_action)?;
        let span = start.to(actions.span);
        Ok(AlterPrivilegeRestrictionStatement {
            privileges,
            object_type,
            name,
            actions,
            is_if_exists,
            span,
        }
        .into())
    }

    pub(super) fn parse_drop_privilege_restriction(&mut self, start: Span) -> Result<Statement> {
        let (is_if_exists, privileges, object_type, name) =
            self.parse_privilege_restriction_head(Self::parse_if_exists)?;
        let span = start.to(name.span);
        Ok(DropPrivilegeRestrictionStatement {
            privileges,
            object_type,
            name,
            is_if_exists,
            span,
        }
        .into())
    }

    fn parse_privilege_restriction_alter_action(&mut self) -> Result<AlterAction> {
        if self.at_unreserved(kw!("restrict")) {
            return self.parse_restrict_to_clause().map(AlterAction::RestrictTo);
        }
        if let Some(start) = self.eat_unreserved_span(kw!("add")) {
            let is_if_not_exists = self.parse_if_not_exists()?;
            let restrictees = self.parse_possibly_empty_grantee_list()?;
            return Ok(AlterAction::AddToRestricteeList(
                AddToRestricteeListClause {
                    is_if_not_exists,
                    span: start.to(restrictees.span),
                    restrictees,
                },
            ));
        }
        if let Some(start) = self.eat_unreserved_span(kw!("remove")) {
            let is_if_exists = self.parse_if_exists()?;
            let restrictees = self.parse_possibly_empty_grantee_list()?;
            return Ok(AlterAction::RemoveFromRestricteeList(
                RemoveFromRestricteeListClause {
                    is_if_exists,
                    span: start.to(restrictees.span),
                    restrictees,
                },
            ));
        }
        Err(self.expected_one_of(&[
            Expectation::Keyword("add"),
            Expectation::Keyword("remove"),
            Expectation::Keyword("restrict"),
        ]))
    }

    fn parse_restrict_to_clause(&mut self) -> Result<RestrictToClause> {
        let start = self.bump();
        self.expect_reserved(kw!("to"))?;
        let restrictees = self.parse_possibly_empty_grantee_list()?;
        Ok(RestrictToClause {
            span: start.to(restrictees.span),
            restrictees,
        })
    }

    fn parse_possibly_empty_grantee_list(&mut self) -> Result<GranteeList> {
        let start = self.expect_token(&TokenKind::LParen)?;
        if self.at_rparen() {
            let end = self.bump();
            return Ok(GranteeList {
                grantees: Vec::new(),
                span: start.to(end),
            });
        }
        if !self.at_string_literal_or_parameter() {
            return Err(self.unexpected());
        }
        let mut grantees = self.parse_grantee_list()?;
        let end = self.expect_token(&TokenKind::RParen)?;
        grantees.span = start.to(end);
        Ok(grantees)
    }

    fn parse_grant_object(
        &mut self,
        terminator: KeywordId,
    ) -> Result<(Vec<Identifier>, PathExpression)> {
        let mut object_type = Vec::new();
        let mut name = self.parse_identifier()?;
        for _ in 0..2 {
            if self.at_token(&TokenKind::Dot) || self.at_reserved(terminator) {
                break;
            }
            if !self.at_identifier() {
                return Err(self.expected_object_continuation(terminator));
            }
            object_type.push(name);
            name = self.parse_identifier()?;
        }
        let target = self.continue_path_expression(name)?;
        if !self.at_reserved(terminator) {
            return Err(self.expected_object_continuation(terminator));
        }
        self.bump();
        Ok((object_type, target))
    }

    fn expected_object_continuation(&self, terminator: KeywordId) -> crate::error::Error {
        self.expected_dot_or(Expectation::Keyword(terminator.as_str()))
    }

    fn parse_privileges(&mut self) -> Result<Privileges> {
        if let Some(start) = self.eat_reserved_span(kw!("all")) {
            let span = if self.at_unreserved(kw!("privileges")) {
                start.to(self.bump())
            } else {
                start
            };
            return Ok(Privileges {
                privileges: Vec::new(),
                span,
            });
        }
        self.parse_privilege_list()
    }

    fn parse_privilege_list(&mut self) -> Result<Privileges> {
        let privileges = self.comma_separated(Self::parse_privilege)?;
        let span = list_span(&privileges, |p| p.span);
        Ok(Privileges { privileges, span })
    }

    fn parse_privilege(&mut self) -> Result<Privilege> {
        let action = self.parse_privilege_name()?;
        let paths = self.parse_if(
            self.at_lparen(),
            Self::parse_path_expression_list_with_parens,
        )?;
        let span = action.span.to_opt(paths.as_ref().map(|paths| paths.span));
        Ok(Privilege {
            action,
            paths,
            span,
        })
    }

    fn parse_privilege_name(&mut self) -> Result<Identifier> {
        if let Some(span) = self.eat_reserved_span(kw!("select")) {
            return Ok(self.identifier_from(span));
        }
        self.parse_identifier()
    }

    fn parse_path_expression_list_with_parens(&mut self) -> Result<PathExpressionList> {
        let start = self.bump();
        let paths = self.comma_separated(Self::parse_path_expression)?;
        let end = self.expect_list_close(ListCloser::Paren)?;
        Ok(PathExpressionList {
            paths,
            span: start.to(end),
        })
    }
}

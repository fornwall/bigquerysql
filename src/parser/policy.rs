use super::Parser;
use super::create::CreateHead;
use super::path::path_of;
use crate::ast::visit::list_span;
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;

impl Parser<'_> {
    pub(super) fn parse_create_row_access_policy(&mut self, head: CreateHead) -> Result<Statement> {
        self.expect(kw::ROW)?;
        let has_access_keyword = self.eat(kw::ACCESS);
        self.expect(kw::POLICY)?;
        let is_if_not_exists = self.parse_if_not_exists()?;
        let name = self.parse_if(self.at_identifier(), Self::parse_identifier)?;
        self.expect(kw::ON)?;
        let target = self.parse_path_expression()?;
        let grant_to = if self.at(kw::GRANT) {
            Some(self.parse_grant_to_clause()?)
        } else if let Some(start) = self.eat_span(kw::TO) {
            let grantees = self.parse_grantee_list()?;
            Some(GrantToClause {
                span: start.to(grantees.span),
                grantees,
                has_grant_keyword_and_parens: false,
            })
        } else if self.at([kw::FILTER, kw::USING]) {
            None
        } else {
            return Err(self.unexpected());
        };
        Ok(CreateRowAccessPolicyStatement {
            name: name.map(path_of),
            target,
            grant_to,
            filter_using: self.parse_filter_using_clause()?,
            has_access_keyword,
            is_or_replace: head.is_or_replace,
            is_if_not_exists,
            span: head.start.to(self.prev_span()),
        }
        .into())
    }

    /// Parses `ROW ACCESS POLICY [IF EXISTS] name ON target`.
    fn parse_existing_row_access_policy(&mut self) -> Result<(bool, Identifier, PathExpression)> {
        self.expect_all(&[kw::ROW, kw::ACCESS, kw::POLICY])?;
        let is_if_exists = self.parse_if_exists()?;
        let name = self.parse_identifier()?;
        self.expect(kw::ON)?;
        Ok((is_if_exists, name, self.parse_path_expression()?))
    }

    pub(super) fn parse_drop_row_access_policy(&mut self, start: Span) -> Result<Statement> {
        let (is_if_exists, name, target) = self.parse_existing_row_access_policy()?;
        Ok(DropRowAccessPolicyStatement {
            name: path_of(name),
            target,
            is_if_exists,
            span: start.to(self.prev_span()),
        }
        .into())
    }

    pub(super) fn parse_drop_all_row_access_policies(&mut self, start: Span) -> Result<Statement> {
        self.expect_all(&[kw::ALL, kw::ROW])?;
        let has_access_keyword = self.eat(kw::ACCESS);
        if has_access_keyword {
            self.expect(kw::POLICIES)?;
        } else if !self.eat(kw::POLICIES) {
            return Err(self.expected([kw::ACCESS, kw::POLICIES]));
        }
        self.expect(kw::ON)?;
        Ok(DropAllRowAccessPoliciesStatement {
            target: self.parse_path_expression()?,
            has_access_keyword,
            span: start.to(self.prev_span()),
        }
        .into())
    }

    pub(super) fn parse_alter_row_access_policy(&mut self, start: Span) -> Result<Statement> {
        let (is_if_exists, name, target) = self.parse_existing_row_access_policy()?;
        Ok(AlterRowAccessPolicyStatement {
            name,
            target,
            actions: self.parse_alter_action_list(Self::parse_row_access_policy_alter_action)?,
            is_if_exists,
            span: start.to(self.prev_span()),
        }
        .into())
    }

    pub(super) fn parse_alter_all_row_access_policies(&mut self, start: Span) -> Result<Statement> {
        self.expect_all(&[kw::ALL, kw::ROW, kw::ACCESS, kw::POLICIES, kw::ON])?;
        Ok(AlterAllRowAccessPoliciesStatement {
            target: self.parse_path_expression()?,
            action: self.parse_row_access_policy_alter_action()?,
            span: start.to(self.prev_span()),
        }
        .into())
    }

    fn parse_row_access_policy_alter_action(&mut self) -> Result<AlterAction> {
        let start = self.span();
        match self.kind().keyword() {
            Some(kw::GRANT) => Ok(AlterAction::GrantTo(self.parse_grant_to_clause()?)),
            Some(kw::FILTER) => Ok(AlterAction::FilterUsing(self.parse_filter_using_clause()?)),
            Some(kw::REVOKE) => Ok(AlterAction::RevokeFrom(self.parse_revoke_from_clause()?)),
            Some(kw::RENAME) => {
                self.expect_all(&[kw::RENAME, kw::TO])?;
                Ok(AlterAction::RenameTo {
                    name: path_of(self.parse_identifier()?),
                    span: start.to(self.prev_span()),
                })
            }
            _ => Err(self.unexpected()),
        }
    }

    fn parse_grant_to_clause(&mut self) -> Result<GrantToClause> {
        let start = self.expect(kw::GRANT)?;
        self.expect(kw::TO)?;
        let (grantees, parens) = self.parenthesized(Self::parse_grantee_list)?;
        Ok(GrantToClause {
            grantees,
            has_grant_keyword_and_parens: true,
            span: start.to(parens),
        })
    }

    fn parse_revoke_from_clause(&mut self) -> Result<RevokeFromClause> {
        let start = self.expect(kw::REVOKE)?;
        self.expect(kw::FROM)?;
        let is_all = self.eat(kw::ALL);
        if !is_all && !self.at(TokenKind::LParen) {
            return Err(self.expected_one_of(&["(", "ALL"]));
        }
        Ok(RevokeFromClause {
            grantees: self
                .parse_if(!is_all, |p| p.parenthesized(Self::parse_grantee_list))?
                .map(|(grantees, _)| grantees),
            span: start.to(self.prev_span()),
        })
    }

    fn parse_filter_using_clause(&mut self) -> Result<FilterUsingClause> {
        let start = self.span();
        let has_filter_keyword = self.eat(kw::FILTER);
        if !has_filter_keyword && !self.at(kw::USING) {
            return Err(self.expected([kw::FILTER, kw::USING]));
        }
        self.expect(kw::USING)?;
        Ok(FilterUsingClause {
            predicate: self.parse_expr_in_parens()?.0,
            has_filter_keyword,
            span: start.to(self.prev_span()),
        })
    }

    pub(super) fn parse_grantee_list(&mut self) -> Result<GranteeList> {
        let grantees = self.comma_separated(Self::parse_string_literal_or_parameter)?;
        let span = list_span(&grantees);
        Ok(GranteeList {
            items: grantees,
            span,
        })
    }
}

use super::Parser;
use super::list::list_span;
use super::path::path_of;
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;

impl Parser<'_> {
    pub(super) fn parse_create_row_access_policy_tail(
        &mut self,
        start: Span,
        is_or_replace: bool,
    ) -> Result<Statement> {
        self.bump();
        let has_access_keyword = self.eat(kw::ACCESS);
        self.expect(kw::POLICY)?;
        let is_if_not_exists = self.parse_if_not_exists()?;

        let name = self
            .parse_if(self.at_identifier(), Self::parse_identifier)?
            .map(path_of);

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
        } else {
            None
        };

        if grant_to.is_none() && !self.at(kw::FILTER) && !self.at(kw::USING) {
            return Err(self.unexpected());
        }
        let filter_using = self.parse_filter_using_clause()?;
        let span = start.to(filter_using.span);
        Ok(CreateRowAccessPolicyStatement {
            name,
            target,
            grant_to,
            filter_using,
            has_access_keyword,
            is_or_replace,
            is_if_not_exists,
            span,
        }
        .into())
    }

    fn parse_existing_row_access_policy_head(
        &mut self,
    ) -> Result<(bool, Identifier, PathExpression)> {
        self.bump();
        self.expect(kw::ACCESS)?;
        self.expect(kw::POLICY)?;
        let is_if_exists = self.parse_if_exists()?;
        let name = self.parse_identifier()?;
        self.expect(kw::ON)?;
        let target = self.parse_path_expression()?;
        Ok((is_if_exists, name, target))
    }

    pub(super) fn parse_drop_row_access_policy(&mut self, start: Span) -> Result<Statement> {
        let (is_if_exists, name, target) = self.parse_existing_row_access_policy_head()?;
        let span = start.to(target.span);
        Ok(DropRowAccessPolicyStatement {
            name: path_of(name),
            target,
            is_if_exists,
            span,
        }
        .into())
    }

    pub(super) fn parse_drop_all_row_access_policies(&mut self, start: Span) -> Result<Statement> {
        self.bump();
        self.expect(kw::ROW)?;
        let has_access_keyword = if self.eat(kw::ACCESS) {
            self.expect(kw::POLICIES)?;
            true
        } else if self.eat(kw::POLICIES) {
            false
        } else {
            return Err(self.expected_one_of(&["ACCESS", "POLICIES"]));
        };
        self.expect(kw::ON)?;
        let target = self.parse_path_expression()?;
        let span = start.to(target.span);
        Ok(DropAllRowAccessPoliciesStatement {
            target,
            has_access_keyword,
            span,
        }
        .into())
    }

    pub(super) fn parse_alter_row_access_policy(&mut self, start: Span) -> Result<Statement> {
        let (is_if_exists, name, target) = self.parse_existing_row_access_policy_head()?;
        let actions = self.parse_alter_action_list(Self::parse_row_access_policy_alter_action)?;
        let span = start.to(actions.span);
        Ok(AlterRowAccessPolicyStatement {
            name,
            target,
            actions,
            is_if_exists,
            span,
        }
        .into())
    }

    pub(super) fn parse_alter_all_row_access_policies(&mut self, start: Span) -> Result<Statement> {
        self.bump();
        self.expect(kw::ROW)?;
        self.expect(kw::ACCESS)?;
        self.expect(kw::POLICIES)?;
        self.expect(kw::ON)?;
        let target = self.parse_path_expression()?;
        let action = self.parse_row_access_policy_alter_action()?;
        let span = start.to(action.span());
        Ok(AlterAllRowAccessPoliciesStatement {
            target,
            action,
            span,
        }
        .into())
    }

    fn parse_row_access_policy_alter_action(&mut self) -> Result<AlterAction> {
        if self.at(kw::GRANT) {
            return Ok(AlterAction::GrantTo(self.parse_grant_to_clause()?));
        }
        if self.at(kw::FILTER) {
            return Ok(AlterAction::FilterUsing(self.parse_filter_using_clause()?));
        }
        if self.at(kw::REVOKE) {
            return Ok(AlterAction::RevokeFrom(self.parse_revoke_from_clause()?));
        }
        if let Some(start) = self.eat_span(kw::RENAME) {
            self.expect(kw::TO)?;
            let name = path_of(self.parse_identifier()?);
            return Ok(AlterAction::RenameTo {
                span: start.to(name.span),
                name,
            });
        }
        Err(self.unexpected())
    }

    fn parse_grant_to_clause(&mut self) -> Result<GrantToClause> {
        let start = self.bump();
        self.expect(kw::TO)?;
        self.expect(TokenKind::LParen)?;
        let grantees = self.parse_grantee_list()?;
        let end = self.expect(TokenKind::RParen)?;
        Ok(GrantToClause {
            grantees,
            has_grant_keyword_and_parens: true,
            span: start.to(end),
        })
    }

    fn parse_revoke_from_clause(&mut self) -> Result<RevokeFromClause> {
        let start = self.bump();
        self.expect(kw::FROM)?;
        if self.at(kw::ALL) {
            return Ok(RevokeFromClause {
                grantees: None,
                span: start.to(self.bump()),
            });
        }
        if !self.eat(TokenKind::LParen) {
            return Err(self.expected_one_of(&["(", "ALL"]));
        }
        let grantees = self.parse_grantee_list()?;
        let end = self.expect(TokenKind::RParen)?;
        Ok(RevokeFromClause {
            grantees: Some(grantees),
            span: start.to(end),
        })
    }

    fn parse_filter_using_clause(&mut self) -> Result<FilterUsingClause> {
        let has_filter_keyword = self.at(kw::FILTER);
        let start = if has_filter_keyword {
            self.bump()
        } else {
            self.span()
        };
        if !has_filter_keyword && !self.at(kw::USING) {
            return Err(self.expected_one_of(&["FILTER", "USING"]));
        }
        self.expect(kw::USING)?;
        let (predicate, end) = self.parse_expr_in_parens()?;
        Ok(FilterUsingClause {
            predicate,
            has_filter_keyword,
            span: start.to(end),
        })
    }

    pub(super) fn parse_grantee_list(&mut self) -> Result<GranteeList> {
        let grantees = self.comma_separated(Self::parse_string_literal_or_parameter)?;
        let span = list_span(&grantees, Expr::span_with_parentheses);
        Ok(GranteeList { grantees, span })
    }
}

use super::Parser;
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;
use crate::parser::expected::Expectation;

impl Parser<'_> {
    pub(super) fn parse_set_statement(&mut self) -> Result<Statement> {
        if self.peek_unreserved(1, kw!("transaction"))
            && !matches!(self.peek_kind(2), Some(TokenKind::Eq | TokenKind::Comma))
        {
            return self.parse_set_transaction_statement();
        }
        let start = self.bump();

        if self.at_identifier() {
            return self.parse_variable_assignment(start);
        }
        if matches!(self.kind(), TokenKind::NamedParameter | TokenKind::AtSign) && !self.at_hint() {
            let parameter = self.parse_named_parameter()?;
            let value = self.parse_assigned_value()?;
            let span = start.to(value.span());
            return Ok(ParameterAssignment {
                parameter,
                value,
                span,
            }
            .into());
        }
        if matches!(self.kind(), TokenKind::SystemVariable | TokenKind::DoubleAt) {
            let variable = self.parse_system_variable()?;
            let value = self.parse_assigned_value()?;
            let span = start.to(value.span());
            return Ok(SystemVariableAssignment {
                variable,
                value,
                span,
            }
            .into());
        }
        if self.at_lparen() {
            return self.parse_assignment_from_struct(start);
        }
        Err(self.unexpected())
    }

    fn parse_variable_assignment(&mut self, start: Span) -> Result<Statement> {
        let variable = self.parse_identifier()?;
        if self.at_comma() {
            let at = variable.span;
            self.continue_identifier_list(variable)?;
            self.expect_token(&TokenKind::Eq)?;
            return Err(self.error_unprefixed(
                at,
                "Using SET with multiple variables requires parentheses around the variable list",
            ));
        }
        if !self.eat_token(&TokenKind::Eq) {
            return Err(self.expected_one_of(&[Expectation::Token(","), Expectation::Token("=")]));
        }
        let value = self.parse_expr(0)?;
        let span = start.to(value.span());
        Ok(SingleAssignment {
            variable,
            value,
            span,
        }
        .into())
    }

    fn parse_assignment_from_struct(&mut self, start: Span) -> Result<Statement> {
        self.bump();
        if self.at_rparen() {
            return Err(self.error_unprefixed(
                self.span(),
                "Parenthesized SET statement requires a variable list",
            ));
        }
        let first = self.parse_identifier()?;
        let variables = self.continue_identifier_list(first)?;
        self.expect_token(&TokenKind::RParen)?;
        let value = self.parse_assigned_value()?;
        let span = start.to(value.span());
        Ok(AssignmentFromStruct {
            variables,
            value,
            span,
        }
        .into())
    }

    fn parse_assigned_value(&mut self) -> Result<Expr> {
        self.expect_token(&TokenKind::Eq)?;
        self.parse_expr(0)
    }
}

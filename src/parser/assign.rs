use super::Parser;
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;

impl Parser<'_> {
    pub(super) fn parse_set_statement(&mut self) -> Result<Statement> {
        if self.at_nth(1, kw::TRANSACTION)
            && !matches!(self.peek_kind(2), TokenKind::Eq | TokenKind::Comma)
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
            let span = start.to(value.span_with_parentheses());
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
            let span = start.to(value.span_with_parentheses());
            return Ok(SystemVariableAssignment {
                variable,
                value,
                span,
            }
            .into());
        }
        if self.at(TokenKind::LParen) {
            return self.parse_assignment_from_struct(start);
        }
        Err(self.unexpected())
    }

    fn parse_variable_assignment(&mut self, start: Span) -> Result<Statement> {
        let variable = self.parse_identifier()?;
        if self.at(TokenKind::Comma) {
            let at = variable.span;
            self.continue_identifier_list(variable)?;
            self.expect(TokenKind::Eq)?;
            return Err(self.error_unprefixed(
                at,
                "Using SET with multiple variables requires parentheses around the variable list",
            ));
        }
        if !self.eat(TokenKind::Eq) {
            return Err(self.expected_one_of(&[",", "="]));
        }
        let value = self.parse_expr(0)?;
        let span = start.to(value.span_with_parentheses());
        Ok(SingleAssignment {
            variable,
            value,
            span,
        }
        .into())
    }

    fn parse_assignment_from_struct(&mut self, start: Span) -> Result<Statement> {
        self.bump();
        if self.at(TokenKind::RParen) {
            return Err(self.error_unprefixed(
                self.span(),
                "Parenthesized SET statement requires a variable list",
            ));
        }
        let first = self.parse_identifier()?;
        let variables = self.continue_identifier_list(first)?;
        self.expect(TokenKind::RParen)?;
        let value = self.parse_assigned_value()?;
        let span = start.to(value.span_with_parentheses());
        Ok(AssignmentFromStruct {
            variables,
            value,
            span,
        }
        .into())
    }

    fn parse_assigned_value(&mut self) -> Result<Expr> {
        self.expect(TokenKind::Eq)?;
        self.parse_expr(0)
    }
}

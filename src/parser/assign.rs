use super::Parser;
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;

impl Parser<'_> {
    pub(super) fn parse_set_statement(&mut self) -> Result<Statement> {
        if self.at_nth(1, kw::TRANSACTION) && !self.at_nth(2, [TokenKind::Eq, TokenKind::Comma]) {
            return self.parse_set_transaction_statement();
        }
        let start = self.bump();
        if self.at_identifier() {
            return self.parse_variable_assignment(start);
        }
        if self.at([TokenKind::NamedParameter, TokenKind::AtSign]) && !self.at_hint() {
            return Ok(ParameterAssignment {
                parameter: self.parse_named_parameter()?,
                value: self.parse_assigned_value()?,
                span: start.to(self.prev_span()),
            }
            .into());
        }
        if self.at([TokenKind::SystemVariable, TokenKind::DoubleAt]) {
            return Ok(SystemVariableAssignment {
                variable: self.parse_system_variable()?,
                value: self.parse_assigned_value()?,
                span: start.to(self.prev_span()),
            }
            .into());
        }
        if !self.eat(TokenKind::LParen) {
            return Err(self.unexpected());
        }
        if self.at(TokenKind::RParen) {
            return Err(self.error_unprefixed(
                self.span(),
                "Parenthesized SET statement requires a variable list",
            ));
        }
        Ok(AssignmentFromStruct {
            variables: self.parse_identifier_list()?,
            value: {
                self.expect(TokenKind::RParen)?;
                self.parse_assigned_value()?
            },
            span: start.to(self.prev_span()),
        }
        .into())
    }

    fn parse_variable_assignment(&mut self, start: Span) -> Result<Statement> {
        let variable = self.parse_identifier()?;
        if self.eat(TokenKind::Comma) {
            self.parse_identifier_list()?;
            self.expect(TokenKind::Eq)?;
            return Err(self.error_unprefixed(
                variable.span,
                "Using SET with multiple variables requires parentheses around the variable list",
            ));
        }
        if !self.at(TokenKind::Eq) {
            return Err(self.expected([TokenKind::Comma, TokenKind::Eq]));
        }
        Ok(SingleAssignment {
            variable,
            value: self.parse_assigned_value()?,
            span: start.to(self.prev_span()),
        }
        .into())
    }

    fn parse_assigned_value(&mut self) -> Result<Expr> {
        self.expect(TokenKind::Eq)?;
        self.parse_expr(0)
    }
}

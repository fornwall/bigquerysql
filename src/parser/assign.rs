use super::Parser;
use crate::ast::*;
use crate::error::Span;
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;

impl Parser<'_> {
    pub(super) fn parse_set_statement(&mut self) -> Statement {
        if self.at_nth(1, kw::TRANSACTION) && !self.at_nth(2, [TokenKind::Eq, TokenKind::Comma]) {
            return self.parse_set_transaction_statement();
        }
        let start = self.bump();
        if self.at_identifier() {
            return self.parse_variable_assignment(start);
        }
        if self.at([TokenKind::NamedParameter, TokenKind::AtSign]) && !self.at_hint() {
            self.parse_named_parameter();
            self.parse_assigned_value();
            return self.not_supported("ParameterAssignment", start);
        }
        if self.at([TokenKind::SystemVariable, TokenKind::DoubleAt]) {
            return SystemVariableAssignment {
                variable: self.parse_system_variable(),
                value: self.parse_assigned_value(),
                span: start.to(self.prev_span()),
            }
            .into();
        }
        if !self.eat(TokenKind::LParen) {
            self.fail_unexpected();
        }
        if self.at(TokenKind::RParen) {
            self.fail_unprefixed(
                self.span(),
                "Parenthesized SET statement requires a variable list",
            );
        }
        AssignmentFromStruct {
            variables: self.parse_identifier_list(),
            value: {
                self.expect(TokenKind::RParen);
                self.parse_assigned_value()
            },
            span: start.to(self.prev_span()),
        }
        .into()
    }

    fn parse_variable_assignment(&mut self, start: Span) -> Statement {
        let variable = self.parse_identifier();
        if self.eat(TokenKind::Comma) {
            self.parse_identifier_list();
            self.expect(TokenKind::Eq);
            self.fail_unprefixed(
                variable.span,
                "Using SET with multiple variables requires parentheses around the variable list",
            );
        }
        if !self.at(TokenKind::Eq) {
            self.fail_expected([TokenKind::Comma, TokenKind::Eq]);
        }
        SingleAssignment {
            variable,
            value: self.parse_assigned_value(),
            span: start.to(self.prev_span()),
        }
        .into()
    }

    fn parse_assigned_value(&mut self) -> Expr {
        self.expect(TokenKind::Eq);
        self.parse_expr(0)
    }
}

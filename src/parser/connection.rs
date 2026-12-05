use super::Parser;
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;
use crate::parser::list::ListCloser;

impl Parser<'_> {
    pub(super) fn parse_create_connection_tail(
        &mut self,
        start: Span,
        is_or_replace: bool,
    ) -> Result<Statement> {
        let (is_if_not_exists, name, options, span) = self.parse_replaceable_named_object(start)?;
        Ok(CreateConnectionStatement {
            name,
            options,
            is_or_replace,
            is_if_not_exists,
            span,
        }
        .into())
    }

    pub(super) fn parse_with_connection_clause(&mut self) -> Result<WithConnectionClause> {
        let start = self.bump();
        let connection = self.parse_connection_clause_with_properties()?;
        Ok(WithConnectionClause {
            span: start.to(connection.span),
            connection,
        })
    }

    pub(super) fn parse_optional_with_connection_clause(
        &mut self,
    ) -> Result<Option<WithConnectionClause>> {
        self.parse_at_reserved(kw!("with"), Self::parse_with_connection_clause)
    }

    pub(super) fn parse_connection_clause(&mut self) -> Result<ConnectionClause> {
        let connection_kw = self.expect_unreserved(kw!("connection"))?;
        let name = if self.at_reserved(kw!("default")) {
            Expr::DefaultLiteral { span: self.bump() }
        } else {
            Expr::Path(self.parse_path_expression()?)
        };
        Ok(ConnectionClause {
            span: connection_kw.to(name.span()),
            value: ConnectionClauseValue::Name(name),
        })
    }

    pub(super) fn parse_connection_clause_with_properties(&mut self) -> Result<ConnectionClause> {
        if !self.peek_token(1, &TokenKind::LParen) {
            return self.parse_connection_clause();
        }
        let connection_kw = self.expect_unreserved(kw!("connection"))?;
        let open = self.bump();
        let pairs = self.comma_separated(|p| {
            let key = p.parse_identifier()?;
            p.expect_token(&TokenKind::Eq)?;
            let value = p.parse_expr(0)?;
            Ok(ConnectionKeyValuePair {
                span: key.span.to(value.span()),
                key,
                value,
            })
        })?;
        let close = self.expect_list_close(ListCloser::Paren)?;
        Ok(ConnectionClause {
            span: connection_kw.to(close),
            value: ConnectionClauseValue::Properties(ConnectionKeyValuePairList {
                pairs,
                span: open.to(close),
            }),
        })
    }
}

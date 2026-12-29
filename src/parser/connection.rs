use super::Parser;
use crate::ast::*;
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;

impl Parser<'_> {
    pub(super) fn parse_with_connection_clause(&mut self) -> WithConnectionClause {
        let start = self.bump();
        let connection = self.parse_connection_clause_with_properties();
        WithConnectionClause {
            span: start.to(connection.span),
            connection,
        }
    }

    pub(super) fn parse_optional_with_connection_clause(&mut self) -> Option<WithConnectionClause> {
        self.at(kw::WITH)
            .then(|| self.parse_with_connection_clause())
    }

    pub(super) fn parse_connection_clause(&mut self) -> ConnectionClause {
        let start = self.expect(kw::CONNECTION);
        let name = if self.at(kw::DEFAULT) {
            Expr::DefaultLiteral { span: self.bump() }
        } else {
            Expr::Path(self.parse_path_expression())
        };
        ConnectionClause {
            span: start.to(name.span_with_parentheses()),
            value: ConnectionClauseValue::Name(name),
        }
    }

    pub(super) fn parse_connection_clause_with_properties(&mut self) -> ConnectionClause {
        if !self.at_nth(1, TokenKind::LParen) {
            return self.parse_connection_clause();
        }
        let start = self.expect(kw::CONNECTION);
        let pairs: ConnectionKeyValuePairList = self
            .comma_list_in_parens(|p| {
                let start = p.span();
                ConnectionKeyValuePair {
                    key: p.parse_identifier(),
                    value: {
                        p.expect(TokenKind::Eq);
                        p.parse_expr(0)
                    },
                    span: start.to(p.prev_span()),
                }
            })
            .into();
        ConnectionClause {
            span: start.to(pairs.span),
            value: ConnectionClauseValue::Properties(pairs),
        }
    }
}

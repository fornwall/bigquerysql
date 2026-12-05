use super::Parser;
use crate::ast::SqlSecurity;
use crate::error::Result;
use crate::lexer::keyword::{KeywordId, kw};
use crate::parser::expected::Expectation;

impl Parser<'_> {
    pub(super) fn parse_security_clause(&mut self, prefix: KeywordId) -> Result<SqlSecurity> {
        if !self.eat_unreserved(prefix) {
            return Ok(SqlSecurity::Unspecified);
        }
        self.expect_unreserved(kw!("security"))?;
        if self.eat_unreserved(kw!("invoker")) {
            return Ok(SqlSecurity::Invoker);
        }
        if self.eat_unreserved(kw!("definer")) {
            return Ok(SqlSecurity::Definer);
        }
        Err(self.expected_one_of(&[
            Expectation::Keyword("definer"),
            Expectation::Keyword("invoker"),
        ]))
    }
}

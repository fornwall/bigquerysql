use super::Parser;
use crate::error::Result;
use crate::lexer::keyword::kw;

impl Parser<'_> {
    pub(super) fn parse_if_exists(&mut self) -> Result<bool> {
        if !self.eat_reserved(kw!("if")) {
            return Ok(false);
        }
        self.expect_reserved(kw!("exists"))?;
        Ok(true)
    }

    pub(super) fn parse_if_not_exists(&mut self) -> Result<bool> {
        if !self.eat_reserved(kw!("if")) {
            return Ok(false);
        }
        self.expect_reserved(kw!("not"))?;
        self.expect_reserved(kw!("exists"))?;
        Ok(true)
    }
}

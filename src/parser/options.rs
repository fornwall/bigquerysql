use crate::ast::{AssignmentOp, Expr, Identifier, OptionsEntry, OptionsList};
use crate::error::Result;
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;
use crate::parser::Parser;
use crate::parser::path::path_of;

impl Parser<'_> {
    pub(super) fn parse_optional_options_list(&mut self) -> Result<Option<OptionsList>> {
        self.parse_after_keyword(kw::OPTIONS, Self::parse_options_list)
    }

    pub(super) fn parse_options_list(&mut self) -> Result<OptionsList> {
        let start = self.expect(TokenKind::LParen)?;
        let entries =
            self.comma_separated_until_naming_closer(TokenKind::RParen, Self::parse_options_entry)?;
        let end = self.expect(TokenKind::RParen)?;
        Ok(OptionsList {
            entries,
            span: start.to(end),
        })
    }

    fn parse_options_entry(&mut self) -> Result<OptionsEntry> {
        if self.at(kw::FROM) {
            let from = self.span();
            return Err(self.error(from, "OPTIONS (FROM <struct_expression>) is not supported"));
        }
        let name = self.parse_identifier_in_hints()?;
        let op = match self.kind() {
            TokenKind::Eq => AssignmentOp::Assign,
            TokenKind::PlusEq => AssignmentOp::AddAssign,
            TokenKind::MinusEq => AssignmentOp::SubAssign,
            _ => {
                return Err(self.expected_one_of(&["+=", "-=", "="]));
            }
        };
        self.bump();
        let value = if let Some(span) = self.eat_span(kw::PROTO) {
            Expr::Path(path_of(Identifier {
                name: "PROTO".to_string(),
                span,
            }))
        } else {
            self.parse_expr(0)?
        };
        Ok(OptionsEntry {
            span: name.span.to(value.span_with_parentheses()),
            name,
            op,
            value,
        })
    }

    pub(super) fn parse_identifier_in_hints(&mut self) -> Result<Identifier> {
        if [kw::HASH, kw::PROTO, kw::PARTITION]
            .iter()
            .any(|&kw| self.at(kw))
        {
            let span = self.bump();
            return Ok(self.identifier_from(span));
        }
        self.parse_identifier()
    }
}

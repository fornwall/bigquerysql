use crate::ast::{AssignmentOp, Expr, Identifier, OptionsEntry, OptionsList};
use crate::error::Result;
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;
use crate::parser::Parser;
use crate::parser::path::path_of;

impl Parser<'_> {
    pub(super) fn parse_optional_options_list(&mut self) -> Result<Option<OptionsList>> {
        self.parse_after(kw::OPTIONS, Self::parse_options_list)
    }

    pub(super) fn parse_options_list(&mut self) -> Result<OptionsList> {
        let (entries, span) = self.parenthesized(|p| {
            p.comma_separated_until_naming_closer(TokenKind::RParen, Self::parse_options_entry)
        })?;
        Ok(OptionsList {
            items: entries,
            span,
        })
    }

    fn parse_options_entry(&mut self) -> Result<OptionsEntry> {
        if self.at(kw::FROM) {
            return Err(self.error(
                self.span(),
                "OPTIONS (FROM <struct_expression>) is not supported",
            ));
        }
        let name = self.parse_identifier_in_hints()?;
        let op = match self.kind() {
            TokenKind::Eq => AssignmentOp::Assign,
            TokenKind::PlusEq => AssignmentOp::AddAssign,
            TokenKind::MinusEq => AssignmentOp::SubAssign,
            _ => return Err(self.expected_one_of(&["+=", "-=", "="])),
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
        if self.at([kw::HASH, kw::PROTO, kw::PARTITION]) {
            let span = self.bump();
            return Ok(self.identifier_from(span));
        }
        self.parse_identifier()
    }
}

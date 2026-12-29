use crate::ast::{AssignmentOp, Expr, Identifier, OptionsEntry, OptionsList};
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;
use crate::parser::Parser;
use crate::parser::path::path_of;

impl Parser<'_> {
    pub(super) fn parse_optional_options_list(&mut self) -> Option<OptionsList> {
        self.eat(kw::OPTIONS).then(|| self.parse_options_list())
    }

    pub(super) fn parse_options_list(&mut self) -> OptionsList {
        self.parenthesized(|p| {
            p.comma_separated_until_naming_closer(TokenKind::RParen, Self::parse_options_entry)
        })
        .into()
    }

    fn parse_options_entry(&mut self) -> OptionsEntry {
        if self.at(kw::FROM) {
            self.fail(
                self.span(),
                "OPTIONS (FROM <struct_expression>) is not supported",
            );
        }
        let name = self.parse_identifier_in_hints();
        let op = match self.kind() {
            TokenKind::Eq => AssignmentOp::Assign,
            TokenKind::PlusEq => AssignmentOp::AddAssign,
            TokenKind::MinusEq => AssignmentOp::SubAssign,
            _ => {
                self.fail_expected_one_of(&["+=", "-=", "="]);
                AssignmentOp::Assign
            }
        };
        self.bump();
        let value = if let Some(span) = self.eat_span(kw::PROTO) {
            Expr::Path(path_of(Identifier {
                name: "PROTO".into(),
                span,
            }))
        } else {
            self.parse_expr(0)
        };
        OptionsEntry {
            span: name.span.to(value.span_with_parentheses()),
            name,
            op,
            value,
        }
    }

    pub(super) fn parse_identifier_in_hints(&mut self) -> Identifier {
        if self.at([kw::HASH, kw::PROTO, kw::PARTITION]) {
            let span = self.bump();
            return self.identifier_from(span);
        }
        self.parse_identifier()
    }
}

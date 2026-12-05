use super::Parser;
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;
use crate::parser::expected::Expectation;
use crate::parser::list::ListCloser;

impl Parser<'_> {
    pub(super) fn at_table_constraint_spec(&self, offset: usize) -> bool {
        (self.peek_unreserved(offset, kw!("check"))
            && self.peek_token(offset + 1, &TokenKind::LParen))
            || (self.peek_unreserved(offset, kw!("foreign"))
                && self.peek_unreserved(offset + 1, kw!("key")))
    }

    pub(super) fn at_table_constraint_spec_head(&self, offset: usize) -> bool {
        self.peek_unreserved(offset, kw!("check")) || self.peek_unreserved(offset, kw!("foreign"))
    }

    pub(super) fn parse_primary_key_spec(
        &mut self,
        named: Option<(Span, Identifier)>,
    ) -> Result<PrimaryKey> {
        let (start, constraint_name) = match named {
            Some((keyword, name)) => (keyword, Some(name)),
            None => (self.span(), None),
        };
        self.bump();
        self.expect_unreserved(kw!("key"))?;
        let elements = self.parse_primary_key_element_list()?;
        let enforced = self.parse_optional_constraint_enforcement()?;
        let options = self.parse_optional_options_list()?;
        Ok(PrimaryKey {
            elements,
            options,
            constraint_name,
            enforced,
            span: start.to(self.prev_span()),
        })
    }

    fn parse_primary_key_element_list(&mut self) -> Result<Option<PrimaryKeyElementList>> {
        let lparen = self.expect_token(&TokenKind::LParen)?;
        if self.at_rparen() {
            self.bump();
            return Ok(None);
        }
        let elements = self.comma_separated(Parser::parse_primary_key_element)?;
        let rparen = self.expect_list_close(ListCloser::Paren)?;
        Ok(Some(PrimaryKeyElementList {
            elements,
            span: lparen.to(rparen),
        }))
    }

    fn parse_primary_key_element(&mut self) -> Result<PrimaryKeyElement> {
        let name = self.parse_identifier()?;
        let directed = self.at_reserved(kw!("asc")) || self.at_reserved(kw!("desc"));
        let ordering = if directed {
            self.bump()
        } else {
            Span::new(name.span.end, name.span.end)
        };
        let null_order = self.parse_at_reserved(kw!("nulls"), Self::parse_null_order)?;
        if directed || null_order.is_some() {
            return Err(
                self.error_unprefixed(ordering, "Ordering for primary keys is not supported")
            );
        }
        Ok(PrimaryKeyElement {
            span: name.span.to(self.prev_span()),
            name,
        })
    }

    pub(super) fn parse_table_constraint_spec(
        &mut self,
        named: Option<(Span, Identifier)>,
    ) -> Result<TableConstraint> {
        let (start, constraint_name) = match named {
            Some((keyword, name)) => (keyword, Some(name)),
            None => (self.span(), None),
        };
        if self.eat_unreserved(kw!("check")) {
            let (expr, _) = self.parse_expr_in_parens()?;
            let is_enforced = self.parse_optional_constraint_enforcement()?;
            let options = self.parse_optional_options_list()?;
            return Ok(TableConstraint::Check(CheckConstraint {
                expr,
                options,
                constraint_name,
                is_enforced,
                span: start.to(self.prev_span()),
            }));
        }
        self.bump();
        self.expect_unreserved(kw!("key"))?;
        let columns = self.parse_column_list()?;
        let mut reference = self.parse_foreign_key_reference()?;
        reference.enforced = self.parse_optional_constraint_enforcement()?;
        let options = self.parse_optional_options_list()?;
        Ok(TableConstraint::ForeignKey(ForeignKey {
            columns,
            reference,
            options,
            constraint_name,
            span: start.to(self.prev_span()),
        }))
    }

    pub(super) fn parse_foreign_key_reference(&mut self) -> Result<ForeignKeyReference> {
        let start = self.expect_unreserved(kw!("references"))?;
        let path = self.parse_path_expression()?;
        if !self.at_lparen() {
            return Err(self.expected_dot_or(Expectation::Token("(")));
        }
        let columns = self.parse_column_list()?;

        let match_mode = if self.eat_unreserved(kw!("match")) {
            if self.eat_unreserved(kw!("simple")) {
                ForeignKeyMatch::Simple
            } else if self.eat_reserved(kw!("full")) {
                ForeignKeyMatch::Full
            } else if self.at_reserved(kw!("not")) && self.peek_reserved(1, kw!("distinct")) {
                self.bump();
                self.bump();
                ForeignKeyMatch::NotDistinct
            } else {
                return Err(self.expected_one_of(&[
                    Expectation::Keyword("full"),
                    Expectation::Keyword("not"),
                    Expectation::Keyword("simple"),
                ]));
            }
        } else {
            ForeignKeyMatch::Simple
        };

        let actions_start = self.span().start;
        let mut update = None;
        let mut delete = None;
        while self.at_reserved(kw!("on")) && !(update.is_some() && delete.is_some()) {
            self.bump();
            if delete.is_none() && self.eat_unreserved(kw!("delete")) {
                delete = Some(self.parse_foreign_key_action()?);
            } else if update.is_none() && self.eat_unreserved(kw!("update")) {
                update = Some(self.parse_foreign_key_action()?);
            } else {
                let mut awaited = Vec::with_capacity(2);
                if delete.is_none() {
                    awaited.push(Expectation::Keyword("delete"));
                }
                if update.is_none() {
                    awaited.push(Expectation::Keyword("update"));
                }
                return Err(self.expected_one_of(&awaited));
            }
        }
        let actions = ForeignKeyActions {
            update: update.unwrap_or(ForeignKeyAction::NoAction),
            delete: delete.unwrap_or(ForeignKeyAction::NoAction),
            span: if update.is_none() && delete.is_none() {
                self.empty_span_after_prev()
            } else {
                Span::new(actions_start, self.prev_span().end)
            },
        };

        Ok(ForeignKeyReference {
            span: start.to(self.prev_span()),
            path,
            columns,
            match_mode,
            actions,
            enforced: true,
        })
    }

    pub(super) fn parse_foreign_key_action(&mut self) -> Result<ForeignKeyAction> {
        if self.eat_reserved(kw!("no")) {
            self.expect_unreserved(kw!("action"))?;
            return Ok(ForeignKeyAction::NoAction);
        }
        if self.eat_unreserved(kw!("restrict")) {
            return Ok(ForeignKeyAction::Restrict);
        }
        if self.eat_unreserved(kw!("cascade")) {
            return Ok(ForeignKeyAction::Cascade);
        }
        if self.eat_reserved(kw!("set")) {
            self.expect_reserved(kw!("null"))?;
            return Ok(ForeignKeyAction::SetNull);
        }
        Err(self.expected_one_of(&[
            Expectation::Keyword("cascade"),
            Expectation::Keyword("no"),
            Expectation::Keyword("restrict"),
            Expectation::Keyword("set"),
        ]))
    }

    fn parse_optional_constraint_enforcement(&mut self) -> Result<bool> {
        if self.eat_unreserved(kw!("enforced")) {
            return Ok(true);
        }
        if self.eat_reserved(kw!("not")) {
            self.expect_unreserved(kw!("enforced"))?;
            return Ok(false);
        }
        Ok(true)
    }
}

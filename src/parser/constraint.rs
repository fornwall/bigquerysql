use super::Parser;
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;

impl Parser<'_> {
    /// Parses a constraint from its `PRIMARY`, `CHECK` or `FOREIGN` on. `start` is where its
    /// span starts, which is before its name if it has one.
    pub(super) fn parse_constraint_spec(
        &mut self,
        start: Span,
        constraint_name: Option<Identifier>,
    ) -> Result<TableConstraint> {
        if self.eat(kw::PRIMARY) {
            self.expect(kw::KEY)?;
            return Ok(TableConstraint::PrimaryKey(PrimaryKey {
                constraint_name,
                elements: self.parse_primary_key_element_list()?,
                enforced: self.parse_optional_constraint_enforcement()?,
                options: self.parse_optional_options_list()?,
                span: start.to(self.prev_span()),
            }));
        }
        if self.eat(kw::CHECK) {
            return Ok(TableConstraint::Check(CheckConstraint {
                constraint_name,
                expr: self.parse_expr_in_parens()?.0,
                is_enforced: self.parse_optional_constraint_enforcement()?,
                options: self.parse_optional_options_list()?,
                span: start.to(self.prev_span()),
            }));
        }
        if !self.eat(kw::FOREIGN) {
            return Err(self.expected([kw::CHECK, kw::FOREIGN, kw::PRIMARY]));
        }
        self.expect(kw::KEY)?;
        let columns = self.parse_column_list()?;
        let mut reference = self.parse_foreign_key_reference()?;
        reference.enforced = self.parse_optional_constraint_enforcement()?;
        Ok(TableConstraint::ForeignKey(ForeignKey {
            constraint_name,
            columns,
            reference,
            options: self.parse_optional_options_list()?,
            span: start.to(self.prev_span()),
        }))
    }

    fn parse_primary_key_element_list(&mut self) -> Result<Option<PrimaryKeyElementList>> {
        if self
            .eat_pair(TokenKind::LParen, TokenKind::RParen)
            .is_some()
        {
            return Ok(None);
        }
        let (elements, span) = self.comma_list_in_parens(|p| {
            let name = p.parse_identifier()?;
            let direction = p.eat_span([kw::ASC, kw::DESC]);
            let null_order = p.parse_at(kw::NULLS, Self::parse_null_order)?;
            if direction.is_some() || null_order.is_some() {
                return Err(p.error_unprefixed(
                    direction.unwrap_or_else(|| Span::new(name.span.end, name.span.end)),
                    "Ordering for primary keys is not supported",
                ));
            }
            Ok(PrimaryKeyElement {
                span: name.span,
                name,
            })
        })?;
        Ok(Some(PrimaryKeyElementList {
            items: elements,
            span,
        }))
    }

    pub(super) fn parse_foreign_key_reference(&mut self) -> Result<ForeignKeyReference> {
        let start = self.expect(kw::REFERENCES)?;
        let path = self.parse_path_expression()?;
        self.require_after_path(TokenKind::LParen)?;
        let columns = self.parse_column_list()?;
        let match_mode = if !self.eat(kw::MATCH) || self.eat(kw::SIMPLE) {
            ForeignKeyMatch::Simple
        } else if self.eat(kw::FULL) {
            ForeignKeyMatch::Full
        } else if self.eat_pair(kw::NOT, kw::DISTINCT).is_some() {
            ForeignKeyMatch::NotDistinct
        } else {
            return Err(self.expected([kw::FULL, kw::NOT, kw::SIMPLE]));
        };
        Ok(ForeignKeyReference {
            path,
            columns,
            match_mode,
            actions: self.parse_foreign_key_actions()?,
            enforced: true,
            span: start.to(self.prev_span()),
        })
    }

    fn parse_foreign_key_actions(&mut self) -> Result<ForeignKeyActions> {
        let start = self.span();
        let mut update = None;
        let mut delete = None;
        while (update.is_none() || delete.is_none()) && self.eat(kw::ON) {
            if delete.is_none() && self.eat(kw::DELETE) {
                delete = Some(self.parse_foreign_key_action()?);
            } else if update.is_none() && self.eat(kw::UPDATE) {
                update = Some(self.parse_foreign_key_action()?);
            } else if delete.is_some() {
                return Err(self.expected(kw::UPDATE));
            } else if update.is_some() {
                return Err(self.expected(kw::DELETE));
            } else {
                return Err(self.expected([kw::DELETE, kw::UPDATE]));
            }
        }
        Ok(ForeignKeyActions {
            span: if update.is_none() && delete.is_none() {
                self.empty_span_after_prev()
            } else {
                start.to(self.prev_span())
            },
            update: update.unwrap_or(ForeignKeyAction::NoAction),
            delete: delete.unwrap_or(ForeignKeyAction::NoAction),
        })
    }

    pub(super) fn parse_foreign_key_action(&mut self) -> Result<ForeignKeyAction> {
        let action = self.expect_choice(&[
            (kw::NO, ForeignKeyAction::NoAction),
            (kw::RESTRICT, ForeignKeyAction::Restrict),
            (kw::CASCADE, ForeignKeyAction::Cascade),
            (kw::SET, ForeignKeyAction::SetNull),
        ])?;
        match action {
            ForeignKeyAction::NoAction => self.expect(kw::ACTION)?,
            ForeignKeyAction::SetNull => self.expect(kw::NULL)?,
            ForeignKeyAction::Restrict | ForeignKeyAction::Cascade => self.prev_span(),
        };
        Ok(action)
    }

    /// Parses `[[NOT] ENFORCED]`, without which a constraint is enforced.
    fn parse_optional_constraint_enforcement(&mut self) -> Result<bool> {
        let enforced = !self.eat(kw::NOT);
        if enforced {
            self.eat(kw::ENFORCED);
        } else {
            self.expect(kw::ENFORCED)?;
        }
        Ok(enforced)
    }
}

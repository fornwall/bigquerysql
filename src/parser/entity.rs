use super::Parser;
use crate::ascii::EqIgnoreCase as _;
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::{id, kw};
use crate::lexer::token::TokenKind;
use crate::parser::expected::Expectation;

impl Parser<'_> {
    pub(super) fn at_generic_entity_type(&self) -> bool {
        self.at_non_keyword_identifier()
            || self.at_keyword(kw!("project"))
            || self.at_keyword(kw!("data_policy"))
    }

    fn at_non_keyword_identifier(&self) -> bool {
        matches!(self.kind(), TokenKind::Identifier { keyword: None, .. })
    }

    fn parse_generic_entity_type(&mut self) -> Result<Identifier> {
        let span = self.span();
        let name = self.text(span).to_string();
        if !crate::bigquery::supports_generic_entity_type(&name) {
            return Err(
                self.error_unprefixed(span, format!("{name} is not a supported object type"))
            );
        }
        self.bump();
        Ok(Identifier { name, span })
    }

    fn parse_generic_sub_entity_type(&mut self) -> Result<Identifier> {
        let span = self.span();
        let name = self.text(span).to_string();
        if !crate::bigquery::supports_generic_sub_entity_type(&name) {
            let quoted = crate::lexer::keyword::to_identifier_literal(&name);
            return Err(self.error_unprefixed(
                span,
                format!("{quoted} is not a supported nested object type"),
            ));
        }
        self.bump();
        Ok(Identifier { name, span })
    }

    pub(super) fn at_generic_sub_entity_type(&self) -> bool {
        self.at_non_keyword_identifier() || self.at_keyword(kw!("replica"))
    }

    pub(super) fn parse_generic_entity_body(&mut self) -> Result<Expr> {
        if self.at_keyword(kw!("json"))
            && matches!(self.peek_kind(1), Some(TokenKind::StringLiteral { .. }))
        {
            return self.parse_typed_literal(TypedLiteralKind::Json);
        }
        if self.at_string_literal() {
            return self.parse_string_literal();
        }
        Err(self.expected_one_of(&[
            Expectation::Keyword("json"),
            Expectation::Text("string literal"),
        ]))
    }

    pub(super) fn parse_create_entity_tail(
        &mut self,
        start: Span,
        scope: CreateScope,
        is_or_replace: bool,
    ) -> Result<Statement> {
        let entity_type = self.parse_generic_entity_type()?;
        let is_if_not_exists = self.parse_if_not_exists()?;
        let name = self.parse_path_expression()?;
        let options = self.parse_optional_options_list()?;
        let as_kw = self.eat_keyword_span(kw!("as"));
        let body = self.parse_if(as_kw.is_some(), Self::parse_generic_entity_body)?;
        let is_a_data_policy = entity_type.name.eq_ignore_case("data_policy");
        let with_condition = self.parse_if(
            is_a_data_policy
                && self.at_keyword(kw!("with"))
                && self.peek_keyword(1, kw!("condition")),
            Self::parse_with_condition_clause,
        )?;
        if let Some(as_kw) = as_kw.filter(|_| is_a_data_policy) {
            return Err(
                self.error_unprefixed(as_kw, "AS clause is not supported for CREATE DATA_POLICY")
            );
        }

        let span = start.to(self.prev_span());
        Ok(CreateEntityStatement {
            entity_type,
            name,
            options,
            body,
            with_condition,
            scope,
            is_or_replace,
            is_if_not_exists,
            span,
        }
        .into())
    }

    fn parse_with_condition_clause(&mut self) -> Result<WithConditionClause> {
        let with = self.bump();
        self.bump();
        let (condition, close) = self.parse_expr_in_parens()?;
        Ok(WithConditionClause {
            condition,
            span: with.to(close),
        })
    }

    pub(super) fn parse_alter_entity_tail(&mut self, start: Span) -> Result<Statement> {
        let entity_type = self.parse_generic_entity_type()?;
        let is_if_exists = self.parse_if_exists()?;
        let (name, actions) = if entity_type.name.eq_ignore_case("data_policy") {
            let name = self.parse_path_expression()?;
            if !self.at_keyword(kw!("set")) {
                return Err(self.expected_dot_or(Expectation::Keyword("set")));
            }
            let actions = self.parse_alter_action_list(Self::parse_data_policy_alter_action)?;
            (Some(name), actions)
        } else {
            let name = self.parse_if(self.at_entity_object_name(), Self::parse_path_expression)?;
            (
                name,
                self.parse_alter_action_list(Self::parse_alter_action)?,
            )
        };

        let span = start.to(actions.span);
        Ok(AlterEntityStatement {
            entity_type,
            name,
            actions,
            is_if_exists,
            span,
        }
        .into())
    }

    fn parse_data_policy_alter_action(&mut self) -> Result<AlterAction> {
        let set = self.expect_keyword(kw!("set"))?;
        if self.eat_keyword(kw!("options")) {
            let options = self.parse_options_list()?;
            return Ok(AlterAction::SetOptions {
                span: set.to(options.span),
                options,
            });
        }
        if self.eat_keyword(kw!("condition")) {
            let (condition, close) = self.parse_expr_in_parens()?;
            return Ok(AlterAction::SetCondition {
                condition,
                span: set.to(close),
            });
        }
        Err(self.expected_one_of(&[
            Expectation::Keyword("condition"),
            Expectation::Keyword("options"),
        ]))
    }

    fn at_entity_object_name(&self) -> bool {
        if !self.at_identifier() {
            return false;
        }
        if !is_alter_action_head(self.kind()) {
            return true;
        }
        self.peek_token(1, &TokenKind::Dot) || self.peek_kind(1).is_some_and(is_alter_action_head)
    }

    pub(super) fn parse_drop_entity_tail(&mut self, start: Span) -> Result<Statement> {
        let entity_type = self.parse_generic_entity_type()?;
        let is_if_exists = self.parse_if_exists()?;
        let name = self.parse_path_expression()?;
        let span = start.to(name.span);
        Ok(DropEntityStatement {
            entity_type,
            name,
            is_if_exists,
            span,
        }
        .into())
    }

    pub(super) fn parse_add_sub_entity_action(&mut self, start: Span) -> Result<AlterAction> {
        let entity_type = self.parse_generic_sub_entity_type()?;
        let is_if_not_exists = self.parse_if_not_exists()?;
        let name = self.parse_identifier()?;
        let options = self.parse_optional_options_list()?;
        Ok(AlterAction::AddSubEntity(Box::new(AddSubEntityAction {
            entity_type,
            is_if_not_exists,
            name,
            options,
            span: start.to(self.prev_span()),
        })))
    }

    pub(super) fn parse_alter_sub_entity_action(&mut self, start: Span) -> Result<AlterAction> {
        let entity_type = self.parse_generic_sub_entity_type()?;
        let is_if_exists = self.parse_if_exists()?;
        let name = self.parse_identifier()?;
        let action = self.recurse(Self::parse_alter_action)?;
        Ok(AlterAction::AlterSubEntity(Box::new(
            AlterSubEntityAction {
                entity_type,
                is_if_exists,
                name,
                action: Box::new(action),
                span: start.to(self.prev_span()),
            },
        )))
    }

    pub(super) fn parse_drop_sub_entity_action(&mut self, start: Span) -> Result<AlterAction> {
        let entity_type = self.parse_generic_sub_entity_type()?;
        let is_if_exists = self.parse_if_exists()?;
        let name = self.parse_identifier()?;
        Ok(AlterAction::DropSubEntity {
            entity_type,
            is_if_exists,
            span: start.to(name.span),
            name,
        })
    }
}

fn is_alter_action_head(kind: &TokenKind) -> bool {
    match kind {
        TokenKind::Keyword(id::SET) => true,
        TokenKind::Identifier {
            keyword: Some(kw),
            quoted: false,
            ..
        } => matches!(
            *kw,
            id::ADD | id::DROP | id::ALTER | id::RENAME | id::REPLACE | id::REBUILD
        ),
        _ => false,
    }
}

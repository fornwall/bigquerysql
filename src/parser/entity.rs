use super::Parser;
use super::create::CreateHead;
use crate::ascii::EqIgnoreCase as _;
use crate::ast::*;
use crate::error::Span;
use crate::lexer::keyword::{Keyword, kw, to_identifier_literal};
use crate::lexer::token::TokenKind;

impl Parser<'_> {
    pub(super) fn at_generic_entity_type(&self) -> bool {
        self.at_non_keyword_identifier() || self.at([kw::PROJECT, kw::DATA_POLICY])
    }

    pub(super) fn at_generic_sub_entity_type(&self) -> bool {
        self.at_non_keyword_identifier() || self.at(kw::REPLICA)
    }

    fn at_non_keyword_identifier(&self) -> bool {
        matches!(self.kind(), TokenKind::Identifier { keyword: None, .. })
    }

    fn parse_generic_entity_type(&mut self) -> Identifier {
        let span = self.span();
        let name = self.text(span);
        if !crate::bigquery::supports_generic_entity_type(name) {
            let message = format!("{name} is not a supported object type");
            self.fail_unprefixed(span, message);
        }
        self.bump();
        Identifier {
            name: name.into(),
            span,
        }
    }

    fn parse_generic_sub_entity_type(&mut self) -> Identifier {
        let span = self.span();
        let name = self.text(span);
        if !crate::bigquery::supports_generic_sub_entity_type(name) {
            let quoted = to_identifier_literal(name);
            let message = format!("{quoted} is not a supported nested object type");
            self.fail_unprefixed(span, message);
        }
        self.bump();
        Identifier {
            name: name.into(),
            span,
        }
    }

    pub(super) fn parse_generic_entity_body(&mut self) -> Expr {
        if self.at_pair(kw::JSON, TokenKind::StringLiteral) {
            return self.parse_typed_literal(TypedLiteralKind::Json);
        }
        if self.at(TokenKind::StringLiteral) {
            return self.parse_string_literal();
        }
        self.fail_expected_one_of(&["JSON", "string literal"]);
        self.no_expr()
    }

    pub(super) fn parse_create_entity(&mut self, head: CreateHead) -> Statement {
        let entity_type = self.parse_generic_entity_type();
        let is_if_not_exists = self.parse_if_not_exists();
        let name = self.parse_path_expression();
        let options = self.parse_optional_options_list();
        let as_span = self.span();
        let body = self.eat(kw::AS).then(|| self.parse_generic_entity_body());
        let is_data_policy = entity_type.name.eq_ignore_case("data_policy");
        let with_condition = (is_data_policy && self.at_pair(kw::WITH, kw::CONDITION)).then(|| {
            let start = self.span();
            self.expect_all(&[kw::WITH, kw::CONDITION]);
            let (condition, close) = self.parse_expr_in_parens();
            WithConditionClause {
                condition,
                span: start.to(close),
            }
        });
        if is_data_policy && body.is_some() {
            let message = "AS clause is not supported for CREATE DATA_POLICY";
            self.fail_unprefixed(as_span, message);
        }
        CreateEntityStatement {
            entity_type,
            name,
            options,
            body,
            with_condition,
            scope: head.scope,
            is_or_replace: head.is_or_replace,
            is_if_not_exists,
            span: head.start.to(self.prev_span()),
        }
        .into()
    }

    pub(super) fn parse_alter_entity(&mut self, start: Span) -> Statement {
        let entity_type = self.parse_generic_entity_type();
        let is_data_policy = entity_type.name.eq_ignore_case("data_policy");
        AlterEntityStatement {
            entity_type,
            is_if_exists: self.parse_if_exists(),
            name: (is_data_policy || self.at_entity_object_name())
                .then(|| self.parse_path_expression()),
            actions: if is_data_policy {
                self.require_after_path(kw::SET);
                self.parse_alter_action_list(Self::parse_data_policy_alter_action)
            } else {
                self.parse_alter_action_list(Self::parse_alter_action)
            },
            span: start.to(self.prev_span()),
        }
        .into()
    }

    fn parse_data_policy_alter_action(&mut self) -> AlterAction {
        let start = self.expect(kw::SET);
        if self.eat(kw::OPTIONS) {
            return AlterAction::SetOptions {
                options: self.parse_options_list(),
                span: start.to(self.prev_span()),
            };
        }
        if self.eat(kw::CONDITION) {
            return AlterAction::SetCondition {
                condition: self.parse_expr_in_parens().0,
                span: start.to(self.prev_span()),
            };
        }
        self.fail_expected([kw::CONDITION, kw::OPTIONS]);
        AlterAction::Rebuild { span: start }
    }

    /// Whether the name of the object to alter comes next, rather than an action, which
    /// starts with a word that can also be a name.
    fn at_entity_object_name(&self) -> bool {
        const ACTION: [Keyword; 7] = [
            kw::SET,
            kw::ADD,
            kw::DROP,
            kw::ALTER,
            kw::RENAME,
            kw::REPLACE,
            kw::REBUILD,
        ];
        self.at_identifier()
            && (!self.at(ACTION) || self.at_nth(1, TokenKind::Dot) || self.at_nth(1, ACTION))
    }

    pub(super) fn parse_drop_entity(&mut self, start: Span) -> Statement {
        DropEntityStatement {
            entity_type: self.parse_generic_entity_type(),
            is_if_exists: self.parse_if_exists(),
            name: self.parse_path_expression(),
            span: start.to(self.prev_span()),
        }
        .into()
    }

    pub(super) fn parse_add_sub_entity_action(&mut self, start: Span) -> AlterAction {
        AlterAction::AddSubEntity(Box::new(AddSubEntityAction {
            entity_type: self.parse_generic_sub_entity_type(),
            is_if_not_exists: self.parse_if_not_exists(),
            name: self.parse_identifier(),
            options: self.parse_optional_options_list(),
            span: start.to(self.prev_span()),
        }))
    }

    pub(super) fn parse_alter_sub_entity_action(&mut self, start: Span) -> AlterAction {
        AlterAction::AlterSubEntity(Box::new(AlterSubEntityAction {
            entity_type: self.parse_generic_sub_entity_type(),
            is_if_exists: self.parse_if_exists(),
            name: self.parse_identifier(),
            action: Box::new(self.recurse(Self::parse_alter_action)),
            span: start.to(self.prev_span()),
        }))
    }

    pub(super) fn parse_drop_sub_entity_action(&mut self, start: Span) -> AlterAction {
        AlterAction::DropSubEntity {
            entity_type: self.parse_generic_sub_entity_type(),
            is_if_exists: self.parse_if_exists(),
            name: self.parse_identifier(),
            span: start.to(self.prev_span()),
        }
    }
}

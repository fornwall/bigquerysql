use super::Parser;
use crate::ast::*;
use crate::error::Span;
use crate::lexer::keyword::{Keyword, kw};

impl Parser<'_> {
    pub(super) fn parse_alter_action_list(
        &mut self,
        action: impl FnMut(&mut Self) -> AlterAction,
    ) -> AlterActionList {
        self.comma_separated(action).into()
    }

    pub(super) fn parse_alter_action(&mut self) -> AlterAction {
        let start = self.span();
        match self.kind().keyword() {
            Some(kw::SET) => self.parse_set_action(),
            Some(kw::ADD) => self.parse_add_action(),
            Some(kw::DROP) => self.parse_drop_action(),
            Some(kw::ALTER) => self.parse_alter_action_of_alter(),
            Some(kw::RENAME) => self.parse_rename_action(),
            Some(kw::REPLACE) => {
                self.bump();
                self.fail_ttl_action(kw::REPLACE);
                AlterAction::Rebuild { span: start }
            }
            Some(kw::REBUILD) => {
                self.bump();
                AlterAction::Rebuild { span: start }
            }
            _ => {
                self.fail_unexpected();
                AlterAction::Rebuild { span: start }
            }
        }
    }

    fn parse_set_action(&mut self) -> AlterAction {
        let start = self.bump();
        if self.eat(kw::OPTIONS) {
            return AlterAction::SetOptions {
                options: self.parse_options_list(),
                span: start.to(self.prev_span()),
            };
        }
        if let Some(collate) = self.parse_default_collate_clause() {
            return AlterAction::SetCollate {
                collate,
                span: start.to(self.prev_span()),
            };
        }
        if let Some(on) = self.eat_span(kw::ON) {
            self.expect(kw::DELETE);
            self.parse_foreign_key_action();
            self.fail_unprefixed(on, "Syntax error: Unexpected keyword ON");
        }
        if self.eat(kw::AS) {
            return AlterAction::SetAs {
                body: self.parse_generic_entity_body(),
                span: start.to(self.prev_span()),
            };
        }
        self.fail_expected([kw::AS, kw::DEFAULT, kw::ON, kw::OPTIONS]);
        AlterAction::Rebuild { span: start }
    }

    fn parse_add_action(&mut self) -> AlterAction {
        let start = self.bump();
        if self.eat(kw::COLUMN) {
            return self.parse_add_column_action(start);
        }
        if self.eat_all(&[kw::STORED, kw::COLUMN]) {
            return AlterAction::AddStoredColumn {
                is_if_not_exists: self.parse_if_not_exists(),
                name: self.parse_identifier(),
                span: start.to(self.prev_span()),
            };
        }
        let is_named = self.eat(kw::CONSTRAINT);
        if is_named || self.at([kw::PRIMARY, kw::CHECK, kw::FOREIGN]) {
            let is_if_not_exists = is_named && self.parse_if_not_exists();
            let constraint_start = self.span();
            let name = is_named.then(|| self.parse_identifier());
            let constraint = Box::new(self.parse_constraint_spec(constraint_start, name));
            return AlterAction::AddConstraint {
                is_if_not_exists,
                constraint,
                span: start.to(self.prev_span()),
            };
        }
        if self.at(kw::ROW) {
            self.fail_ttl_action(kw::ADD);
        }
        if self.at_generic_sub_entity_type() {
            return self.parse_add_sub_entity_action(start);
        }
        self.fail_unexpected();
        AlterAction::Rebuild { span: start }
    }

    fn parse_add_column_action(&mut self, start: Span) -> AlterAction {
        AlterAction::AddColumn(Box::new(AddColumnAction {
            is_if_not_exists: self.parse_if_not_exists(),
            definition: self.parse_column_definition(true),
            position: self.at([kw::PRECEDING, kw::FOLLOWING]).then(|| {
                let is_preceding = self.at(kw::PRECEDING);
                let keyword = self.bump();
                let name = self.parse_identifier();
                ColumnPosition {
                    span: keyword.to(name.span),
                    is_preceding,
                    name,
                }
            }),
            fill: self.eat(kw::FILL).then(|| {
                self.expect(kw::USING);
                self.parse_expr(0)
            }),
            span: start.to(self.prev_span()),
        }))
    }

    fn parse_drop_action(&mut self) -> AlterAction {
        let start = self.bump();
        if self.eat(kw::COLUMN) {
            return AlterAction::DropColumn {
                is_if_exists: self.parse_if_exists(),
                name: self.parse_identifier(),
                span: start.to(self.prev_span()),
            };
        }
        if self.eat_all(&[kw::STORED, kw::COLUMN]) {
            return AlterAction::DropStoredColumn {
                is_if_exists: self.parse_if_exists(),
                name: self.parse_identifier(),
                span: start.to(self.prev_span()),
            };
        }
        if self.eat(kw::CONSTRAINT) {
            return AlterAction::DropConstraint {
                is_if_exists: self.parse_if_exists(),
                name: self.parse_identifier(),
                span: start.to(self.prev_span()),
            };
        }
        if self.eat_all(&[kw::PRIMARY, kw::KEY]) {
            return AlterAction::DropPrimaryKey {
                is_if_exists: self.parse_if_exists(),
                span: start.to(self.prev_span()),
            };
        }
        if self.at(kw::ROW) {
            self.fail_ttl_action(kw::DROP);
        }
        if self.at_generic_sub_entity_type() {
            return self.parse_drop_sub_entity_action(start);
        }
        self.fail_unexpected();
        AlterAction::Rebuild { span: start }
    }

    /// Parses `ALTER COLUMN ...`, `ALTER CONSTRAINT ...` and `ALTER <nested object> ...`.
    fn parse_alter_action_of_alter(&mut self) -> AlterAction {
        let start = self.bump();
        if self.eat(kw::COLUMN) {
            return self.parse_alter_column_action(start);
        }
        if self.eat(kw::CONSTRAINT) {
            return AlterAction::AlterConstraint {
                is_if_exists: self.parse_if_exists(),
                name: self.parse_identifier(),
                kind: if self.eat_all(&[kw::SET, kw::OPTIONS]) {
                    AlterConstraintKind::SetOptions(self.parse_options_list())
                } else if self.eat(kw::ENFORCED) || self.eat_all(&[kw::NOT, kw::ENFORCED]) {
                    AlterConstraintKind::Enforcement
                } else {
                    self.fail_expected([kw::ENFORCED, kw::NOT, kw::SET]);
                    AlterConstraintKind::Enforcement
                },
                span: start.to(self.prev_span()),
            };
        }
        if self.at_generic_sub_entity_type() {
            return self.parse_alter_sub_entity_action(start);
        }
        self.fail_expected_one_of(&["identifier", "COLUMN", "CONSTRAINT", "REPLICA"]);
        AlterAction::Rebuild { span: start }
    }

    fn parse_alter_column_action(&mut self, start: Span) -> AlterAction {
        let is_if_exists = self.parse_if_exists();
        let name = self.parse_identifier();
        let kind = if self.eat(kw::SET) {
            if self.eat_all(&[kw::DATA, kw::TYPE]) {
                AlterColumnKind::SetDataType(Box::new(self.parse_field_schema()))
            } else if self.eat(kw::OPTIONS) {
                AlterColumnKind::SetOptions(self.parse_options_list())
            } else if self.eat(kw::DEFAULT) {
                AlterColumnKind::SetDefault(self.parse_expr(0))
            } else if self.eat(kw::GENERATED) {
                let start = self.span();
                let mode = self.parse_generated_mode();
                AlterColumnKind::SetGenerated(self.parse_identity_column_info(start, mode))
            } else {
                self.fail_expected([kw::DATA, kw::DEFAULT, kw::GENERATED, kw::OPTIONS]);
                AlterColumnKind::DropDefault
            }
        } else if self.eat_pair(kw::DROP, kw::DEFAULT).is_some() {
            AlterColumnKind::DropDefault
        } else if self.eat_pair(kw::DROP, kw::NOT).is_some() {
            self.expect(kw::NULL);
            AlterColumnKind::DropNotNull
        } else if self.eat_pair(kw::DROP, kw::GENERATED).is_some() {
            AlterColumnKind::DropGenerated
        } else {
            self.fail_alter_column_type();
            AlterColumnKind::DropDefault
        };
        AlterAction::AlterColumn(Box::new(AlterColumnAction {
            is_if_exists,
            name,
            kind,
            span: start.to(self.prev_span()),
        }))
    }

    /// The error for `ALTER COLUMN name <column schema>`, which reads as one only if the
    /// schema is valid.
    fn fail_alter_column_type(&mut self) {
        let schema = self.parse_column_schema_inner();
        self.eat_all(&[kw::NOT, kw::NULL]);
        if self.eat(kw::AS) {
            self.parse_expr_in_parens();
            self.expect(kw::STORED);
        } else if self.eat(kw::DEFAULT) {
            self.parse_expr(0);
        }
        self.parse_optional_options_list();
        self.fail_unprefixed(
            schema.span,
            "Expected keyword DROP or keyword SET but got identifier",
        );
    }

    fn parse_rename_action(&mut self) -> AlterAction {
        let start = self.bump();
        if self.eat(kw::COLUMN) {
            return AlterAction::RenameColumn {
                is_if_exists: self.parse_if_exists(),
                name: self.parse_identifier(),
                new_name: {
                    self.expect(kw::TO);
                    self.parse_identifier()
                },
                span: start.to(self.prev_span()),
            };
        }
        if !self.eat(kw::TO) {
            self.fail_expected([kw::COLUMN, kw::TO]);
        }
        AlterAction::RenameTo {
            name: self.parse_path_expression(),
            span: start.to(self.prev_span()),
        }
    }

    /// The error for `ADD`, `REPLACE` or `DROP ROW DELETION POLICY ...`, given the first word.
    fn fail_ttl_action(&mut self, action: Keyword) {
        let row = self.expect(kw::ROW);
        self.expect_all(&[kw::DELETION, kw::POLICY]);
        if action == kw::ADD {
            self.parse_if_not_exists();
        } else {
            self.parse_if_exists();
        }
        if action != kw::DROP {
            self.parse_expr_in_parens();
        }
        let action = action.as_str();
        let message = format!("{action} ROW DELETION POLICY clause is not supported.");
        self.fail_unprefixed(row, message);
    }
}

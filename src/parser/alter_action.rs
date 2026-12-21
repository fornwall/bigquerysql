use super::Parser;
use super::column::ColumnTypeOmission;
use super::list::list_span;
use crate::ast::*;
use crate::error::{Error, Result, Span};
use crate::lexer::keyword::kw;

impl Parser<'_> {
    pub(super) fn parse_alter_action_list(
        &mut self,
        action: impl FnMut(&mut Self) -> Result<AlterAction>,
    ) -> Result<AlterActionList> {
        let actions = self.comma_separated(action)?;
        let span = list_span(&actions, AlterAction::span);
        Ok(AlterActionList { actions, span })
    }

    pub(super) fn parse_alter_action(&mut self) -> Result<AlterAction> {
        if self.at(kw::SET) {
            return self.parse_set_action();
        }
        if self.at(kw::ADD) {
            return self.parse_add_action();
        }
        if self.at(kw::DROP) {
            return self.parse_drop_action();
        }
        if self.at(kw::ALTER) {
            return self.parse_alter_headed_action();
        }
        if self.at(kw::RENAME) {
            return self.parse_rename_action();
        }
        if self.eat(kw::REPLACE) {
            return Err(self.reject_ttl_action(TtlAction::Replace)?);
        }
        if self.at(kw::REBUILD) {
            return Ok(AlterAction::Rebuild { span: self.bump() });
        }
        Err(self.unexpected())
    }

    fn parse_set_action(&mut self) -> Result<AlterAction> {
        let start = self.bump();
        if self.eat(kw::OPTIONS) {
            let options = self.parse_options_list()?;
            return Ok(AlterAction::SetOptions {
                span: start.to(options.span),
                options,
            });
        }
        if let Some(collate) = self.parse_default_collate_clause()? {
            return Ok(AlterAction::SetCollate {
                span: start.to(collate.span),
                collate,
            });
        }
        if let Some(on) = self.eat_span(kw::ON) {
            self.expect(kw::DELETE)?;
            self.parse_foreign_key_action()?;
            return Err(self.error_unprefixed(on, "Syntax error: Unexpected keyword ON"));
        }
        if self.eat(kw::AS) {
            let body = self.parse_generic_entity_body()?;
            return Ok(AlterAction::SetAs {
                span: start.to(body.span_with_parentheses()),
                body,
            });
        }
        Err(self.expected_one_of(&["AS", "DEFAULT", "ON", "OPTIONS"]))
    }

    fn parse_add_action(&mut self) -> Result<AlterAction> {
        let start = self.bump();
        if self.at(kw::COLUMN) {
            return self.parse_add_column_action(start);
        }
        if self.eat(kw::CONSTRAINT) {
            let is_if_not_exists = self.parse_if_not_exists()?;
            let name = self.parse_identifier()?;
            let constraint = Box::new(self.parse_constraint_spec(Some((name.span, name)))?);
            return Ok(AlterAction::AddConstraint {
                span: start.to(constraint.span()),
                is_if_not_exists,
                constraint,
            });
        }
        if self.at_constraint_spec() {
            let constraint = Box::new(self.parse_constraint_spec(None)?);
            return Ok(AlterAction::AddConstraint {
                span: start.to(constraint.span()),
                is_if_not_exists: false,
                constraint,
            });
        }
        if self.at(kw::ROW) {
            return Err(self.reject_ttl_action(TtlAction::Add)?);
        }
        if self.at_generic_sub_entity_type() {
            return self.parse_add_sub_entity_action(start);
        }
        Err(self.unexpected())
    }

    fn at_constraint_spec(&self) -> bool {
        self.at(kw::PRIMARY) || self.at_table_constraint_spec_head(0)
    }

    fn parse_constraint_spec(
        &mut self,
        named: Option<(Span, Identifier)>,
    ) -> Result<TableConstraint> {
        if self.at(kw::PRIMARY) {
            return Ok(TableConstraint::PrimaryKey(
                self.parse_primary_key_spec(named)?,
            ));
        }
        if self.at(kw::CHECK) || self.at(kw::FOREIGN) {
            return self.parse_table_constraint_spec(named);
        }
        Err(self.expected_one_of(&["CHECK", "FOREIGN", "PRIMARY"]))
    }

    fn parse_add_column_action(&mut self, start: Span) -> Result<AlterAction> {
        self.bump();
        let is_if_not_exists = self.parse_if_not_exists()?;
        let definition = self.parse_column_definition(ColumnTypeOmission::Allowed)?;

        let position = if self.at(kw::PRECEDING) || self.at(kw::FOLLOWING) {
            let is_preceding = self.at(kw::PRECEDING);
            let keyword = self.bump();
            let name = self.parse_identifier()?;
            Some(ColumnPosition {
                span: keyword.to(name.span),
                is_preceding,
                name,
            })
        } else {
            None
        };
        let fill = if self.eat(kw::FILL) {
            self.expect(kw::USING)?;
            Some(self.parse_expr(0)?)
        } else {
            None
        };

        Ok(AlterAction::AddColumn(Box::new(AddColumnAction {
            span: start.to(self.prev_span()),
            is_if_not_exists,
            definition,
            position,
            fill,
        })))
    }

    fn parse_drop_action(&mut self) -> Result<AlterAction> {
        let start = self.bump();
        if self.at(kw::COLUMN) {
            let (span, is_if_exists, name) = self.parse_dropped_name(start)?;
            return Ok(AlterAction::DropColumn {
                span,
                is_if_exists,
                name,
            });
        }
        if self.at(kw::CONSTRAINT) {
            let (span, is_if_exists, name) = self.parse_dropped_name(start)?;
            return Ok(AlterAction::DropConstraint {
                span,
                is_if_exists,
                name,
            });
        }
        if self.eat(kw::PRIMARY) {
            self.expect(kw::KEY)?;
            let is_if_exists = self.parse_if_exists()?;
            return Ok(AlterAction::DropPrimaryKey {
                span: start.to(self.prev_span()),
                is_if_exists,
            });
        }
        if self.at(kw::ROW) {
            return Err(self.reject_ttl_action(TtlAction::Drop)?);
        }
        if self.at_generic_sub_entity_type() {
            return self.parse_drop_sub_entity_action(start);
        }
        Err(self.unexpected())
    }

    fn parse_dropped_name(&mut self, start: Span) -> Result<(Span, bool, Identifier)> {
        self.bump();
        let is_if_exists = self.parse_if_exists()?;
        let name = self.parse_identifier()?;
        Ok((start.to(name.span), is_if_exists, name))
    }

    fn parse_alter_headed_action(&mut self) -> Result<AlterAction> {
        let start = self.bump();
        if self.at(kw::COLUMN) {
            return self.parse_alter_column_action(start);
        }
        if self.eat(kw::CONSTRAINT) {
            let is_if_exists = self.parse_if_exists()?;
            let name = self.parse_identifier()?;
            let kind = if self.eat(kw::SET) {
                self.expect(kw::OPTIONS)?;
                AlterConstraintKind::SetOptions(self.parse_options_list()?)
            } else if self.eat(kw::ENFORCED) {
                AlterConstraintKind::Enforcement
            } else if self.eat(kw::NOT) {
                self.expect(kw::ENFORCED)?;
                AlterConstraintKind::Enforcement
            } else {
                return Err(self.expected_one_of(&["ENFORCED", "NOT", "SET"]));
            };
            return Ok(AlterAction::AlterConstraint {
                span: start.to(self.prev_span()),
                is_if_exists,
                name,
                kind,
            });
        }
        if self.at_generic_sub_entity_type() {
            return self.parse_alter_sub_entity_action(start);
        }
        Err(self.expected_one_of(&["identifier", "COLUMN", "CONSTRAINT", "REPLICA"]))
    }

    fn parse_alter_column_action(&mut self, start: Span) -> Result<AlterAction> {
        self.bump();
        let is_if_exists = self.parse_if_exists()?;
        let name = self.parse_identifier()?;

        let kind = if self.eat(kw::SET) {
            if self.eat(kw::DATA) {
                self.expect(kw::TYPE)?;
                AlterColumnKind::SetDataType(Box::new(self.parse_field_schema()?))
            } else if self.eat(kw::OPTIONS) {
                AlterColumnKind::SetOptions(self.parse_options_list()?)
            } else if self.eat(kw::DEFAULT) {
                AlterColumnKind::SetDefault(self.parse_expr(0)?)
            } else if self.eat(kw::GENERATED) {
                AlterColumnKind::SetGenerated(self.parse_generated_identity_column_info()?)
            } else {
                return Err(self.expected_one_of(&["DATA", "DEFAULT", "GENERATED", "OPTIONS"]));
            }
        } else if self.at_drop_column_action() {
            self.bump();
            if self.eat(kw::DEFAULT) {
                AlterColumnKind::DropDefault
            } else if self.eat(kw::NOT) {
                self.expect(kw::NULL)?;
                AlterColumnKind::DropNotNull
            } else {
                self.bump();
                AlterColumnKind::DropGenerated
            }
        } else {
            return self.reject_legacy_alter_column_action();
        };

        Ok(AlterAction::AlterColumn(Box::new(AlterColumnAction {
            span: start.to(self.prev_span()),
            is_if_exists,
            name,
            kind,
        })))
    }

    fn at_drop_column_action(&self) -> bool {
        self.at(kw::DROP)
            && (self.at_nth(1, kw::DEFAULT)
                || self.at_nth(1, kw::NOT)
                || self.at_nth(1, kw::GENERATED))
    }

    fn reject_legacy_alter_column_action(&mut self) -> Result<AlterAction> {
        let schema = self.parse_column_schema_inner()?;
        if self.eat(kw::NOT) {
            self.expect(kw::NULL)?;
        }
        if self.eat(kw::AS) {
            self.parse_expr_in_parens()?;
            self.expect(kw::STORED)?;
        } else if self.at(kw::DEFAULT) {
            self.parse_default_column_info()?;
        }
        self.parse_optional_options_list()?;
        Err(self.error_unprefixed(
            schema.span,
            "Expected keyword DROP or keyword SET but got identifier",
        ))
    }

    fn parse_generated_identity_column_info(&mut self) -> Result<GeneratedColumnInfo> {
        let start = self.span();
        let generated_mode = self.parse_generated_mode_after_keyword()?;
        self.identity_generated(start, generated_mode)
    }

    fn parse_rename_action(&mut self) -> Result<AlterAction> {
        let start = self.bump();
        if !self.at(kw::COLUMN) && !self.at(kw::TO) {
            return Err(self.expected_one_of(&["COLUMN", "TO"]));
        }
        if self.eat(kw::COLUMN) {
            let is_if_exists = self.parse_if_exists()?;
            let name = self.parse_identifier()?;
            self.expect(kw::TO)?;
            let new_name = self.parse_identifier()?;
            return Ok(AlterAction::RenameColumn {
                span: start.to(new_name.span),
                is_if_exists,
                name,
                new_name,
            });
        }
        self.bump();
        let name = self.parse_path_expression()?;
        Ok(AlterAction::RenameTo {
            span: start.to(name.span),
            name,
        })
    }

    fn reject_ttl_action(&mut self, action: TtlAction) -> Result<Error> {
        let row = self.expect(kw::ROW)?;
        self.expect(kw::DELETION)?;
        self.expect(kw::POLICY)?;
        match action {
            TtlAction::Add => {
                self.parse_if_not_exists()?;
            }
            TtlAction::Replace | TtlAction::Drop => {
                self.parse_if_exists()?;
            }
        }
        if action != TtlAction::Drop {
            self.parse_expr_in_parens()?;
        }
        Ok(self.error_unprefixed(
            row,
            format!(
                "{} ROW DELETION POLICY clause is not supported.",
                action.keyword()
            ),
        ))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TtlAction {
    Add,
    Replace,
    Drop,
}

impl TtlAction {
    fn keyword(self) -> &'static str {
        match self {
            TtlAction::Add => "ADD",
            TtlAction::Replace => "REPLACE",
            TtlAction::Drop => "DROP",
        }
    }
}

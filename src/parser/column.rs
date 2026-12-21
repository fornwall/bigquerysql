use super::Parser;
use crate::ast::*;
use crate::error::{Error, Result, Span};
use crate::lexer::keyword::{Keyword, kw};
use crate::lexer::token::TokenKind;
use crate::parser::list::ListCloser;

pub(super) enum ColumnTypeOmission {
    Allowed,
    Forbidden,
}

fn inferred_column_schema(info: Option<ColumnInfo>, span: Span) -> ColumnSchema {
    ColumnSchema {
        kind: ColumnSchemaKind::Inferred,
        parameters: None,
        collate: None,
        info: info.map(Box::new),
        attributes: None,
        options: None,
        span,
    }
}

impl Parser<'_> {
    pub(super) fn parse_optional_table_element_list(&mut self) -> Result<Option<TableElementList>> {
        self.parse_if(self.at(TokenKind::LParen), Self::parse_table_element_list)
    }

    pub(super) fn parse_table_element_list(&mut self) -> Result<TableElementList> {
        let lparen = self.expect(TokenKind::LParen)?;

        if self.at(TokenKind::RParen) {
            return Err(
                self.error_unprefixed(self.span(), "A table must define at least one column.")
            );
        }

        let mut elements = vec![self.parse_table_element()?];
        while self.eat(TokenKind::Comma) {
            if self.at_identifier() {
                elements.push(self.parse_table_element()?);
            }
        }

        let rparen = self.expect_list_close(ListCloser::Paren)?;
        Ok(TableElementList {
            elements,
            span: lparen.to(rparen),
        })
    }

    fn parse_table_element(&mut self) -> Result<TableElement> {
        if self.at(kw::PRIMARY) && self.at_nth(1, kw::KEY) {
            return Ok(TableElement::Constraint(Box::new(
                TableConstraint::PrimaryKey(self.parse_primary_key_spec(None)?),
            )));
        }
        if self.at_table_constraint_spec() {
            return Ok(TableElement::Constraint(Box::new(
                self.parse_table_constraint_spec(None)?,
            )));
        }
        if self.at_identifier() && self.identifier_at(1) && self.at_table_constraint_spec_head(2) {
            let keyword = self.span();
            let is_constraint = self.at(kw::CONSTRAINT);
            self.bump();
            let name = self.parse_identifier()?;
            let constraint = self.parse_table_constraint_spec(Some((keyword, name)))?;
            if !is_constraint {
                return Err(self.error_unprefixed(
                    keyword,
                    match constraint {
                        TableConstraint::Check(_) => {
                            "Syntax error: Expected CONSTRAINT for check constraint definition. \
                             Check constraints on columns are not supported. Define check \
                             constraints as table elements instead"
                        }
                        _ => "Syntax error: Expected CONSTRAINT for foreign key definition",
                    },
                ));
            }
            return Ok(TableElement::Constraint(Box::new(constraint)));
        }
        let type_omission = if self.at(kw::PRIMARY) || self.at(kw::FOREIGN) || self.at(kw::CHECK) {
            ColumnTypeOmission::Forbidden
        } else {
            ColumnTypeOmission::Allowed
        };
        Ok(TableElement::Column(Box::new(
            self.parse_column_definition(type_omission)?,
        )))
    }

    pub(super) fn parse_column_definition(
        &mut self,
        type_omission: ColumnTypeOmission,
    ) -> Result<ColumnDefinition> {
        let name_is_constraint_keyword = self.at(kw::CONSTRAINT);
        let name = self.parse_identifier()?;

        let omitted = matches!(type_omission, ColumnTypeOmission::Allowed)
            && self.column_type_is_omitted(name_is_constraint_keyword);
        let empty = Span::new(name.span.end, name.span.end);
        let mut schema = if omitted {
            inferred_column_schema(None, empty)
        } else {
            self.parse_table_column_schema()?
        };

        schema.attributes = self.parse_column_attributes()?;
        schema.options = self.parse_optional_options_list()?;
        schema.span = Span::new(schema.span.start, schema.span.end.max(self.prev_span().end));

        let span = name.span.to(schema.span);
        Ok(ColumnDefinition { name, schema, span })
    }

    fn column_type_is_omitted(&self, name_is_constraint_keyword: bool) -> bool {
        if name_is_constraint_keyword && self.at_identifier() {
            return false;
        }
        if !self.at_table_column_schema_follow(0) {
            return false;
        }
        if self.at(kw::FILL) {
            return self.at_nth(1, kw::USING);
        }
        if self.at(kw::PRIMARY) {
            return self.at_nth(1, kw::KEY);
        }
        if self.at(kw::REFERENCES) {
            return self.identifier_at(1)
                && matches!(self.peek_kind(2), TokenKind::Dot | TokenKind::LParen);
        }
        if self.at(kw::OPTIONS) {
            return self.at_nth(1, TokenKind::LParen);
        }
        if self.at(kw::HIDDEN) {
            return self.at_table_column_schema_follow(1);
        }
        if self.at(kw::CONSTRAINT) {
            return self.identifier_at(1) && self.at_nth(2, kw::REFERENCES);
        }
        true
    }

    fn at_table_column_schema_follow(&self, offset: usize) -> bool {
        matches!(
            self.peek_kind(offset),
            TokenKind::Comma
                | TokenKind::RParen
                | TokenKind::Semicolon
                | TokenKind::Eof
                | TokenKind::Keyword(kw::NOT | kw::PRECEDING | kw::FOLLOWING)
        ) || [
            kw::FILL,
            kw::PRIMARY,
            kw::REFERENCES,
            kw::OPTIONS,
            kw::HIDDEN,
            kw::CONSTRAINT,
        ]
        .iter()
        .any(|&word| self.at_nth(offset, word))
    }

    fn parse_table_column_schema(&mut self) -> Result<ColumnSchema> {
        if self.at_generated_column_info() {
            let generated = self.parse_generated_column_info()?;
            let span = generated.span;
            return Ok(inferred_column_schema(
                Some(ColumnInfo::Generated(generated)),
                span,
            ));
        }
        let mut schema = self.parse_column_schema_inner()?;
        schema.collate = self.parse_collate_clause()?.map(Box::new);
        schema.info = self.parse_column_info()?.map(Box::new);
        schema.span = schema.span.to(self.prev_span());
        Ok(schema)
    }

    pub(super) fn parse_column_schema_inner(&mut self) -> Result<ColumnSchema> {
        self.recurse(|p| {
            let start = p.span();
            let kind = p.parse_raw_column_schema_inner()?;
            let parameters = p.parse_type_parameters()?;
            Ok(ColumnSchema {
                kind,
                parameters,
                collate: None,
                info: None,
                attributes: None,
                options: None,
                span: start.to(p.prev_span()),
            })
        })
    }

    fn parse_raw_column_schema_inner(&mut self) -> Result<ColumnSchemaKind> {
        if self.at(kw::ARRAY) {
            return self.parse_element_column_schema(ColumnSchemaKind::Array);
        }
        if self.at(kw::RANGE) {
            return self.parse_element_column_schema(ColumnSchemaKind::Range);
        }
        if self.eat(kw::STRUCT) {
            self.expect(TokenKind::Lt)?;
            let fields = self.parse_template_field_list(Parser::parse_struct_column_field)?;
            self.expect_template_close()?;
            return Ok(ColumnSchemaKind::Struct(fields));
        }
        if self.at(kw::MAP) && self.at_nth(1, TokenKind::Lt) {
            return self.parse_map_column_schema();
        }
        if let Some(span) = self.eat_span(kw::INTERVAL) {
            return Ok(ColumnSchemaKind::Simple(self.path_from(span)));
        }
        Ok(ColumnSchemaKind::Simple(self.parse_path_expression()?))
    }

    fn parse_element_column_schema(
        &mut self,
        wrap: fn(Box<ColumnSchema>) -> ColumnSchemaKind,
    ) -> Result<ColumnSchemaKind> {
        let element = self.parse_bracketed_template(Self::parse_field_schema)?;
        Ok(wrap(Box::new(element)))
    }

    fn parse_map_column_schema(&mut self) -> Result<ColumnSchemaKind> {
        self.bump();
        self.bump();
        let key = Box::new(self.parse_field_schema()?);
        self.expect(TokenKind::Comma)?;
        let value = Box::new(self.parse_field_schema()?);
        self.expect_template_close()?;
        Ok(ColumnSchemaKind::Map { key, value })
    }

    pub(super) fn parse_field_schema(&mut self) -> Result<ColumnSchema> {
        let mut schema = self.parse_column_schema_inner()?;
        schema.collate = self.parse_collate_clause()?.map(Box::new);
        schema.attributes = self.parse_field_attributes()?;
        schema.options = self.parse_optional_options_list()?;
        schema.span = schema.span.to(self.prev_span());
        Ok(schema)
    }

    fn parse_struct_column_field(&mut self) -> Result<StructColumnField> {
        if self.at_identifier() && self.at_type_start(1) {
            self.parse_named_struct_column_field()
        } else {
            self.parse_unnamed_struct_column_field()
        }
    }

    fn parse_named_struct_column_field(&mut self) -> Result<StructColumnField> {
        let name = self.parse_identifier()?;
        let schema = self.parse_field_schema()?;
        Ok(StructColumnField {
            span: name.span.to(schema.span),
            name: Some(name),
            schema,
        })
    }

    fn parse_unnamed_struct_column_field(&mut self) -> Result<StructColumnField> {
        let start = self.span();
        let mut schema = self.parse_column_schema_inner()?;
        schema.collate = self.parse_collate_clause()?.map(Box::new);
        schema.attributes = self.parse_field_attributes()?;
        schema.span = schema.span.to(self.prev_span());
        Ok(StructColumnField {
            span: start.to(schema.span),
            name: None,
            schema,
        })
    }

    fn parse_field_attributes(&mut self) -> Result<Option<ColumnAttributeList>> {
        if !self.at(kw::NOT) {
            return Ok(None);
        }
        let span = self.bump().to(self.expect(kw::NULL)?);
        Ok(Some(ColumnAttributeList {
            attributes: vec![ColumnAttribute::NotNull(span)],
            span,
        }))
    }

    fn parse_column_attributes(&mut self) -> Result<Option<ColumnAttributeList>> {
        let mut attributes: Vec<ColumnAttribute> = Vec::new();
        let start = self.span();
        loop {
            if let Some(not) = self.eat_span(kw::NOT) {
                if self.at(kw::NULL) {
                    attributes.push(ColumnAttribute::NotNull(not.to(self.bump())));
                } else if !attributes.is_empty() && self.at(kw::ENFORCED) {
                    let clause = not.to(self.bump());
                    self.apply_constraint_enforcement(&mut attributes, false, clause)?;
                } else if attributes.is_empty() {
                    return Err(self.expected(kw::NULL));
                } else {
                    return Err(self.expected_one_of(&["ENFORCED", "NULL"]));
                }
            } else if self.at(kw::HIDDEN) {
                attributes.push(ColumnAttribute::Hidden(self.bump()));
            } else if let Some(primary) = self.eat_span(kw::PRIMARY) {
                let key = self.expect(kw::KEY)?;
                attributes.push(ColumnAttribute::PrimaryKey {
                    enforced: true,
                    span: primary.to(key),
                });
            } else if self.at(kw::REFERENCES) || (self.at(kw::CONSTRAINT) && self.identifier_at(1))
            {
                let start = self.span();
                let constraint_name =
                    self.parse_after_keyword(kw::CONSTRAINT, Self::parse_identifier)?;
                let reference = self.parse_foreign_key_reference()?;
                attributes.push(ColumnAttribute::ForeignKey {
                    span: start.to(reference.span),
                    constraint_name,
                    reference,
                });
            } else if !attributes.is_empty() && self.at(kw::ENFORCED) {
                let clause = self.bump();
                self.apply_constraint_enforcement(&mut attributes, true, clause)?;
            } else {
                break;
            }
        }
        if attributes.is_empty() {
            return Ok(None);
        }
        Ok(Some(ColumnAttributeList {
            span: start.to(self.prev_span()),
            attributes,
        }))
    }

    fn apply_constraint_enforcement(
        &self,
        attributes: &mut [ColumnAttribute],
        enforced: bool,
        clause: Span,
    ) -> Result<()> {
        match attributes.last_mut() {
            Some(ColumnAttribute::PrimaryKey {
                enforced: flag,
                span,
            }) => {
                *flag = enforced;
                *span = span.to(clause);
            }
            Some(ColumnAttribute::ForeignKey {
                reference, span, ..
            }) => {
                reference.enforced = enforced;
                *span = span.to(clause);
            }
            _ => {
                return Err(self.error_unprefixed(
                    clause,
                    "Syntax error: Unexpected constraint enforcement clause",
                ));
            }
        }
        Ok(())
    }

    fn at_generated_column_info(&self) -> bool {
        self.at(kw::AS)
            || (self.at(kw::GENERATED)
                && (self.at_nth(1, kw::AS) || self.at_nth(1, kw::ALWAYS) || self.at_nth(1, kw::BY)))
    }

    fn at_generated_column_info_after_type(&self) -> bool {
        self.at(kw::AS) || self.at(kw::GENERATED)
    }

    fn parse_column_info(&mut self) -> Result<Option<ColumnInfo>> {
        if self.at_generated_column_info_after_type() {
            let generated = self.parse_generated_column_info()?;
            if let Some(default) = self.eat_span(kw::DEFAULT) {
                return Err(self.both_default_and_generated(default));
            }
            return Ok(Some(ColumnInfo::Generated(generated)));
        }
        if self.at(kw::DEFAULT) {
            let value = self.parse_default_column_info()?;
            if self.at_generated_column_info_after_type() {
                let generated = self.span();
                self.parse_generated_column_info()?;
                return Err(self.both_default_and_generated(generated));
            }
            return Ok(Some(ColumnInfo::Default(value)));
        }
        Ok(None)
    }

    pub(super) fn parse_default_column_info(&mut self) -> Result<Expr> {
        self.bump();
        self.parse_expr(0)
    }

    fn both_default_and_generated(&self, at: Span) -> Error {
        self.error_unprefixed(
            at,
            "Syntax error: \"DEFAULT\" and \"[GENERATED [ALWAYS | BY DEFAULT]] AS\" clauses \
             must not be both provided for the column",
        )
    }

    fn parse_generated_column_info(&mut self) -> Result<GeneratedColumnInfo> {
        let start = self.span();
        let generated_mode = if self.eat(kw::AS) {
            GeneratedMode::Always
        } else {
            self.bump();
            self.parse_generated_mode_after_keyword()?
        };

        if self.at(kw::IDENTITY) {
            return self.identity_generated(start, generated_mode);
        }

        if !self.eat(TokenKind::LParen) {
            return Err(self.expected_one_of(&["(", "IDENTITY"]));
        }
        let value = self.parse_expr(0)?;
        self.expect(TokenKind::RParen)?;
        let stored_mode = if self.eat(kw::STORED) {
            if self.eat(kw::VOLATILE) {
                StoredMode::StoredVolatile
            } else {
                StoredMode::Stored
            }
        } else {
            StoredMode::NonStored
        };
        Ok(GeneratedColumnInfo {
            span: start.to(self.prev_span()),
            value: GeneratedColumnValue::Expr(value),
            generated_mode,
            stored_mode,
        })
    }

    pub(super) fn parse_generated_mode_after_keyword(&mut self) -> Result<GeneratedMode> {
        if self.eat(kw::BY) {
            self.expect(kw::DEFAULT)?;
            self.expect(kw::AS)?;
            return Ok(GeneratedMode::ByDefault);
        }
        if self.eat(kw::ALWAYS) {
            self.expect(kw::AS)?;
            return Ok(GeneratedMode::Always);
        }
        if self.eat(kw::AS) {
            return Ok(GeneratedMode::Always);
        }
        Err(self.expected_one_of(&["ALWAYS", "AS", "BY"]))
    }

    pub(super) fn identity_generated(
        &mut self,
        start: Span,
        generated_mode: GeneratedMode,
    ) -> Result<GeneratedColumnInfo> {
        let identity = self.parse_identity_column_info()?;
        Ok(GeneratedColumnInfo {
            span: start.to(identity.span),
            value: GeneratedColumnValue::Identity(Box::new(identity)),
            generated_mode,
            stored_mode: StoredMode::NonStored,
        })
    }

    fn parse_identity_column_info(&mut self) -> Result<IdentityColumnInfo> {
        let start = self.expect(kw::IDENTITY)?;
        self.expect(TokenKind::LParen)?;
        let start_with = self.parse_identity_bound(&[kw::START, kw::WITH])?;
        let increment_by = self.parse_identity_bound(&[kw::INCREMENT, kw::BY])?;
        let max_value = self.parse_identity_bound(&[kw::MAXVALUE])?;
        let min_value = self.parse_identity_bound(&[kw::MINVALUE])?;
        self.eat_identity_cycling_clause();
        let end = self.expect(TokenKind::RParen)?;
        Ok(IdentityColumnInfo {
            start_with,
            increment_by,
            max_value,
            min_value,
            span: start.to(end),
        })
    }

    fn eat_identity_cycling_clause(&mut self) {
        if self.eat(kw::CYCLE) {
            return;
        }
        if self.at(kw::NO) && self.at_nth(1, kw::CYCLE) {
            self.bump();
            self.bump();
        }
    }

    fn parse_identity_bound(&mut self, words: &[Keyword]) -> Result<Option<IdentityColumnBound>> {
        let Some(start) = self.eat_span(words[0]) else {
            return Ok(None);
        };
        if let Some(&second) = words.get(1) {
            self.expect(second)?;
        }
        let value = self.parse_signed_numerical_literal()?;
        Ok(Some(IdentityColumnBound {
            span: start.to(value.span_with_parentheses()),
            value,
        }))
    }

    fn at_numeric_literal(&self) -> bool {
        matches!(self.kind(), TokenKind::IntLiteral | TokenKind::FloatLiteral)
    }

    fn parse_signed_numerical_literal(&mut self) -> Result<Expr> {
        if self.at(TokenKind::Minus) {
            let minus = self.bump();
            if !self.at_numeric_literal() {
                return Err(self.unexpected());
            }
            let operand = self.parse_atom()?;
            return Ok(Expr::Unary {
                op: UnaryOp::Minus,
                span: minus.to(operand.span_with_parentheses()),
                operand: Spine::new(operand),
            });
        }
        if self.at_numeric_literal() {
            return self.parse_atom();
        }
        if let Some(kind @ (TypedLiteralKind::Numeric | TypedLiteralKind::BigNumeric)) =
            self.typed_literal_at_cursor()
        {
            return self.parse_typed_literal(kind);
        }
        Err(self.unexpected())
    }
}

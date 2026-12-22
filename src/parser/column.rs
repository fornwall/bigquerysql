use super::Parser;
use crate::ast::*;
use crate::error::{Error, Result, Span};
use crate::lexer::keyword::{Keyword, kw};
use crate::lexer::token::TokenKind;

fn column_schema(kind: ColumnSchemaKind, span: Span) -> ColumnSchema {
    ColumnSchema {
        kind,
        parameters: None,
        collate: None,
        info: None,
        attributes: None,
        options: None,
        span,
    }
}

impl Parser<'_> {
    pub(super) fn parse_optional_table_element_list(&mut self) -> Result<Option<TableElementList>> {
        self.parse_at(TokenKind::LParen, Self::parse_table_element_list)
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

        let rparen = self.expect_list_close(TokenKind::RParen)?;
        Ok(TableElementList {
            items: elements,
            span: lparen.to(rparen),
        })
    }

    fn parse_table_element(&mut self) -> Result<TableElement> {
        let constraint = |constraint| Ok(TableElement::Constraint(Box::new(constraint)));
        if self.at_pair(kw::PRIMARY, kw::KEY)
            || self.at_pair(kw::CHECK, TokenKind::LParen)
            || self.at_pair(kw::FOREIGN, kw::KEY)
        {
            return constraint(self.parse_constraint_spec(self.span(), None)?);
        }
        if self.at_identifier() && self.identifier_at(1) && self.at_nth(2, [kw::CHECK, kw::FOREIGN])
        {
            let is_constraint = self.at(kw::CONSTRAINT);
            let keyword = self.bump();
            let name = self.parse_identifier()?;
            let spec = self.parse_constraint_spec(keyword, Some(name))?;
            if is_constraint {
                return constraint(spec);
            }
            let message = match spec {
                TableConstraint::Check(_) => {
                    "Syntax error: Expected CONSTRAINT for check constraint definition. \
                     Check constraints on columns are not supported. Define check \
                     constraints as table elements instead"
                }
                _ => "Syntax error: Expected CONSTRAINT for foreign key definition",
            };
            return Err(self.error_unprefixed(keyword, message));
        }
        let type_is_optional = !self.at([kw::PRIMARY, kw::FOREIGN, kw::CHECK]);
        let column = self.parse_column_definition(type_is_optional)?;
        Ok(TableElement::Column(Box::new(column)))
    }

    pub(super) fn parse_column_definition(
        &mut self,
        type_is_optional: bool,
    ) -> Result<ColumnDefinition> {
        let is_named_constraint = self.at(kw::CONSTRAINT);
        let name = self.parse_identifier()?;
        let type_is_omitted = type_is_optional
            && !(is_named_constraint && self.at_identifier())
            && self.at_column_definition_without_type();
        let mut schema = if type_is_omitted {
            column_schema(ColumnSchemaKind::Inferred, self.empty_span_after_prev())
        } else {
            self.parse_table_column_schema()?
        };
        schema.attributes = self.parse_column_attributes()?;
        schema.options = self.parse_optional_options_list()?;
        schema.span.end = schema.span.end.max(self.prev_span().end);
        let span = name.span.to(schema.span);
        Ok(ColumnDefinition { name, schema, span })
    }

    /// Whether the tokens after a column's name continue its definition rather than name its
    /// type, which a nonreserved keyword can also do.
    fn at_column_definition_without_type(&self) -> bool {
        match self.kind().keyword() {
            Some(kw::FILL) => self.at_nth(1, kw::USING),
            Some(kw::PRIMARY) => self.at_nth(1, kw::KEY),
            Some(kw::REFERENCES) => {
                self.identifier_at(1) && self.at_nth(2, [TokenKind::Dot, TokenKind::LParen])
            }
            Some(kw::OPTIONS) => self.at_nth(1, TokenKind::LParen),
            Some(kw::HIDDEN) => self.may_follow_column_schema(1),
            Some(kw::CONSTRAINT) => self.identifier_at(1) && self.at_nth(2, kw::REFERENCES),
            _ => self.may_follow_column_schema(0),
        }
    }

    fn may_follow_column_schema(&self, offset: usize) -> bool {
        self.at_nth(
            offset,
            [
                TokenKind::Comma,
                TokenKind::RParen,
                TokenKind::Semicolon,
                TokenKind::Eof,
            ],
        ) || self.at_nth(
            offset,
            [
                kw::NOT,
                kw::PRECEDING,
                kw::FOLLOWING,
                kw::FILL,
                kw::PRIMARY,
                kw::REFERENCES,
                kw::OPTIONS,
                kw::HIDDEN,
                kw::CONSTRAINT,
            ],
        )
    }

    fn parse_table_column_schema(&mut self) -> Result<ColumnSchema> {
        if self.at(kw::AS) || self.at_pair(kw::GENERATED, [kw::AS, kw::ALWAYS, kw::BY]) {
            let generated = self.parse_generated_column_info()?;
            let mut schema = column_schema(ColumnSchemaKind::Inferred, generated.span);
            schema.info = Some(Box::new(ColumnInfo::Generated(generated)));
            return Ok(schema);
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
            let mut schema = column_schema(p.parse_column_schema_kind()?, start);
            schema.parameters = p.parse_type_parameters()?;
            schema.span = start.to(p.prev_span());
            Ok(schema)
        })
    }

    fn parse_column_schema_kind(&mut self) -> Result<ColumnSchemaKind> {
        match self.kind().keyword() {
            Some(kw::ARRAY) => self
                .parse_template(Self::parse_field_schema)
                .map(|element| ColumnSchemaKind::Array(Box::new(element))),
            Some(kw::RANGE) => self
                .parse_template(Self::parse_field_schema)
                .map(|element| ColumnSchemaKind::Range(Box::new(element))),
            Some(kw::STRUCT) => self
                .parse_template(|p| p.parse_struct_fields(Self::parse_struct_column_field))
                .map(ColumnSchemaKind::Struct),
            Some(kw::MAP) if self.at_nth(1, TokenKind::Lt) => self
                .parse_template(|p| p.parse_map_key_and_value(Self::parse_field_schema))
                .map(|(key, value)| ColumnSchemaKind::Map { key, value }),
            _ => self.parse_simple_type_name().map(ColumnSchemaKind::Simple),
        }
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
        let start = self.span();
        let is_named = self.at_identifier() && self.at_type_start(1);
        let name = self.parse_if(is_named, Self::parse_identifier)?;
        let schema = if is_named {
            self.parse_field_schema()?
        } else {
            let mut schema = self.parse_column_schema_inner()?;
            schema.collate = self.parse_collate_clause()?.map(Box::new);
            schema.attributes = self.parse_field_attributes()?;
            schema.span = schema.span.to(self.prev_span());
            schema
        };
        Ok(StructColumnField {
            name,
            schema,
            span: start.to(self.prev_span()),
        })
    }

    fn parse_field_attributes(&mut self) -> Result<Option<ColumnAttributeList>> {
        self.parse_at(kw::NOT, |p| {
            let span = p.bump().to(p.expect(kw::NULL)?);
            Ok(ColumnAttributeList {
                items: vec![ColumnAttribute::NotNull { span }],
                span,
            })
        })
    }

    fn parse_column_attributes(&mut self) -> Result<Option<ColumnAttributeList>> {
        let mut attributes: Vec<ColumnAttribute> = Vec::new();
        let start = self.span();
        loop {
            if let Some(not) = self.eat_span(kw::NOT) {
                if self.at(kw::NULL) {
                    attributes.push(ColumnAttribute::NotNull {
                        span: not.to(self.bump()),
                    });
                } else if !attributes.is_empty() && self.at(kw::ENFORCED) {
                    let clause = not.to(self.bump());
                    self.apply_constraint_enforcement(&mut attributes, false, clause)?;
                } else if attributes.is_empty() {
                    return Err(self.expected(kw::NULL));
                } else {
                    return Err(self.expected_one_of(&["ENFORCED", "NULL"]));
                }
            } else if self.at(kw::HIDDEN) {
                attributes.push(ColumnAttribute::Hidden { span: self.bump() });
            } else if let Some(primary) = self.eat_span(kw::PRIMARY) {
                let key = self.expect(kw::KEY)?;
                attributes.push(ColumnAttribute::PrimaryKey {
                    enforced: true,
                    span: primary.to(key),
                });
            } else if self.at(kw::REFERENCES) || (self.at(kw::CONSTRAINT) && self.identifier_at(1))
            {
                let start = self.span();
                let constraint_name = self.parse_after(kw::CONSTRAINT, Self::parse_identifier)?;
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
            items: attributes,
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

    fn parse_column_info(&mut self) -> Result<Option<ColumnInfo>> {
        const GENERATED: [Keyword; 2] = [kw::AS, kw::GENERATED];
        if self.at(GENERATED) {
            let generated = self.parse_generated_column_info()?;
            if self.at(kw::DEFAULT) {
                return Err(self.both_default_and_generated(self.span()));
            }
            return Ok(Some(ColumnInfo::Generated(generated)));
        }
        let default = self.parse_after(kw::DEFAULT, |p| p.parse_expr(0))?;
        if default.is_some() && self.at(GENERATED) {
            let generated = self.span();
            self.parse_generated_column_info()?;
            return Err(self.both_default_and_generated(generated));
        }
        Ok(default.map(ColumnInfo::Default))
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
            self.parse_generated_mode()?
        };

        if self.at(kw::IDENTITY) {
            return self.parse_identity_column_info(start, generated_mode);
        }
        if !self.at(TokenKind::LParen) {
            return Err(self.expected_one_of(&["(", "IDENTITY"]));
        }
        let (value, _) = self.parse_expr_in_parens()?;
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

    /// Parses `AS`, `ALWAYS AS` or `BY DEFAULT AS`.
    pub(super) fn parse_generated_mode(&mut self) -> Result<GeneratedMode> {
        if self.eat(kw::BY) {
            self.expect_all(&[kw::DEFAULT, kw::AS])?;
            return Ok(GeneratedMode::ByDefault);
        }
        if self.eat(kw::ALWAYS) {
            self.expect(kw::AS)?;
        } else if !self.eat(kw::AS) {
            return Err(self.expected([kw::ALWAYS, kw::AS, kw::BY]));
        }
        Ok(GeneratedMode::Always)
    }

    pub(super) fn parse_identity_column_info(
        &mut self,
        start: Span,
        generated_mode: GeneratedMode,
    ) -> Result<GeneratedColumnInfo> {
        let identity = self.expect(kw::IDENTITY)?;
        self.expect(TokenKind::LParen)?;
        let mut identity = IdentityColumnInfo {
            start_with: self
                .parse_identity_value(&[kw::START, kw::WITH])?
                .map(|(value, span)| IdentityColumnStartWith { value, span }),
            increment_by: self
                .parse_identity_value(&[kw::INCREMENT, kw::BY])?
                .map(|(value, span)| IdentityColumnIncrementBy { value, span }),
            max_value: self
                .parse_identity_value(&[kw::MAXVALUE])?
                .map(|(value, span)| IdentityColumnMaxValue { value, span }),
            min_value: self
                .parse_identity_value(&[kw::MINVALUE])?
                .map(|(value, span)| IdentityColumnMinValue { value, span }),
            is_cycling: self.eat(kw::CYCLE),
            span: identity,
        };
        if !identity.is_cycling {
            self.eat_pair(kw::NO, kw::CYCLE);
        }
        identity.span = identity.span.to(self.expect(TokenKind::RParen)?);
        Ok(GeneratedColumnInfo {
            span: start.to(identity.span),
            value: GeneratedColumnValue::Identity(Box::new(identity)),
            generated_mode,
            stored_mode: StoredMode::NonStored,
        })
    }

    /// Parses the value after `words`, and returns the span with them.
    fn parse_identity_value(&mut self, words: &[Keyword]) -> Result<Option<(Expr, Span)>> {
        self.parse_at(words[0], |p| {
            let start = p.span();
            p.expect_all(words)?;
            let value = p.parse_signed_numerical_literal()?;
            Ok((value, start.to(p.prev_span())))
        })
    }

    fn parse_signed_numerical_literal(&mut self) -> Result<Expr> {
        const NUMBER: [TokenKind; 2] = [TokenKind::IntLiteral, TokenKind::FloatLiteral];
        if let Some(minus) = self.eat_span(TokenKind::Minus) {
            if !self.at(NUMBER) {
                return Err(self.unexpected());
            }
            let operand = self.parse_atom()?;
            return Ok(Expr::Unary {
                op: UnaryOp::Minus,
                span: minus.to(operand.span_with_parentheses()),
                operand: Spine::new(operand),
            });
        }
        if self.at(NUMBER) {
            return self.parse_atom();
        }
        match self.typed_literal_at_cursor() {
            Some(kind @ (TypedLiteralKind::Numeric | TypedLiteralKind::BigNumeric)) => {
                self.parse_typed_literal(kind)
            }
            _ => Err(self.unexpected()),
        }
    }
}

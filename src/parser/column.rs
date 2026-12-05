use super::Parser;
use crate::ast::*;
use crate::error::{Error, Result, Span};
use crate::lexer::keyword::{KeywordId, id, kw};
use crate::lexer::token::TokenKind;
use crate::parser::expected::Expectation;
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
        self.parse_if(self.at_lparen(), Self::parse_table_element_list)
    }

    pub(super) fn parse_table_element_list(&mut self) -> Result<TableElementList> {
        let lparen = self.expect_token(&TokenKind::LParen)?;

        if self.at_rparen() {
            return Err(
                self.error_unprefixed(self.span(), "A table must define at least one column.")
            );
        }

        let mut elements = vec![self.parse_table_element()?];
        while self.eat_token(&TokenKind::Comma) {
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
        if self.at_unreserved(kw!("primary")) && self.peek_unreserved(1, kw!("key")) {
            return Ok(TableElement::Constraint(Box::new(
                TableConstraint::PrimaryKey(self.parse_primary_key_spec(None)?),
            )));
        }
        if self.at_table_constraint_spec(0) {
            return Ok(TableElement::Constraint(Box::new(
                self.parse_table_constraint_spec(None)?,
            )));
        }
        if self.at_identifier() && self.peek_identifier(1) && self.at_table_constraint_spec_head(2)
        {
            let keyword = self.span();
            let is_constraint = self.at_unreserved(kw!("constraint"));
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
        let type_omission = if self.at_unreserved(kw!("primary"))
            || self.at_unreserved(kw!("foreign"))
            || self.at_unreserved(kw!("check"))
        {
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
        let name_is_constraint_keyword = self.at_unreserved(kw!("constraint"));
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
        if self.at_unreserved(kw!("fill")) {
            return self.peek_reserved(1, kw!("using"));
        }
        if self.at_unreserved(kw!("primary")) {
            return self.peek_unreserved(1, kw!("key"));
        }
        if self.at_unreserved(kw!("references")) {
            return self.peek_identifier(1)
                && matches!(self.peek_kind(2), Some(TokenKind::Dot | TokenKind::LParen));
        }
        if self.at_unreserved(kw!("options")) {
            return self.peek_token(1, &TokenKind::LParen);
        }
        if self.at_unreserved(kw!("hidden")) {
            return self.at_table_column_schema_follow(1);
        }
        if self.at_unreserved(kw!("constraint")) {
            return self.peek_identifier(1) && self.peek_unreserved(2, kw!("references"));
        }
        true
    }

    fn at_table_column_schema_follow(&self, offset: usize) -> bool {
        matches!(
            self.peek_kind(offset),
            Some(
                TokenKind::Comma
                    | TokenKind::RParen
                    | TokenKind::Semicolon
                    | TokenKind::Eof
                    | TokenKind::Keyword(id::NOT | id::PRECEDING | id::FOLLOWING)
            )
        ) || [
            kw!("fill"),
            kw!("primary"),
            kw!("references"),
            kw!("options"),
            kw!("hidden"),
            kw!("constraint"),
        ]
        .iter()
        .any(|&word| self.peek_unreserved(offset, word))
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
        if self.at_reserved(kw!("array")) {
            return self.parse_element_column_schema(ColumnSchemaKind::Array);
        }
        if self.at_reserved(kw!("range")) {
            return self.parse_element_column_schema(ColumnSchemaKind::Range);
        }
        if self.eat_reserved(kw!("struct")) {
            self.expect_token(&TokenKind::Lt)?;
            let fields = self.parse_template_field_list(Parser::parse_struct_column_field)?;
            self.expect_template_close()?;
            return Ok(ColumnSchemaKind::Struct(fields));
        }
        if self.at_unreserved(kw!("map")) && self.peek_token(1, &TokenKind::Lt) {
            return self.parse_map_column_schema();
        }
        if let Some(span) = self.eat_reserved_span(kw!("interval")) {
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
        self.expect_token(&TokenKind::Comma)?;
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
        if !self.at_reserved(kw!("not")) {
            return Ok(None);
        }
        let span = self.bump().to(self.expect_reserved(kw!("null"))?);
        Ok(Some(ColumnAttributeList {
            attributes: vec![ColumnAttribute::NotNull(span)],
            span,
        }))
    }

    fn parse_column_attributes(&mut self) -> Result<Option<ColumnAttributeList>> {
        let mut attributes: Vec<ColumnAttribute> = Vec::new();
        let start = self.span();
        loop {
            if let Some(not) = self.eat_reserved_span(kw!("not")) {
                if self.at_reserved(kw!("null")) {
                    attributes.push(ColumnAttribute::NotNull(not.to(self.bump())));
                } else if !attributes.is_empty() && self.at_unreserved(kw!("enforced")) {
                    let clause = not.to(self.bump());
                    self.apply_constraint_enforcement(&mut attributes, false, clause)?;
                } else if attributes.is_empty() {
                    return Err(self.expected_kw("null"));
                } else {
                    return Err(self.expected_one_of(&[
                        Expectation::Keyword("enforced"),
                        Expectation::Keyword("null"),
                    ]));
                }
            } else if self.at_unreserved(kw!("hidden")) {
                attributes.push(ColumnAttribute::Hidden(self.bump()));
            } else if let Some(primary) = self.eat_unreserved_span(kw!("primary")) {
                let key = self.expect_unreserved(kw!("key"))?;
                attributes.push(ColumnAttribute::PrimaryKey {
                    enforced: true,
                    span: primary.to(key),
                });
            } else if self.at_unreserved(kw!("references"))
                || (self.at_unreserved(kw!("constraint")) && self.peek_identifier(1))
            {
                let start = self.span();
                let is_named = self.eat_unreserved(kw!("constraint"));
                let constraint_name = self.parse_if(is_named, Self::parse_identifier)?;
                let reference = self.parse_foreign_key_reference()?;
                attributes.push(ColumnAttribute::ForeignKey {
                    span: start.to(reference.span),
                    constraint_name,
                    reference,
                });
            } else if !attributes.is_empty() && self.at_unreserved(kw!("enforced")) {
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
        self.at_reserved(kw!("as"))
            || (self.at_unreserved(kw!("generated"))
                && (self.peek_reserved(1, kw!("as"))
                    || self.peek_unreserved(1, kw!("always"))
                    || self.peek_reserved(1, kw!("by"))))
    }

    fn at_generated_column_info_after_type(&self) -> bool {
        self.at_reserved(kw!("as")) || self.at_unreserved(kw!("generated"))
    }

    fn parse_column_info(&mut self) -> Result<Option<ColumnInfo>> {
        if self.at_generated_column_info_after_type() {
            let generated = self.parse_generated_column_info()?;
            if let Some(default) = self.eat_reserved_span(kw!("default")) {
                return Err(self.both_default_and_generated(default));
            }
            return Ok(Some(ColumnInfo::Generated(generated)));
        }
        if self.at_reserved(kw!("default")) {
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
        let generated_mode = if self.eat_reserved(kw!("as")) {
            GeneratedMode::Always
        } else {
            self.bump();
            self.parse_generated_mode_after_keyword()?
        };

        if self.at_unreserved(kw!("identity")) {
            return self.identity_generated(start, generated_mode);
        }

        if !self.eat_token(&TokenKind::LParen) {
            return Err(
                self.expected_one_of(&[Expectation::Token("("), Expectation::Keyword("identity")])
            );
        }
        let value = self.parse_expr(0)?;
        self.expect_token(&TokenKind::RParen)?;
        let stored_mode = if self.eat_unreserved(kw!("stored")) {
            if self.eat_unreserved(kw!("volatile")) {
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
        if self.eat_reserved(kw!("by")) {
            self.expect_reserved(kw!("default"))?;
            self.expect_reserved(kw!("as"))?;
            return Ok(GeneratedMode::ByDefault);
        }
        if self.eat_unreserved(kw!("always")) {
            self.expect_reserved(kw!("as"))?;
            return Ok(GeneratedMode::Always);
        }
        if self.eat_reserved(kw!("as")) {
            return Ok(GeneratedMode::Always);
        }
        Err(self.expected_one_of(&[
            Expectation::Keyword("always"),
            Expectation::Keyword("as"),
            Expectation::Keyword("by"),
        ]))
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
        let start = self.expect_unreserved(kw!("identity"))?;
        self.expect_token(&TokenKind::LParen)?;
        let start_with = self.parse_identity_bound(&[kw!("start"), kw!("with")])?;
        let increment_by = self.parse_identity_bound(&[kw!("increment"), kw!("by")])?;
        let max_value = self.parse_identity_bound(&[kw!("maxvalue")])?;
        let min_value = self.parse_identity_bound(&[kw!("minvalue")])?;
        self.eat_identity_cycling_clause();
        let end = self.expect_token(&TokenKind::RParen)?;
        Ok(IdentityColumnInfo {
            start_with,
            increment_by,
            max_value,
            min_value,
            span: start.to(end),
        })
    }

    fn eat_identity_cycling_clause(&mut self) {
        if self.eat_unreserved(kw!("cycle")) {
            return;
        }
        if self.at_reserved(kw!("no")) && self.peek_unreserved(1, kw!("cycle")) {
            self.bump();
            self.bump();
        }
    }

    fn parse_identity_bound(&mut self, words: &[KeywordId]) -> Result<Option<IdentityColumnBound>> {
        let Some(start) = self.eat_unreserved_span(words[0]) else {
            return Ok(None);
        };
        if let Some(&second) = words.get(1) {
            self.expect_reserved(second)?;
        }
        let value = self.parse_signed_numerical_literal()?;
        Ok(Some(IdentityColumnBound {
            span: start.to(value.span()),
            value,
        }))
    }

    fn at_numeric_literal(&self) -> bool {
        matches!(
            self.kind(),
            TokenKind::IntLiteral | TokenKind::FloatLiteral { .. }
        )
    }

    fn parse_signed_numerical_literal(&mut self) -> Result<Expr> {
        if self.at_token(&TokenKind::Minus) {
            let minus = self.bump();
            if !self.at_numeric_literal() {
                return Err(self.unexpected());
            }
            let operand = self.parse_atom()?;
            return Ok(Expr::Unary {
                op: UnaryOp::Minus,
                span: minus.to(operand.span()),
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

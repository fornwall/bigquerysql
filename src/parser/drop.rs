use super::{Parser, deferred_survives, raise_deferred};
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;

impl Parser<'_> {
    pub(super) fn parse_undrop_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        let (kind, kind_span) = self.expect_schema_object_kind()?;
        let mut unsupported = (kind != SchemaObjectKind::Schema).then(|| {
            let message = format!("UNDROP {} is not supported", kind.name());
            self.error_unprefixed(kind_span, message)
        });
        let statement = deferred_survives(&mut unsupported, self.parse_undrop_object(start))?;
        raise_deferred(unsupported)?;
        Ok(statement)
    }

    fn parse_undrop_object(&mut self, start: Span) -> Result<Statement> {
        Ok(UndropStatement {
            is_if_not_exists: self.parse_if_not_exists()?,
            name: self.parse_path_expression()?,
            for_system_time: self.parse_optional_for_system_time()?,
            options: self.parse_optional_options_list()?,
            span: start.to(self.prev_span()),
        }
        .into())
    }

    pub(super) fn parse_drop_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        match self.kind().keyword() {
            Some(kw::PRIVILEGE) => self.parse_drop_privilege_restriction(start),
            Some(kw::ROW) => self.parse_drop_row_access_policy(start),
            Some(kw::ALL) => self.parse_drop_all_row_access_policies(start),
            Some(kw::SNAPSHOT) => {
                self.bump();
                self.expect(kw::TABLE)?;
                Ok(DropObjectStatement {
                    kind: SchemaObjectKind::SnapshotTable,
                    is_if_exists: self.parse_if_exists()?,
                    name: self.parse_maybe_dashed_path_expression()?,
                    parameters: None,
                    target: None,
                    span: start.to(self.prev_span()),
                }
                .into())
            }
            Some(kw::TABLE) => self.parse_drop_table(start),
            _ if self.at_generic_entity_type() => self.parse_drop_entity(start),
            _ => self.parse_drop_schema_object(start),
        }
    }

    fn parse_drop_table(&mut self, start: Span) -> Result<Statement> {
        self.bump();
        let is_table_function = self.eat(kw::FUNCTION);
        let is_if_exists = self.parse_if_exists()?;
        let name = self.parse_maybe_dashed_path_expression()?;
        let span = start.to(name.span);
        if self.at(TokenKind::LParen) {
            let mut error = Some(if is_table_function {
                self.error(
                    self.span(),
                    "Parameters are not supported for DROP TABLE FUNCTION because table \
                     functions don't support overloading",
                )
            } else {
                self.unexpected()
            });
            deferred_survives(&mut error, self.parse_function_parameters())?;
            raise_deferred(error)?;
        }
        Ok(if is_table_function {
            DropObjectStatement {
                kind: SchemaObjectKind::TableFunction,
                name,
                parameters: None,
                target: None,
                is_if_exists,
                span,
            }
            .into()
        } else {
            DropStatement {
                object_kind: SchemaObjectKind::Table,
                is_if_exists,
                drop_mode: DropMode::Unspecified,
                name,
                span,
            }
            .into()
        })
    }

    fn parse_drop_schema_object(&mut self, start: Span) -> Result<Statement> {
        let (object_kind, kind_span) = self.expect_schema_object_kind()?;
        let mut kind_error = (object_kind == SchemaObjectKind::AggregateFunction).then(|| {
            let message = "DROP AGGREGATE FUNCTION is not supported, use DROP FUNCTION";
            self.error_unprefixed(kind_span, message)
        });
        let is_if_exists = self.parse_if_exists()?;
        let name = self.parse_path_expression()?;

        let mut parameters = None;
        let mut parameters_error = None;
        if self.at(TokenKind::LParen) {
            if matches!(
                object_kind,
                SchemaObjectKind::Function | SchemaObjectKind::AggregateFunction
            ) {
                let parsed = self.parse_function_parameters();
                parameters = Some(deferred_survives(&mut kind_error, parsed)?);
            } else {
                parameters_error = Some(self.error(
                    self.span(),
                    "Parameters are only supported for DROP FUNCTION",
                ));
            }
        }

        let on = self.span();
        let target = self.parse_after(kw::ON, Self::parse_path_expression)?;
        let target_error = (target.is_some() && object_kind.index_type().is_none())
            .then(|| self.on_clause_not_supported("DROP", on.to(self.prev_span()), object_kind));

        let drop_mode = self.eat_choice(&[
            (kw::RESTRICT, DropMode::Restrict),
            (kw::CASCADE, DropMode::Cascade),
        ]);
        let drop_mode_error = drop_mode
            .filter(|_| object_kind != SchemaObjectKind::Schema)
            .map(|mode| {
                let object = object_kind.name();
                let message = format!(
                    "'{}' is not supported for DROP {object}",
                    mode.label().unwrap_or_default()
                );
                self.error(self.prev_span(), message)
            });
        for error in [kind_error, parameters_error, drop_mode_error, target_error] {
            raise_deferred(error)?;
        }

        let span = start.to(self.prev_span());
        Ok(if object_kind.drop_object_node_name().is_some() {
            DropObjectStatement {
                kind: object_kind,
                name,
                parameters,
                target,
                is_if_exists,
                span,
            }
            .into()
        } else {
            DropStatement {
                object_kind,
                is_if_exists,
                drop_mode: drop_mode.unwrap_or(DropMode::Unspecified),
                name,
                span,
            }
            .into()
        })
    }
}

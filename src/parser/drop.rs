use super::Parser;
use crate::ast::*;
use crate::error::Span;
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;

impl Parser<'_> {
    pub(super) fn parse_undrop_statement(&mut self) -> Statement {
        let start = self.bump();
        let (kind, kind_span) = self.expect_schema_object_kind();
        let statement = UndropStatement {
            is_if_not_exists: self.parse_if_not_exists(),
            name: self.parse_path_expression(),
            for_system_time: self.parse_optional_for_system_time(),
            options: self.parse_optional_options_list(),
            span: start.to(self.prev_span()),
        };
        if kind != SchemaObjectKind::Schema {
            let message = format!("UNDROP {} is not supported", kind.name());
            self.fail_unprefixed(kind_span, message);
        }
        statement.into()
    }

    pub(super) fn parse_drop_statement(&mut self) -> Statement {
        let start = self.bump();
        match self.kind().keyword() {
            Some(kw::PRIVILEGE) => self.parse_drop_privilege_restriction(start),
            Some(kw::ROW) => self.parse_drop_row_access_policy(start),
            Some(kw::ALL) => self.parse_drop_all_row_access_policies(start),
            Some(kw::SNAPSHOT) => {
                self.bump();
                self.expect(kw::TABLE);
                DropObjectStatement {
                    kind: SchemaObjectKind::SnapshotTable,
                    is_if_exists: self.parse_if_exists(),
                    name: self.parse_maybe_dashed_path_expression(),
                    parameters: None,
                    target: None,
                    span: start.to(self.prev_span()),
                }
                .into()
            }
            Some(kw::TABLE) => self.parse_drop_table(start),
            _ if self.at_generic_entity_type() => self.parse_drop_entity(start),
            _ => self.parse_drop_schema_object(start),
        }
    }

    fn parse_drop_table(&mut self, start: Span) -> Statement {
        self.bump();
        let is_table_function = self.eat(kw::FUNCTION);
        let is_if_exists = self.parse_if_exists();
        let name = self.parse_maybe_dashed_path_expression();
        let span = start.to(name.span);
        if self.at(TokenKind::LParen) {
            let parameters = self.span();
            self.parse_function_parameters();
            let message = if is_table_function {
                "Parameters are not supported for DROP TABLE FUNCTION because table \
                 functions don't support overloading"
            } else {
                "Unexpected \"(\""
            };
            self.fail(parameters, message);
        }
        if is_table_function {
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
        }
    }

    fn parse_drop_schema_object(&mut self, start: Span) -> Statement {
        let (object_kind, kind_span) = self.expect_schema_object_kind();
        let is_if_exists = self.parse_if_exists();
        let name = self.parse_path_expression();

        let parameters = self.at(TokenKind::LParen).then(|| {
            if !matches!(
                object_kind,
                SchemaObjectKind::Function | SchemaObjectKind::AggregateFunction
            ) {
                let message = "Parameters are only supported for DROP FUNCTION";
                self.fail(self.span(), message);
            }
            self.parse_function_parameters()
        });
        let on = self.span();
        let target = self.eat(kw::ON).then(|| self.parse_path_expression());
        let drop_mode = self.eat_choice(&[
            (kw::RESTRICT, DropMode::Restrict),
            (kw::CASCADE, DropMode::Cascade),
        ]);
        if object_kind == SchemaObjectKind::AggregateFunction {
            let message = "DROP AGGREGATE FUNCTION is not supported, use DROP FUNCTION";
            self.fail_unprefixed(kind_span, message);
        }
        if let Some(mode) = drop_mode
            && object_kind != SchemaObjectKind::Schema
        {
            let mode = mode.label().unwrap_or_default();
            let message = format!("'{mode}' is not supported for DROP {}", object_kind.name());
            self.fail(self.prev_span(), message);
        }
        if let Some(target) = &target
            && object_kind.index_type().is_none()
        {
            self.fail_on_clause("DROP", on.to(target.span), object_kind);
        }

        let span = start.to(self.prev_span());
        if object_kind.drop_object_node_name().is_some() {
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
        }
    }
}

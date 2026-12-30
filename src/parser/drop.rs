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
                self.parse_drop_of_dashed_name(start, SchemaObjectKind::SnapshotTable)
            }
            Some(kw::TABLE) => self.parse_drop_table(start),
            _ if self.at_generic_entity_type() => self.parse_drop_entity(start),
            _ => self.parse_drop_schema_object(start),
        }
    }

    fn parse_drop_table(&mut self, start: Span) -> Statement {
        self.bump();
        let (object_kind, message) = if self.eat(kw::FUNCTION) {
            (
                SchemaObjectKind::TableFunction,
                "Parameters are not supported for DROP TABLE FUNCTION because table \
                 functions don't support overloading",
            )
        } else {
            (SchemaObjectKind::Table, "Unexpected \"(\"")
        };
        let statement = self.parse_drop_of_dashed_name(start, object_kind);
        if self.at(TokenKind::LParen) {
            let parameters = self.span();
            self.parse_function_parameters();
            self.fail(parameters, message);
        }
        statement
    }

    fn parse_drop_of_dashed_name(
        &mut self,
        start: Span,
        object_kind: SchemaObjectKind,
    ) -> Statement {
        DropStatement {
            object_kind,
            is_if_exists: self.parse_if_exists(),
            drop_mode: DropMode::Unspecified,
            name: self.parse_maybe_dashed_path_expression(),
            parameters: None,
            target: None,
            span: start.to(self.prev_span()),
        }
        .into()
    }

    fn parse_drop_schema_object(&mut self, start: Span) -> Statement {
        let (object_kind, kind_span) = self.expect_schema_object_kind();
        let is_if_exists = self.parse_if_exists();
        let name = self.parse_path_expression();

        let parameters = (self.at(TokenKind::LParen)).then(|| self.parse_function_parameters());
        if let Some(parameters) = &parameters
            && !matches!(
                object_kind,
                SchemaObjectKind::Function | SchemaObjectKind::AggregateFunction
            )
        {
            let message = "Parameters are only supported for DROP FUNCTION";
            self.fail(parameters.span, message);
        }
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

        DropStatement {
            object_kind,
            is_if_exists,
            drop_mode: drop_mode.unwrap_or(DropMode::Unspecified),
            name,
            parameters,
            target,
            span: start.to(self.prev_span()),
        }
        .into()
    }
}

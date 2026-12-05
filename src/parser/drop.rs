use super::{Parser, deferred_survives, raise_deferred};
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::kw;

impl Parser<'_> {
    pub(super) fn parse_undrop_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        let Some((object_kind, kind_span)) = self.parse_schema_object_kind()? else {
            return Err(self.unexpected());
        };
        let mut kind_rejected = (object_kind != SchemaObjectKind::Schema).then(|| {
            self.error_unprefixed(
                kind_span,
                format!("UNDROP {} is not supported", object_kind.name()),
            )
        });
        let statement = deferred_survives(&mut kind_rejected, self.parse_undrop_body(start))?;
        raise_deferred(kind_rejected)?;
        Ok(statement.into())
    }

    fn parse_undrop_body(&mut self, start: Span) -> Result<UndropStatement> {
        let is_if_not_exists = self.parse_if_not_exists()?;
        let name = self.parse_path_expression()?;
        let for_system_time = self.parse_at_system_time(None)?;
        let options = self.parse_optional_options_list()?;
        Ok(UndropStatement {
            is_if_not_exists,
            name,
            for_system_time,
            options,
            span: start.to(self.prev_span()),
        })
    }

    pub(super) fn parse_drop_statement(&mut self) -> Result<Statement> {
        let start = self.bump();

        if self.at_unreserved(kw!("privilege")) {
            return self.parse_drop_privilege_restriction(start);
        }
        if self.at_unreserved(kw!("row")) {
            return self.parse_drop_row_access_policy(start);
        }
        if self.at_reserved(kw!("all")) {
            return self.parse_drop_all_row_access_policies(start);
        }
        if self.at_unreserved(kw!("snapshot")) {
            return self.parse_drop_snapshot_table(start);
        }
        if self.at_unreserved(kw!("table")) {
            return self.parse_drop_table(start);
        }
        self.parse_drop_of_object_kind(start)
    }

    fn parse_drop_snapshot_table(&mut self, start: Span) -> Result<Statement> {
        self.bump();
        self.expect_unreserved(kw!("table"))?;
        let is_if_exists = self.parse_if_exists()?;
        let name = self.parse_maybe_dashed_path_expression()?;
        let span = start.to(name.span);
        Ok(DropObjectStatement {
            kind: SchemaObjectKind::SnapshotTable,
            name,
            parameters: None,
            target: None,
            is_if_exists,
            span,
        }
        .into())
    }

    fn parse_drop_table(&mut self, start: Span) -> Result<Statement> {
        self.bump();
        let is_table_function = self.eat_unreserved(kw!("function"));
        let is_if_exists = self.parse_if_exists()?;
        let name = self.parse_maybe_dashed_path_expression()?;

        if self.at_lparen() {
            let mut rejected = Some(if is_table_function {
                self.error(
                    self.span(),
                    "Parameters are not supported for DROP TABLE FUNCTION because table \
                     functions don't support overloading",
                )
            } else {
                self.unexpected()
            });
            deferred_survives(&mut rejected, self.parse_function_parameters())?;
            raise_deferred(rejected)?;
        }

        let span = start.to(name.span);
        let kind = if is_table_function {
            StatementKind::DropObject(Box::new(DropObjectStatement {
                kind: SchemaObjectKind::TableFunction,
                name,
                parameters: None,
                target: None,
                is_if_exists,
                span,
            }))
        } else {
            StatementKind::Drop(Box::new(DropStatement {
                object_kind: SchemaObjectKind::Table,
                is_if_exists,
                drop_mode: DropMode::Unspecified,
                name,
                span,
            }))
        };
        Ok(Statement { kind, span })
    }

    fn parse_drop_of_object_kind(&mut self, start: Span) -> Result<Statement> {
        if self.at_generic_entity_type() {
            return self.parse_drop_entity_tail(start);
        }
        let Some((object_kind, kind_span)) = self.parse_schema_object_kind()? else {
            return Err(self.unexpected());
        };
        let mut aggregate_function = matches!(object_kind, SchemaObjectKind::AggregateFunction)
            .then(|| {
                self.error_unprefixed(
                    kind_span,
                    "DROP AGGREGATE FUNCTION is not supported, use DROP FUNCTION",
                )
            });

        let is_if_exists = self.parse_if_exists()?;
        let name = self.parse_path_expression()?;
        let mut end = name.span;

        let mut parameters = None;
        let mut parameters_rejected = None;
        if self.at_lparen() {
            if matches!(
                object_kind,
                SchemaObjectKind::Function | SchemaObjectKind::AggregateFunction
            ) {
                let parsed =
                    deferred_survives(&mut aggregate_function, self.parse_function_parameters())?;
                end = parsed.span;
                parameters = Some(parsed);
            } else {
                parameters_rejected = Some(self.error(
                    self.span(),
                    "Parameters are only supported for DROP FUNCTION",
                ));
            }
        }

        let on = self.parse_optional_on_target()?;
        if let Some((_, target)) = &on {
            end = target.span;
        }

        let written_drop_mode = if self.at_unreserved(kw!("restrict")) {
            Some((DropMode::Restrict, self.bump()))
        } else if self.at_unreserved(kw!("cascade")) {
            Some((DropMode::Cascade, self.bump()))
        } else {
            None
        };
        let mut drop_mode = DropMode::Unspecified;
        let mut drop_mode_rejected = None;
        if let Some((mode, mode_span)) = written_drop_mode {
            if matches!(object_kind, SchemaObjectKind::Schema) {
                drop_mode = mode;
                end = mode_span;
            } else {
                drop_mode_rejected = Some(self.error(
                    mode_span,
                    format!(
                        "'{}' is not supported for DROP {}",
                        mode.sql(),
                        object_kind.name()
                    ),
                ));
            }
        }

        let allows_on_target = object_kind.index_type().is_some();
        let (target, on_rejected) = match on {
            Some((_, target)) if allows_on_target => (Some(target), None),
            Some((on_span, target)) => (
                Some(target),
                Some(self.on_clause_not_supported("DROP", on_span, object_kind)),
            ),
            None => (None, None),
        };

        for rejected in [
            aggregate_function,
            parameters_rejected,
            drop_mode_rejected,
            on_rejected,
        ] {
            raise_deferred(rejected)?;
        }

        let span = start.to(end);
        let kind = if object_kind.drop_object_node_name().is_some() {
            StatementKind::DropObject(Box::new(DropObjectStatement {
                kind: object_kind,
                name,
                parameters,
                target,
                is_if_exists,
                span,
            }))
        } else {
            StatementKind::Drop(Box::new(DropStatement {
                object_kind,
                is_if_exists,
                drop_mode,
                name,
                span,
            }))
        };
        Ok(Statement { kind, span })
    }
}

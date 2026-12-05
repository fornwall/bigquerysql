use super::Parser;
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::kw;

impl Parser<'_> {
    pub(super) fn parse_alter_statement(&mut self) -> Result<Statement> {
        let start = self.bump();

        if let Some(table_kw) = self.eat_unreserved_span(kw!("table")) {
            let is_table_function = self.eat_unreserved(kw!("function"));
            let is_if_exists = self.parse_if_exists()?;
            let name = self.parse_maybe_dashed_path_expression()?;
            let actions = self.parse_alter_action_list(Self::parse_alter_action)?;
            if is_table_function {
                return Err(
                    self.error_unprefixed(table_kw, "ALTER TABLE FUNCTION is not supported")
                );
            }
            return Ok(self.finish_alter(start, AlterKind::Table, is_if_exists, name, actions));
        }

        if self.at_unreserved(kw!("privilege")) {
            return self.parse_alter_privilege_restriction(start);
        }
        if self.at_unreserved(kw!("row")) {
            return self.parse_alter_row_access_policy(start);
        }
        if self.at_reserved(kw!("all")) {
            return self.parse_alter_all_row_access_policies(start);
        }

        if self.at_generic_entity_type() {
            return self.parse_alter_entity_tail(start);
        }
        let Some((kind, kind_span)) = self.parse_schema_object_kind()? else {
            return Err(self.unexpected());
        };

        let is_if_exists = self.parse_if_exists()?;
        let name = self.parse_path_expression()?;
        let on = self.parse_optional_on_target()?;
        let actions = self.parse_alter_action_list(Self::parse_alter_action)?;

        if let Some(index_type) = kind.index_type() {
            let span = start.to(actions.span);
            return Ok(AlterIndexStatement {
                index_type,
                is_if_exists,
                name,
                table_name: on.map(|(_, target)| target),
                actions,
                span,
            }
            .into());
        }

        let alter_kind = match kind {
            SchemaObjectKind::View => AlterKind::View,
            SchemaObjectKind::MaterializedView => AlterKind::MaterializedView,
            SchemaObjectKind::ApproxView => AlterKind::ApproxView,
            SchemaObjectKind::Schema => AlterKind::Schema,
            SchemaObjectKind::ExternalSchema => AlterKind::ExternalSchema,
            SchemaObjectKind::Database => AlterKind::Database,
            SchemaObjectKind::Connection => AlterKind::Connection,
            SchemaObjectKind::Model => AlterKind::Model,
            SchemaObjectKind::Sequence => AlterKind::Sequence,
            other => {
                return Err(self.error_unprefixed(
                    kind_span,
                    format!("ALTER {} is not supported", other.name()),
                ));
            }
        };

        if let Some((_, target)) = on {
            return Err(self.on_clause_not_supported("ALTER", target.span, kind));
        }

        Ok(self.finish_alter(start, alter_kind, is_if_exists, name, actions))
    }

    fn finish_alter(
        &self,
        start: Span,
        kind: AlterKind,
        is_if_exists: bool,
        name: PathExpression,
        actions: AlterActionList,
    ) -> Statement {
        let span = start.to(actions.span);
        AlterStatement {
            kind,
            is_if_exists,
            name,
            actions,
            span,
        }
        .into()
    }
}

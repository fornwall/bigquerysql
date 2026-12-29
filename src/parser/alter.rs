use super::Parser;
use crate::ast::*;
use crate::lexer::keyword::kw;

impl Parser<'_> {
    pub(super) fn parse_alter_statement(&mut self) -> Statement {
        let start = self.bump();
        if let Some(table) = self.eat_span(kw::TABLE) {
            let is_table_function = self.eat(kw::FUNCTION);
            let is_if_exists = self.parse_if_exists();
            let name = self.parse_maybe_dashed_path_expression();
            let actions = self.parse_alter_action_list(Self::parse_alter_action);
            if is_table_function {
                self.fail_unprefixed(table, "ALTER TABLE FUNCTION is not supported");
            }
            return AlterStatement {
                object: AlterObject::Table,
                is_if_exists,
                name,
                span: start.to(actions.span),
                actions,
            }
            .into();
        }
        match self.kind().keyword() {
            Some(kw::PRIVILEGE) => return self.parse_alter_privilege_restriction(start),
            Some(kw::ROW) => return self.parse_alter_row_access_policy(start),
            Some(kw::ALL) => return self.parse_alter_all_row_access_policies(start),
            _ if self.at_generic_entity_type() => return self.parse_alter_entity(start),
            _ => {}
        }
        let (kind, kind_span) = self.expect_schema_object_kind();
        let is_if_exists = self.parse_if_exists();
        let name = self.parse_path_expression();
        let on = self.eat(kw::ON).then(|| self.parse_path_expression());
        let actions = self.parse_alter_action_list(Self::parse_alter_action);
        let span = start.to(actions.span);

        if let Some(index_type) = kind.index_type() {
            return AlterIndexStatement {
                index_type,
                is_if_exists,
                name,
                table_name: on,
                actions,
                span,
            }
            .into();
        }
        let altered = match kind {
            SchemaObjectKind::View => Ok(AlterObject::View),
            SchemaObjectKind::MaterializedView => Ok(AlterObject::MaterializedView),
            SchemaObjectKind::ApproxView => Err("AlterApproxViewStatement"),
            SchemaObjectKind::Schema => Ok(AlterObject::Schema),
            SchemaObjectKind::ExternalSchema => Ok(AlterObject::ExternalSchema),
            SchemaObjectKind::Database => Err("AlterDatabaseStatement"),
            SchemaObjectKind::Connection => Ok(AlterObject::Connection),
            SchemaObjectKind::Model => Ok(AlterObject::Model),
            SchemaObjectKind::Sequence => Err("AlterSequenceStatement"),
            other => {
                let message = format_args!("ALTER {} is not supported", other.name());
                self.fail_unprefixed(kind_span, message);
                Err(other.name())
            }
        };
        if let Some(target) = on {
            self.fail_on_clause("ALTER", target.span, kind);
        }
        match altered {
            Ok(object) => AlterStatement {
                object,
                is_if_exists,
                name,
                actions,
                span,
            }
            .into(),
            Err(name) => self.not_supported(name, start),
        }
    }
}

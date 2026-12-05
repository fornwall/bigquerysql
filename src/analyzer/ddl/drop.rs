use super::identifier_vector;
use crate::analyzer::Analyzer;
use crate::ast;
use crate::error::{Error, Result, Span};
use crate::product::drop::{DropTarget, drop_target, unsupported_target_type};
use crate::resolved as r;
use crate::types::Type;

fn a_drop_target_the_service_lacks(kind: ast::SchemaObjectKind, span: Span) -> Result<()> {
    match drop_target(kind) {
        DropTarget::Analyzed => Ok(()),
        DropTarget::UnsupportedTargetType => Err(Error::product_restriction(
            Some(span),
            unsupported_target_type(kind),
        )),
        DropTarget::OwnStatement | DropTarget::RefusedByTheParser => unreachable!(
            "`parser::drop` never builds a DropStatement carrying {}",
            kind.name()
        ),
    }
}

impl Analyzer<'_> {
    pub(in crate::analyzer) fn resolve_undrop_for_system_time(
        &mut self,
        for_system_time: &ast::ForVersionClause,
    ) -> Result<r::Expr> {
        let resolved = self.resolve_ddl_snapshot_expression(for_system_time)?;
        let span = for_system_time.expr.span();
        let accepted = *resolved.ty() == Type::Timestamp
            || (*resolved.ty() == Type::String && matches!(resolved, r::Expr::Literal { .. }));
        if accepted {
            return self.a_table_snapshot_read_as_a_timestamp(resolved, span);
        }
        Err(
            crate::analyzer::time_travel::a_snapshot_the_service_reads_for_its_type(
                resolved.ty(),
                span,
            ),
        )
    }

    pub(in crate::analyzer) fn resolve_drop(
        &mut self,
        stmt: &ast::DropStatement,
    ) -> Result<r::Statement> {
        a_drop_target_the_service_lacks(stmt.object_kind, stmt.span)?;
        if stmt.object_kind == ast::SchemaObjectKind::ExternalSchema {
            crate::analyzer::namespace::a_dataset_namespace_the_service_cannot_place(
                &identifier_vector(&stmt.name),
            )?;
        }
        Ok(r::Statement::Drop(r::DropStmt {
            hint_list: Vec::new(),
            object_type: stmt.object_kind.name().to_string(),
            is_if_exists: stmt.is_if_exists,
            name_path: identifier_vector(&stmt.name),
            drop_mode: match stmt.drop_mode {
                ast::DropMode::Unspecified => r::DropMode::Unspecified,
                ast::DropMode::Restrict => r::DropMode::Restrict,
                ast::DropMode::Cascade => r::DropMode::Cascade,
            },
        }))
    }

    pub(in crate::analyzer) fn resolve_drop_of_a_named_relation(
        &mut self,
        stmt: &ast::DropObjectStatement,
    ) -> Result<r::Statement> {
        let hint_list = Vec::new();
        let is_if_exists = stmt.is_if_exists;
        let name_path = identifier_vector(&stmt.name);
        Ok(match stmt.kind {
            ast::SchemaObjectKind::MaterializedView => {
                r::Statement::DropMaterializedView(r::DropMaterializedViewStmt {
                    hint_list,
                    is_if_exists,
                    name_path,
                })
            }
            ast::SchemaObjectKind::SnapshotTable => {
                r::Statement::DropSnapshotTable(r::DropSnapshotTableStmt {
                    hint_list,
                    is_if_exists,
                    name_path,
                })
            }
            other => unreachable!(
                "analyzer::resolve dispatches only MATERIALIZED VIEW and SNAPSHOT TABLE here, \
                 not {}",
                other.name()
            ),
        })
    }
}

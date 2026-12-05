use super::identifier_vector;
use crate::analyzer::Analyzer;
use crate::ast;
use crate::error::{Error, Result, Span};
use crate::product::drop::{DropTarget, drop_target, unsupported_target_type};
use crate::resolved as r;
use crate::types::Type;

fn refuse_unsupported_drop_target(kind: ast::SchemaObjectKind, span: Span) -> Result<()> {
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
            return self.table_snapshot_as_timestamp(resolved, span);
        }
        Err(crate::analyzer::time_travel::snapshot_type_refusal(
            resolved.ty(),
            span,
        ))
    }

    pub(in crate::analyzer) fn resolve_drop(
        &mut self,
        stmt: &ast::DropStatement,
    ) -> Result<r::Statement> {
        refuse_unsupported_drop_target(stmt.object_kind, stmt.span)?;
        if stmt.object_kind == ast::SchemaObjectKind::ExternalSchema {
            crate::analyzer::namespace::refuse_unplaceable_dataset_namespace(&identifier_vector(
                &stmt.name,
            ))?;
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

    pub(in crate::analyzer) fn resolve_drop_relation(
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

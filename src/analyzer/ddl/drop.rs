use super::identifier_vector;
use crate::analyzer::time_travel::check_snapshot_type;
use crate::analyzer::{Analyzer, Scope};
use crate::ast;
use crate::bigquery::statement_type::drop_statement_type;
use crate::bigquery::tables_before_analysis::unsupported_version;
use crate::error::Result;
use crate::resolved as r;

impl Analyzer<'_> {
    /// Resolves the time of a dataset. Unlike that of a table, it is an ordinary expression of the
    /// statement.
    pub(crate) fn resolve_undrop_for_system_time(
        &mut self,
        clause: &ast::ForVersionClause,
    ) -> Result<r::Expr> {
        if let Some(error) = unsupported_version(clause) {
            return Err(error);
        }
        let time =
            self.resolve_expr_in("FOR SYSTEM_TIME AS OF", &clause.expr, &Scope::default())?;
        check_snapshot_type(&time, clause.expr.span())?;
        Ok(self.snapshot_as_timestamp(time))
    }

    pub(crate) fn resolve_drop(&mut self, stmt: &ast::DropStatement) -> Result<r::Statement> {
        if drop_statement_type(stmt.object_kind).is_none() {
            reject!(
                stmt.span,
                "Unsupported target type {} in DROP statement",
                stmt.object_kind.name()
            );
        }
        Ok(r::Statement::Drop(r::DropStmt {
            hint_list: Vec::new(),
            object_type: stmt.object_kind.name().to_string(),
            is_if_exists: stmt.is_if_exists,
            name_path: identifier_vector(&stmt.name),
            drop_mode: stmt.drop_mode,
        }))
    }

    pub(crate) fn resolve_drop_relation(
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
                "analyzer::resolve dispatches only MATERIALIZED VIEW and SNAPSHOT TABLE here, not \
                 {}",
                other.name()
            ),
        })
    }
}

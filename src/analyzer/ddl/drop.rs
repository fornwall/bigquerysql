use super::identifier_vector;
use crate::analyzer::time_travel::check_snapshot_type;
use crate::analyzer::{Analyzer, Scope};
use crate::ast;
use crate::bigquery::DdlVerb;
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

    pub(crate) fn resolve_drop(&self, stmt: &ast::DropStatement) -> Result<r::Statement> {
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

    pub(crate) fn resolve_drop_object(
        &self,
        stmt: &ast::DropObjectStatement,
    ) -> Result<r::Statement> {
        if let Some(index_type) = stmt.kind.index_type() {
            return resolve_drop_index(stmt, index_type);
        }
        if stmt.kind == ast::SchemaObjectKind::Function {
            return self.resolve_drop_function(stmt);
        }
        Ok(r::Statement::Drop(r::DropStmt {
            hint_list: Vec::new(),
            object_type: stmt.kind.name().to_string(),
            is_if_exists: stmt.is_if_exists,
            name_path: identifier_vector(&stmt.name),
            drop_mode: ast::DropMode::Unspecified,
        }))
    }
}

fn resolve_drop_index(
    stmt: &ast::DropObjectStatement,
    index_type: ast::IndexType,
) -> Result<r::Statement> {
    let kind = index_type.check_statement(DdlVerb::Drop, stmt.span)?;
    let Some(target) = &stmt.target else {
        return Err(kind.missing_on_clause(DdlVerb::Drop));
    };
    let [name] = &stmt.name.names[..] else {
        reject!(
            stmt.name.span,
            "The DROP {} statement requires an index name, not a path",
            kind.sql()
        );
    };
    Ok(r::Statement::DropIndex(r::DropIndexStmt {
        hint_list: Vec::new(),
        is_if_exists: stmt.is_if_exists,
        name: name.name.to_string(),
        table_name_path: identifier_vector(target),
        index_type: kind,
    }))
}

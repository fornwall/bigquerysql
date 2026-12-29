use super::identifier_vector;
use crate::analyzer::Analyzer;
use crate::ast;
use crate::bigquery::DdlVerb;
use crate::bigquery::statement_type::drop_statement_type;
use crate::error::Result;
use crate::resolved as r;

impl Analyzer<'_> {
    pub(crate) fn resolve_drop(&self, stmt: &ast::DropStatement) -> Result<r::Statement> {
        if let Some(index_type) = stmt.object_kind.index_type() {
            return resolve_drop_index(stmt, index_type);
        }
        if stmt.object_kind == ast::SchemaObjectKind::Function {
            return self.resolve_drop_function(stmt);
        }
        if drop_statement_type(stmt.object_kind).is_none() {
            reject!(
                stmt.span,
                "Unsupported target type {} in DROP statement",
                stmt.object_kind.name()
            );
        }
        Ok(r::Statement::Drop(r::DropStmt {
            object_type: stmt.object_kind.name().to_string(),
            is_if_exists: stmt.is_if_exists,
            name_path: identifier_vector(&stmt.name),
            drop_mode: stmt.drop_mode,
        }))
    }
}

fn resolve_drop_index(
    stmt: &ast::DropStatement,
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
        is_if_exists: stmt.is_if_exists,
        name: name.name.to_string(),
        table_name_path: identifier_vector(target),
        index_type: kind,
    }))
}

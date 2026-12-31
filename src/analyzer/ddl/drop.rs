use super::*;
use crate::bigquery::statement_type::StatementType;

impl Analyzer<'_> {
    pub(crate) fn resolve_drop(&self, stmt: &ast::DropStatement) -> Result<r::Statement> {
        if let Some(index_type) = stmt.object_kind.index_type() {
            return resolve_drop_index(stmt, index_type);
        }
        if StatementType::of("DROP", stmt.object_kind.name()).is_none() {
            reject!(
                stmt.span,
                "Unsupported target type {} in DROP statement",
                stmt.object_kind.name()
            );
        }
        let parameters = stmt.parameters.as_ref().map(|list| list.parameters.iter());
        let types = parameters.map(|list| {
            list.map(|parameter| self.resolve_drop_function_parameter(parameter))
                .collect()
        });
        Ok(r::Statement::Drop(r::DropStmt {
            object_kind: stmt.object_kind,
            is_if_exists: stmt.is_if_exists,
            name_path: identifier_vector(&stmt.name),
            drop_mode: stmt.drop_mode,
            argument_types: types.transpose()?,
        }))
    }
}

fn resolve_drop_index(
    stmt: &ast::DropStatement,
    index_type: ast::IndexType,
) -> Result<r::Statement> {
    let kind = index_type.check_statement("DROP", stmt.span)?;
    let Some(target) = &stmt.target else {
        return Err(kind.missing_on_clause("DROP"));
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

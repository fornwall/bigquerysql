use super::*;
use crate::analyzer::time_travel::check_snapshot_type;
use crate::bigquery::tables_before_analysis::unsupported_version;

impl Analyzer<'_> {
    pub(crate) fn resolve_create_schema(
        &mut self,
        stmt: &ast::CreateSchemaStatement,
    ) -> Result<r::Statement> {
        reject_or_replace(stmt.span, stmt.head, "CREATE SCHEMA")?;
        let create_mode = create_mode(stmt.span, stmt.head, "CREATE SCHEMA")?;
        Ok(r::Statement::CreateSchema(r::CreateSchemaStmt {
            name_path: identifier_vector(&stmt.name),
            create_mode,
            option_list: self.resolve_options_list(stmt.options.as_ref(), OptionTarget::Schema)?,
            collation_name: (stmt.collate.as_ref().map(resolve_default_collation)).transpose()?,
        }))
    }

    pub(crate) fn resolve_create_connection(
        &mut self,
        stmt: &ast::CreateConnectionStatement,
    ) -> Result<r::Statement> {
        if stmt.head.is_or_replace && stmt.head.is_if_not_exists {
            reject!(
                stmt.span,
                "OR REPLACE and IF NOT EXISTS are mutually exclusive for CREATE CONNECTION."
            );
        }
        let create_mode = create_mode(stmt.span, stmt.head, "CREATE CONNECTION")?;
        let option_list =
            self.resolve_options_list(stmt.options.as_ref(), OptionTarget::Connection)?;
        Ok(r::Statement::CreateConnection(r::CreateConnectionStmt {
            name_path: identifier_vector(&stmt.name),
            create_mode,
            option_list,
        }))
    }

    pub(crate) fn resolve_create_external_schema(
        &mut self,
        stmt: &ast::CreateExternalSchemaStatement,
    ) -> Result<r::Statement> {
        let statement = "CREATE EXTERNAL SCHEMA";
        reject_or_replace(stmt.span, stmt.head, statement)?;
        let create_mode = create_mode(stmt.span, stmt.head, statement)?;
        let is_temp = is_temp(stmt.span, stmt.head, statement)?;
        let connection = (stmt.with_connection.as_ref())
            .map(|clause| self.resolve_named_connection(clause))
            .transpose()?;
        let option_list =
            self.resolve_options_list(Some(&stmt.options), OptionTarget::ExternalSchema)?;
        Ok(r::Statement::CreateExternalSchema(
            r::CreateExternalSchemaStmt {
                name_path: identifier_vector(&stmt.name),
                is_temp,
                create_mode,
                connection,
                option_list,
            },
        ))
    }

    pub(crate) fn resolve_undrop(&mut self, stmt: &ast::UndropStatement) -> Result<r::Statement> {
        let for_system_time_expr = if let Some(clause) = &stmt.for_system_time {
            unsupported_version(clause).map_or(Ok(()), Err)?;
            // Unlike the time of a table, that of a dataset is an ordinary expression.
            let time =
                self.resolve_expr_in("FOR SYSTEM_TIME AS OF", &clause.expr, &Scope::default())?;
            check_snapshot_type(&time, clause.expr.span())?;
            Some(self.snapshot_as_timestamp(time))
        } else {
            None
        };
        let option_list =
            self.resolve_options_list(stmt.options.as_ref(), OptionTarget::UndropSchema)?;
        Ok(r::Statement::Undrop(r::UndropStmt {
            name_path: identifier_vector(&stmt.name),
            is_if_not_exists: stmt.is_if_not_exists,
            for_system_time_expr,
            option_list,
        }))
    }
}

use super::{create_mode_of, identifier_vector, is_temp, resolve_default_collation};
use crate::analyzer::time_travel::check_snapshot_type;
use crate::analyzer::{Analyzer, Scope};
use crate::ast;
use crate::bigquery::ddl_option::OptionTarget;
use crate::bigquery::tables_before_analysis::unsupported_version;
use crate::error::Result;
use crate::resolved as r;

impl Analyzer<'_> {
    pub(crate) fn resolve_create_schema(
        &mut self,
        stmt: &ast::CreateSchemaStatement,
    ) -> Result<r::Statement> {
        if stmt.is_or_replace {
            reject!(stmt.span, "OR REPLACE is not allowed with CREATE SCHEMA.");
        }
        let create_mode = create_mode_of!(stmt, "CREATE SCHEMA")?;
        Ok(r::Statement::CreateSchema(r::CreateSchemaStmt {
            hint_list: Vec::new(),
            name_path: identifier_vector(&stmt.name),
            create_mode,
            option_list: self.resolve_options_list(stmt.options.as_ref(), OptionTarget::Schema)?,
            collation_name: stmt
                .collate
                .as_ref()
                .map(resolve_default_collation)
                .transpose()?
                .unwrap_or_default(),
        }))
    }

    pub(crate) fn resolve_create_connection(
        &mut self,
        stmt: &ast::CreateConnectionStatement,
    ) -> Result<r::Statement> {
        if stmt.is_or_replace && stmt.is_if_not_exists {
            reject!(
                stmt.span,
                "OR REPLACE and IF NOT EXISTS are mutually exclusive for CREATE CONNECTION."
            );
        }
        let create_mode = create_mode_of!(stmt, "CREATE CONNECTION")?;
        let option_list =
            self.resolve_options_list(stmt.options.as_ref(), OptionTarget::Connection)?;
        Ok(r::Statement::CreateConnection(r::CreateConnectionStmt {
            hint_list: Vec::new(),
            name_path: identifier_vector(&stmt.name),
            create_mode,
            option_list,
        }))
    }

    pub(crate) fn resolve_create_external_schema(
        &mut self,
        stmt: &ast::CreateExternalSchemaStatement,
    ) -> Result<r::Statement> {
        if stmt.is_or_replace {
            reject!(
                stmt.span,
                "OR REPLACE is not allowed with CREATE EXTERNAL SCHEMA."
            );
        }
        let statement = "CREATE EXTERNAL SCHEMA";
        let create_mode = create_mode_of!(stmt, statement)?;
        let is_temp = is_temp(stmt.span, stmt.scope, statement)?;
        let connection = self.resolve_with_connection_clause(stmt.with_connection.as_ref())?;
        let option_list =
            self.resolve_options_list(Some(&stmt.options), OptionTarget::ExternalSchema)?;
        Ok(r::Statement::CreateExternalSchema(
            r::CreateExternalSchemaStmt {
                hint_list: Vec::new(),
                name_path: identifier_vector(&stmt.name),
                is_temp,
                create_mode,
                connection,
                option_list,
            },
        ))
    }

    pub(crate) fn resolve_undrop(&mut self, stmt: &ast::UndropStatement) -> Result<r::Statement> {
        let for_system_time_expr = stmt
            .for_system_time
            .as_ref()
            .map(|clause| self.resolve_undrop_for_system_time(clause))
            .transpose()?;
        let option_list =
            self.resolve_options_list(stmt.options.as_ref(), OptionTarget::UndropSchema)?;
        Ok(r::Statement::Undrop(r::UndropStmt {
            hint_list: Vec::new(),
            schema_object_kind: ast::SchemaObjectKind::Schema.name().to_string(),
            name_path: identifier_vector(&stmt.name),
            is_if_not_exists: stmt.is_if_not_exists,
            for_system_time_expr,
            option_list,
        }))
    }

    /// Resolves the time of a dataset. Unlike that of a table, it is an ordinary expression of the
    /// statement.
    fn resolve_undrop_for_system_time(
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
}

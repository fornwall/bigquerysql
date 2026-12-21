use super::{create_mode, create_scope, identifier_vector, resolve_default_collation};
use crate::analyzer::Analyzer;
use crate::ast;
use crate::bigquery::ddl_option::OptionTarget;
use crate::bigquery::namespace::{
    CONNECTION_GUARDS_ARE_MUTUALLY_EXCLUSIVE, EXTERNAL_SCHEMA_REJECTS_OR_REPLACE, Namespace,
    dataset_namespace_rejection,
};
use crate::error::{Error, Result};
use crate::resolved as r;

impl Analyzer<'_> {
    pub(in crate::analyzer) fn resolve_create_schema(
        &mut self,
        stmt: &ast::CreateSchemaStatement,
    ) -> Result<r::Statement> {
        if stmt.is_or_replace {
            return Err(Error::invalid_clause(
                Some(stmt.span),
                "OR REPLACE is not allowed with CREATE SCHEMA.",
            ));
        }
        let create_mode = create_mode(stmt.span, false, stmt.is_if_not_exists, "CREATE SCHEMA")?;
        Ok(r::Statement::CreateSchema(r::CreateSchemaStmt {
            hint_list: Vec::new(),
            name_path: identifier_vector(&stmt.name),
            create_scope: r::CreateScope::CreateDefaultScope,
            create_mode,
            option_list: self
                .resolve_options_list(stmt.options.as_ref(), Some(OptionTarget::Schema))?,
            collation_name: stmt
                .collate
                .as_ref()
                .map(resolve_default_collation)
                .transpose()?
                .unwrap_or_default(),
        }))
    }

    pub(in crate::analyzer) fn resolve_create_connection(
        &mut self,
        stmt: &ast::CreateConnectionStatement,
    ) -> Result<r::Statement> {
        if stmt.is_or_replace && stmt.is_if_not_exists {
            return Err(Error::invalid_clause(
                Some(stmt.span),
                CONNECTION_GUARDS_ARE_MUTUALLY_EXCLUSIVE,
            ));
        }
        let create_mode = create_mode(
            stmt.span,
            stmt.is_or_replace,
            stmt.is_if_not_exists,
            "CREATE CONNECTION",
        )?;
        let option_list = self.resolve_options_list(
            stmt.options.as_ref(),
            Some(Namespace::CreateConnection.option_target()),
        )?;
        Ok(r::Statement::CreateConnection(r::CreateConnectionStmt {
            hint_list: Vec::new(),
            name_path: identifier_vector(&stmt.name),
            create_mode,
            option_list,
        }))
    }

    pub(in crate::analyzer) fn resolve_create_external_schema(
        &mut self,
        stmt: &ast::CreateExternalSchemaStatement,
    ) -> Result<r::Statement> {
        if stmt.is_or_replace {
            return Err(Error::invalid_clause(
                Some(stmt.span),
                EXTERNAL_SCHEMA_REJECTS_OR_REPLACE,
            ));
        }
        let statement = Namespace::CreateExternalSchema.written();
        let create_mode = create_mode(stmt.span, false, stmt.is_if_not_exists, statement)?;
        let create_scope = create_scope(stmt.span, stmt.scope, statement)?;
        let name_path = identifier_vector(&stmt.name);
        reject_unplaceable_dataset_namespace(&name_path)?;
        let connection = self.resolve_with_connection_clause(stmt.with_connection.as_ref())?;
        let option_list = self.resolve_options_list(
            Some(&stmt.options),
            Some(Namespace::CreateExternalSchema.option_target()),
        )?;
        Ok(r::Statement::CreateExternalSchema(
            r::CreateExternalSchemaStmt {
                hint_list: Vec::new(),
                name_path,
                create_scope,
                create_mode,
                connection,
                option_list,
            },
        ))
    }

    pub(in crate::analyzer) fn resolve_undrop(
        &mut self,
        stmt: &ast::UndropStatement,
    ) -> Result<r::Statement> {
        let name_path = identifier_vector(&stmt.name);
        reject_unplaceable_dataset_namespace(&name_path)?;
        let for_system_time_expr = stmt
            .for_system_time
            .as_ref()
            .map(|clause| self.resolve_undrop_for_system_time(clause))
            .transpose()?;
        let option_list = self.resolve_options_list(
            stmt.options.as_ref(),
            Some(Namespace::UndropSchema.option_target()),
        )?;
        Ok(r::Statement::Undrop(r::UndropStmt {
            hint_list: Vec::new(),
            schema_object_kind: ast::SchemaObjectKind::Schema.name().to_string(),
            name_path,
            is_if_not_exists: stmt.is_if_not_exists,
            for_system_time_expr,
            option_list,
        }))
    }
}

pub(in crate::analyzer) fn reject_unplaceable_dataset_namespace(
    name_path: &[String],
) -> Result<()> {
    match dataset_namespace_rejection(name_path) {
        Some(sentence) => Err(Error::product_restriction(None, sentence)),
        None => Ok(()),
    }
}

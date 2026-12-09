use super::{
    create_mode, create_modifiers, create_statement_options, identifier_vector,
    resolve_default_collation,
};
use crate::analyzer::{Analyzer, WrittenStatement};
use crate::ast;
use crate::error::{Error, Result};
use crate::product::ddl_option::OptionSite;
use crate::product::namespace::{
    CONNECTION_GUARDS_ARE_MUTUALLY_EXCLUSIVE, EXTERNAL_SCHEMA_REJECTS_OR_REPLACE, Namespace,
    dataset_namespace_rejection,
};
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
        let (create_scope, create_mode) = create_statement_options(
            create_modifiers!(stmt, ast::CreateScope::Default),
            WrittenStatement::CreateSchema.name(),
        )?;
        Ok(r::Statement::CreateSchema(r::CreateSchemaStmt {
            hint_list: Vec::new(),
            name_path: identifier_vector(&stmt.name),
            create_scope,
            create_mode,
            option_list: self
                .resolve_options_list(stmt.options.as_ref(), Some(OptionSite::Schema))?,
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
        let create_mode = create_mode(stmt.is_or_replace, stmt.is_if_not_exists);
        let option_list = self.resolve_options_list(
            stmt.options.as_ref(),
            Some(Namespace::CreateConnection.option_site()),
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
        let (create_scope, create_mode) = create_statement_options(
            create_modifiers!(stmt),
            Namespace::CreateExternalSchema.written(),
        )?;
        let name_path = identifier_vector(&stmt.name);
        refuse_unplaceable_dataset_namespace(&name_path)?;
        let connection = self.resolve_with_connection_clause(stmt.with_connection.as_ref())?;
        let option_list = self.resolve_options_list(
            Some(&stmt.options),
            Some(Namespace::CreateExternalSchema.option_site()),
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
        refuse_unplaceable_dataset_namespace(&name_path)?;
        let for_system_time_expr = stmt
            .for_system_time
            .as_ref()
            .map(|clause| self.resolve_undrop_for_system_time(clause))
            .transpose()?;
        let option_list = self.resolve_options_list(
            stmt.options.as_ref(),
            Some(Namespace::UndropSchema.option_site()),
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

pub(in crate::analyzer) fn refuse_unplaceable_dataset_namespace(
    name_path: &[String],
) -> Result<()> {
    match dataset_namespace_rejection(name_path) {
        Some(sentence) => Err(Error::product_restriction(None, sentence)),
        None => Ok(()),
    }
}

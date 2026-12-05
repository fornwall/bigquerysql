use super::{
    ColumnDefinitionList, QueryOutput, QueryProducer, create_modifiers, create_statement_options,
    identifier_vector,
};
use crate::analyzer::with::{SubqueryName, references_table_path};
use crate::analyzer::{Analyzer, WrittenStatement};
use crate::ast;
use crate::error::{Error, Result};
use crate::product::CREATE_APPROX_VIEW_IS_NOT_SUPPORTED;
use crate::product::ddl_option::OptionSite;
use crate::product::rejection_priority::RejectionPriority;
use crate::resolved as r;

const A_QUERY_PARAMETER_IN_A_VIEW_BODY: &str =
    "Query parameters cannot be used inside SQL view bodies";

impl Analyzer<'_> {
    pub(in crate::analyzer) fn resolve_create_view(
        &mut self,
        stmt: &ast::CreateViewStatement,
    ) -> Result<r::Statement> {
        match stmt.kind {
            ast::ViewKind::View => Ok(r::Statement::CreateView(r::CreateViewStmt {
                hint_list: Vec::new(),
                base: self.resolve_create_view_base(
                    stmt,
                    WrittenStatement::CreateView,
                    "VIEW",
                    OptionSite::View,
                )?,
            })),
            ast::ViewKind::Materialized => self.resolve_create_materialized_view(stmt),
            ast::ViewKind::Approx => Err(Error::product_restriction(
                None,
                CREATE_APPROX_VIEW_IS_NOT_SUPPORTED,
            )),
        }
    }

    fn resolve_create_materialized_view(
        &mut self,
        stmt: &ast::CreateViewStatement,
    ) -> Result<r::Statement> {
        if stmt.columns.is_some() {
            self.collected_rejections.note(
                RejectionPriority::MaterializedViewExplicitColumns,
                "Explicit column lists not supported for MATERIALIZED VIEW",
            );
        }
        let base = self.resolve_create_view_base(
            stmt,
            WrittenStatement::CreateMaterializedView,
            "MATERIALIZED VIEW",
            OptionSite::MaterializedView,
        )?;
        let replica_source = match &stmt.replica_source {
            None => None,
            Some(path) => Some(self.scan_table(path, None)?.0),
        };
        let (partition_by_list, cluster_by_list) = self.resolve_partition_and_cluster(
            stmt.partition_by.as_ref(),
            stmt.cluster_by.as_ref(),
            &base.column_definition_list,
            &[],
        )?;
        Ok(r::Statement::CreateMaterializedView(
            r::CreateMaterializedViewStmt {
                hint_list: Vec::new(),
                base,
                partition_by_list,
                cluster_by_list,
                replica_source,
            },
        ))
    }

    fn resolve_create_view_base(
        &mut self,
        stmt: &ast::CreateViewStatement,
        written: WrittenStatement,
        object_type: &str,
        option_names_are_measured_at: OptionSite,
    ) -> Result<r::CreateViewBase> {
        let (create_scope, create_mode) =
            create_statement_options(create_modifiers!(stmt), written.name())?;
        let table_name = stmt.name.to_sql();
        let option_list =
            self.resolve_options_list(stmt.options.as_ref(), Some(option_names_are_measured_at))?;
        let mut base = r::CreateViewBase {
            name_path: identifier_vector(&stmt.name),
            create_scope,
            create_mode,
            option_list,
            output_column_list: Vec::new(),
            has_explicit_columns: stmt.columns.is_some(),
            query: None,
            sql: String::new(),
            sql_security: super::function::sql_security(stmt.sql_security),
            is_value_table: false,
            recursive: stmt.recursive,
            column_definition_list: Vec::new(),
        };
        let Some(query) = &stmt.query else {
            return Ok(base);
        };
        let self_reference = (stmt.recursive && references_table_path(query, &base.name_path))
            .then(|| SubqueryName::path(&base.name_path, table_name.clone()));
        let (
            QueryOutput {
                scan,
                output_column_list,
                is_value_table,
            },
            column_definition_list,
        ) = self.while_query_parameters_are_refused(A_QUERY_PARAMETER_IN_A_VIEW_BODY, |a| {
            a.resolve_query_and_output_columns(
                query,
                object_type,
                match &self_reference {
                    Some(name) => QueryProducer::RecursiveView(name),
                    None => QueryProducer::Named("$view"),
                },
                &table_name,
                stmt.columns.as_ref(),
                ColumnDefinitionList::Wanted,
            )
        })?;
        base.output_column_list = output_column_list;
        base.query = Some(scan);
        base.sql = self.src[query.span.start..query.span.end].to_string();
        base.is_value_table = is_value_table;
        self.note_ddl_value_table(object_type, is_value_table);
        base.column_definition_list = column_definition_list;
        Ok(base)
    }
}

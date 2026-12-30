use super::partitioning::layout_scope;
use super::{QueryOutput, QueryProducer, create_mode_of, identifier_vector, is_temp};
use crate::analyzer::Analyzer;
use crate::analyzer::with::{SubqueryName, reads_table};
use crate::ast;
use crate::bigquery::ddl_option::OptionTarget;
use crate::bigquery::deferred_errors::Before;
use crate::error::Result;
use crate::resolved as r;

impl Analyzer<'_> {
    pub(crate) fn resolve_create_view(
        &mut self,
        stmt: &ast::CreateViewStatement,
    ) -> Result<r::Statement> {
        match stmt.kind {
            ast::ViewKind::View => Ok(r::Statement::CreateView(r::CreateViewStmt {
                base: self.resolve_create_view_base(stmt, "VIEW", OptionTarget::View)?,
            })),
            ast::ViewKind::Materialized => self.resolve_create_materialized_view(stmt),
            ast::ViewKind::Approx => Err(invalid!("CREATE APPROX VIEW is not supported")),
        }
    }

    fn resolve_create_materialized_view(
        &mut self,
        stmt: &ast::CreateViewStatement,
    ) -> Result<r::Statement> {
        if stmt.columns.is_some() {
            self.deferred_errors.defer(
                Before::Declaration,
                invalid!("Explicit column lists not supported for MATERIALIZED VIEW"),
            );
        }
        let base = self.resolve_create_view_base(
            stmt,
            "MATERIALIZED VIEW",
            OptionTarget::MaterializedView,
        )?;
        let replica_source = match &stmt.replica_source {
            None => None,
            Some(path) => Some(self.scan_table(path, None)?.0),
        };
        let (partition_by_list, cluster_by_list) = self.resolve_partition_and_cluster(
            stmt.partition_by.as_ref(),
            stmt.cluster_by.as_ref(),
            &layout_scope(&base.column_definition_list, &[]),
        )?;
        Ok(r::Statement::CreateMaterializedView(
            r::CreateMaterializedViewStmt {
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
        object_type: &str,
        option_target: OptionTarget,
    ) -> Result<r::CreateViewBase> {
        let statement = format!("CREATE {object_type}");
        let create_mode = create_mode_of!(stmt, &statement)?;
        let is_temp = is_temp(stmt.span, stmt.scope, &statement)?;
        let table_name = stmt.name.to_sql();
        let option_list = self.resolve_options_list(stmt.options.as_ref(), option_target)?;
        let mut base = r::CreateViewBase {
            name_path: identifier_vector(&stmt.name),
            is_temp,
            create_mode,
            option_list,
            output_column_list: Vec::new(),
            has_explicit_columns: stmt.columns.is_some(),
            query: None,
            sql: String::new(),
            sql_security: stmt.sql_security,
            is_value_table: false,
            column_definition_list: Vec::new(),
        };
        let Some(query) = &stmt.query else {
            return Ok(base);
        };
        let self_reference = (stmt.recursive && reads_table(query, &stmt.name))
            .then(|| SubqueryName::path(base.name_path.clone(), table_name.clone()));
        let (
            QueryOutput {
                scan,
                output_column_list,
                is_value_table,
            },
            column_definition_list,
        ) = self.enclosed(
            |enclosing| {
                enclosing.query_parameter_error =
                    Some("Query parameters cannot be used inside SQL view bodies");
            },
            |a| {
                a.resolve_query_and_output_columns(
                    query,
                    object_type,
                    match self_reference {
                        Some(name) => QueryProducer::RecursiveView(name),
                        None => QueryProducer::Named("$view"),
                    },
                    stmt.columns.as_ref(),
                    Some(&table_name),
                )
            },
        )?;
        base.output_column_list = output_column_list;
        base.query = Some(scan);
        base.sql = self.src[query.span.start..query.span.end].to_string();
        base.is_value_table = is_value_table;
        base.column_definition_list = column_definition_list;
        self.defer_value_table_error(object_type, is_value_table);
        if self.analyze_options.follows_temporary_function {
            self.deferred_errors.defer(
                Before::Rules,
                invalid!("Creating views with temporary user-defined functions is not supported"),
            );
        }
        self.deferred_errors.defer(
            Before::Declaration,
            if stmt.recursive {
                invalid!(
                    "CREATE {} is not supported.",
                    object_type.replace("VIEW", "RECURSIVE VIEW")
                )
            } else if is_temp {
                invalid!("CREATE TEMP VIEW is unsupported")
            } else {
                return Ok(base);
            },
        );
        Ok(base)
    }
}

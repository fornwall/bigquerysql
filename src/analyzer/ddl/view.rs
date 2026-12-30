use super::partitioning::layout_scope;
use super::query_output::duplicate_column;
use super::{QueryProducer, create_mode_of, identifier_vector, is_temp};
use crate::analyzer::with::reads_table;
use crate::analyzer::{Analyzer, is_internal_alias};
use crate::ascii::NameSet;
use crate::ast;
use crate::bigquery::ddl_option::OptionTarget;
use crate::bigquery::deferred_errors::Before;
use crate::error::Result;
use crate::resolved as r;
use std::sync::Arc;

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
        let option_list = self.resolve_options_list(stmt.options.as_ref(), option_target)?;
        let mut base = r::CreateViewBase {
            name_path: identifier_vector(&stmt.name),
            is_temp,
            create_mode,
            option_list,
            has_explicit_columns: stmt.columns.is_some(),
            query: None,
            sql: String::new(),
            sql_security: stmt.sql_security,
            column_definition_list: Vec::new(),
        };
        let Some(query) = &stmt.query else {
            return Ok(base);
        };
        query.span.text(self.src).clone_into(&mut base.sql);
        let table_name = stmt.name.to_sql();
        let producer = if stmt.recursive && reads_table(query, &stmt.name) {
            QueryProducer::RecursiveView(base.name_path.clone())
        } else {
            QueryProducer::Named("$view")
        };
        let (query, columns) = self.enclosed(
            |enclosing| {
                enclosing.query_parameter_error =
                    Some("Query parameters cannot be used inside SQL view bodies");
            },
            |a| {
                let named = stmt.columns.as_ref();
                let mut query =
                    a.resolve_stored_query(query, object_type, producer, named.is_none())?;
                let mut columns = a.columns_of_stored_query(&query, &table_name);
                if let Some(list) = named {
                    let outputs = &mut query.output_columns;
                    a.name_view_columns(object_type, list, outputs, &mut columns)?;
                }
                Ok((query, columns))
            },
        )?;
        self.defer_value_table_error(object_type, query.is_value_table);
        base.query = Some(query);
        base.column_definition_list = columns;
        if self.analyze_options.follows_temporary_function {
            self.deferred_errors.defer(
                Before::Rules,
                invalid!("Creating views with temporary user-defined functions is not supported"),
            );
        }
        let unsupported = if stmt.recursive {
            let object_type = object_type.replace("VIEW", "RECURSIVE VIEW");
            Some(invalid!("CREATE {object_type} is not supported."))
        } else {
            is_temp.then(|| invalid!("CREATE TEMP VIEW is unsupported"))
        };
        self.deferred_errors.defer(Before::Declaration, unsupported);
        Ok(base)
    }

    /// Gives the columns of a view, and the `outputs` of its query, the names and options in `list`.
    fn name_view_columns(
        &mut self,
        object_type: &str,
        list: &ast::ColumnWithOptionsList,
        outputs: &mut [r::OutputColumn],
        columns: &mut [r::ColumnDefinition],
    ) -> Result<()> {
        if list.len() != columns.len() {
            reject!(
                list.span,
                "The number of view column names ({}) must be equal to the number of columns from \
                 the view query ({})",
                list.len(),
                columns.len()
            );
        }
        let mut seen = NameSet::default();
        for ((column, output), definition) in list.iter().zip(outputs).zip(columns) {
            let ast::Identifier { name, span } = &column.name;
            if is_internal_alias(name) {
                reject!(*span, "Illegal column name: {name}");
            }
            if !seen.insert(name) {
                return Err(duplicate_column(object_type, name, *span));
            }
            let options = column.options.as_ref();
            let option_list = self.resolve_options_list(options, OptionTarget::ViewColumn)?;
            output.name = Arc::clone(name);
            definition.name = name.to_string();
            definition.annotations = (!option_list.is_empty()).then(|| r::ColumnAnnotations {
                option_list,
                ..r::ColumnAnnotations::default()
            });
        }
        Ok(())
    }
}

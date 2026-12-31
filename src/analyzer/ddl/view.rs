use super::partitioning::layout_scope;
use super::query_output::{duplicate_column, reject_unnamed_columns};
use super::*;
use crate::analyzer::with::reads_table;

impl Analyzer<'_> {
    pub(crate) fn resolve_create_view(
        &mut self,
        stmt: &ast::CreateViewStatement,
    ) -> Result<r::Statement> {
        let option_target = match stmt.kind {
            ast::ViewKind::View => OptionTarget::View,
            ast::ViewKind::Materialized => OptionTarget::MaterializedView,
            ast::ViewKind::Approx => reject!("CREATE APPROX VIEW is not supported"),
        };
        let is_materialized = stmt.kind == ast::ViewKind::Materialized;
        if is_materialized && stmt.columns.is_some() {
            self.deferred_errors.defer(
                Before::Declaration,
                invalid!("Explicit column lists not supported for MATERIALIZED VIEW"),
            );
        }
        let base = self.resolve_create_view_base(stmt, option_target)?;
        let (source, scope) = match &stmt.source {
            ast::ViewSource::Query(query) => {
                let body = self.resolve_view_body(stmt, query)?;
                if !is_materialized {
                    return Ok(r::Statement::CreateView(r::CreateViewStmt { base, body }));
                }
                let scope = layout_scope(&body.column_definition_list, &[]);
                (r::MaterializedViewSource::Query(body), scope)
            }
            ast::ViewSource::ReplicaOf(path) => {
                let (table, _) = self.scan_table(path, None)?;
                (
                    r::MaterializedViewSource::ReplicaOf(table),
                    Scope::default(),
                )
            }
        };
        let (partition_by_list, cluster_by_list) = self.resolve_partition_and_cluster(
            stmt.partition_by.as_ref(),
            stmt.cluster_by.as_ref(),
            &scope,
        )?;
        Ok(r::Statement::CreateMaterializedView(
            r::CreateMaterializedViewStmt {
                base,
                source,
                partition_by_list,
                cluster_by_list,
            },
        ))
    }

    fn resolve_create_view_base(
        &mut self,
        stmt: &ast::CreateViewStatement,
        option_target: OptionTarget,
    ) -> Result<r::CreateViewBase> {
        let statement = format!("CREATE {}", stmt.kind.keyword());
        let create_mode = create_mode(stmt.span, stmt.head, &statement)?;
        let is_temp = is_temp(stmt.span, stmt.head, &statement)?;
        Ok(r::CreateViewBase {
            name_path: identifier_vector(&stmt.name),
            is_temp,
            create_mode,
            option_list: self.resolve_options_list(stmt.options.as_ref(), option_target)?,
            has_explicit_columns: stmt.columns.is_some(),
            sql_security: stmt.sql_security,
        })
    }

    fn resolve_view_body(
        &mut self,
        stmt: &ast::CreateViewStatement,
        query: &ast::Query,
    ) -> Result<r::ViewBody> {
        let object_type = stmt.kind.keyword();
        let sql = query.span.text(self.src).to_owned();
        let table_name = stmt.name.to_sql();
        let is_recursive = stmt.recursive && reads_table(query, &stmt.name);
        let (query, column_definition_list) = self.enclosed(
            |enclosing| {
                enclosing.query_parameter_error =
                    Some("Query parameters cannot be used inside SQL view bodies");
            },
            |a| {
                let (scan, names) = if is_recursive {
                    let path = identifier_vector(&stmt.name);
                    a.resolve_recursive_query(path, query, "$view".to_owned(), true)?
                } else {
                    let (scan, scope) = a.resolve_query(query, "$view")?;
                    (scan, scope.columns)
                };
                if stmt.columns.is_none() {
                    reject_unnamed_columns(&names, object_type, query.span)?;
                }
                let mut query = query_stmt(scan, &names);
                let mut columns = a.columns_of_stored_query(&query, &table_name);
                if let Some(list) = &stmt.columns {
                    let outputs = &mut query.output_columns;
                    a.name_view_columns(object_type, list, outputs, &mut columns)?;
                }
                Ok((query, columns))
            },
        )?;
        self.defer_value_table_error(object_type, query.is_value_table);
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
            let is_temporary = stmt.head.is_temporary();
            is_temporary.then(|| invalid!("CREATE TEMP VIEW is unsupported"))
        };
        self.deferred_errors.defer(Before::Declaration, unsupported);
        Ok(r::ViewBody {
            query,
            sql,
            column_definition_list,
        })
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

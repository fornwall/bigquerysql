use super::{
    Analyzer, NamedColumn, Scope, TableNames, array, catalog_hit, ddl, join, name_strs,
    range_variable_name,
};
use crate::ast;
use crate::error::{Error, Result};
use crate::resolved as r;
use std::fmt::Write as _;
use std::sync::Arc;

impl Analyzer<'_> {
    pub(super) fn resolve_from(&mut self, from: &ast::FromClause) -> Result<(r::Scan, Scope)> {
        let (scan, scope) = self.resolve_table_expr(&from.table)?;
        Ok((scan, scope.correlated_by(self.correlation.clone())))
    }

    pub(super) fn resolve_table_path(
        &mut self,
        tp: &ast::TablePathExpression,
    ) -> Result<(r::Scan, Scope)> {
        self.check_postfix_table_operators(tp.pivot.is_some(), &tp.postfix)?;
        let outer = Scope::empty().correlated_by(self.correlation.clone());
        let path = match &tp.base {
            ast::TablePathBase::Unnest(unnest) => {
                return self.resolve_array_scan(
                    tp,
                    array::ArraySource::Unnest(unnest),
                    None,
                    &outer,
                );
            }
            ast::TablePathBase::StringLiteral(literal) => {
                return Err(crate::product::tables_before_analysis::string_literal_table(literal));
            }
            ast::TablePathBase::Path(path) => path,
        };
        if self.path_starts_from_preceding_scan(path, &outer) {
            return self.resolve_array_scan(tp, array::ArraySource::FieldPath(path), None, &outer);
        }
        let hints = self.resolve_hint(tp.hint.as_deref())?;
        let names = name_strs(path);
        let named_subquery = self.find_named_subquery(&names);
        let relation_argument = match names.as_slice() {
            [only] => ddl::function::relation_argument(&self.function_arguments, only).cloned(),
            _ => None,
        };
        let for_system_time_expr = if named_subquery.is_none() && relation_argument.is_none() {
            tp.for_system_time
                .as_deref()
                .map(|clause| self.resolve_query_for_system_time(path, clause))
                .transpose()?
                .map(Box::new)
        } else {
            None
        };
        if tp.with_offset.is_some() {
            return Err(Error::invalid_clause(
                Some(tp.span),
                "WITH OFFSET can only be used with array scans",
            ));
        }
        let alias = tp.alias.as_ref().map(|a| a.name.name.clone());
        let range_var = range_variable_name(alias.clone(), names.last().copied());

        let (mut scan, scope) = if let Some(index) = named_subquery {
            if let Some(clause) = &tp.for_system_time {
                return Err(Error::invalid_clause(
                    Some(clause.span),
                    "FOR SYSTEM_TIME AS OF cannot be used with tables defined in WITH clause",
                ));
            }
            self.with_ref_scan(index, range_var, path.span)?
        } else {
            if let Some(clause) = self.enclosure.partitioning {
                return Err(Error::invalid_clause_argument(
                    Some(path.span),
                    format!("{} expression cannot contain a table scan", clause.name()),
                ));
            }

            if let Some(argument) = relation_argument {
                if let Some(clause) = &tp.for_system_time {
                    return Err(Error::invalid_clause(
                        Some(clause.span),
                        format!(
                            "FOR SYSTEM_TIME AS OF cannot be used with TABLE parameter {} to FUNCTION",
                            names[0],
                        ),
                    ));
                }
                let (scan, columns) = self.scan_relation_argument(&argument);
                (
                    scan,
                    join::operand_scope(range_var, columns.columns, columns.pseudo_columns),
                )
            } else {
                let (mut scan, names) = self.scan_table(path, alias)?;
                self.read_view_body(path, &*scan.table)?;
                scan.for_system_time_expr = for_system_time_expr;
                (
                    r::Scan::Table(Box::new(scan)),
                    join::operand_scope(range_var, names.columns, names.pseudo_columns),
                )
            }
        };
        scan.set_hint_list(hints);
        let (scan, scope) = match tp.pivot.as_deref() {
            Some(clause) => self.resolve_pivot_or_unpivot(scan, scope, clause),
            None => Ok((scan, scope)),
        }?;
        self.resolve_postfix_table_operators(&tp.postfix, scan, scope)
    }

    pub(super) fn find_table(
        &self,
        path: &ast::PathExpression,
    ) -> Result<Arc<dyn crate::catalog::Table>> {
        self.refuse_table_left_out_of_prefetch(path)?;
        let names = name_strs(path);
        let owned = match self.templated_functions.default_project {
            Some(project) => Some(
                self.catalog
                    .table_path_in_project(&names, project)
                    .map_err(|error| match error {
                        crate::catalog::CatalogError::NotFound => Error::table_not_found(
                            Some(path.span),
                            format!("Table not found: {}", path.to_sql()),
                        ),
                        crate::catalog::CatalogError::Failed(message) => {
                            Error::from_catalog_failure(Some(path.span), message)
                        }
                    })
                    .map_err(|error| error.naming_the_unresolved_object_path(&names))?,
            ),
            None => None,
        };
        let lookup = owned.as_deref().unwrap_or(&names);
        let found = catalog_hit(self.catalog.find_table(lookup), Some(path.span))
            .map_err(|error| error.naming_the_unresolved_object_path(lookup))?;
        let Some(table) = found else {
            return Err(Error::table_not_found(
                Some(path.span),
                self.table_not_found_sentence(path),
            )
            .naming_the_unresolved_object_path(lookup));
        };
        Ok(table)
    }

    pub(super) fn table_not_found_sentence(&self, path: &ast::PathExpression) -> String {
        let mut message = format!("Table not found: {}", path.to_sql());
        if self.starts_from_named_subquery(&name_strs(path)) {
            let _ = write!(
                message,
                "; Table name {} starts with a WITH clause alias and references a column from \
                 that table, which is invalid in the FROM clause",
                path.to_sql(),
            );
        }
        message
    }

    fn scan_relation_argument(
        &mut self,
        argument: &ddl::function::FunctionArgument,
    ) -> (r::Scan, TableNames) {
        let ddl::function::FunctionArgumentKind::Relation {
            columns,
            is_value_table,
        } = &argument.kind
        else {
            unreachable!("relation_argument returns only a relation-typed argument")
        };
        let is_value_table = *is_value_table;
        let producer: Arc<str> = argument.name.as_str().into();
        let mut resolved = Vec::with_capacity(columns.len());
        let mut names = TableNames::default();
        for (index, column) in columns.iter().enumerate() {
            let name: &str = if is_value_table && index == 0 {
                "$value_column"
            } else {
                column.name()
            };
            let column = self.column_ids.new_column_with_collation(
                Arc::clone(&producer),
                name,
                column.ty().clone(),
                column.collation().clone(),
            );
            resolved.push(column.clone());
            names.columns.push(if is_value_table && index == 0 {
                NamedColumn::value_table_of(column)
            } else {
                NamedColumn::explicit_of(column)
            });
        }
        (
            r::Scan::RelationArgument(r::RelationArgumentScan {
                hint_list: Vec::new(),
                name: argument.name.clone(),
                is_value_table,
                column_list: resolved,
            }),
            names,
        )
    }

    pub(super) fn scan_table_operand(
        &mut self,
        path: &ast::PathExpression,
        alias: Option<&ast::Alias>,
    ) -> Result<(r::TableScan, Scope)> {
        let alias = alias.map(|a| a.name.name.clone());
        let range_var = range_variable_name(
            alias.clone(),
            path.names.last().map(|name| name.name.as_str()),
        );
        let (scan, names) = self.scan_table(path, alias)?;
        Ok((
            scan,
            join::operand_scope(range_var, names.columns, names.pseudo_columns),
        ))
    }

    pub(super) fn scan_table(
        &mut self,
        path: &ast::PathExpression,
        alias: Option<String>,
    ) -> Result<(r::TableScan, TableNames)> {
        let table = self.find_table(path)?;
        self.facts.reads_stored_body |= table.kind() == Some(crate::catalog::TableKind::View);
        self.privacy_policy.any_table |= table.anonymization_user_id_column_name_path().is_some();

        let table_name: Arc<str> = table.name().into();
        let columns: Vec<r::ResolvedColumn> = table
            .columns()
            .iter()
            .map(|c| {
                r::ResolvedColumn::new_with_collation(
                    self.new_column_id(),
                    Arc::clone(&table_name),
                    Arc::clone(&c.name),
                    c.ty.clone(),
                    c.collation.clone(),
                )
            })
            .collect();
        let column_index_list: Vec<usize> = (0..columns.len()).collect();

        let mut names = TableNames::default();
        for (index, (catalog_column, column)) in table.columns().iter().zip(&columns).enumerate() {
            let named = if index == 0 && table.is_value_table() {
                NamedColumn::value_table_of(column.clone())
            } else {
                NamedColumn::implicit_of(column.clone())
            };
            if catalog_column.is_pseudo_column() {
                names.pseudo_columns.push(named);
            } else {
                names.columns.push(named);
            }
        }
        Ok((
            r::TableScan {
                hint_list: Vec::new(),
                table,
                written_path: path.written_path(),
                for_system_time_expr: None,
                alias,
                column_list: columns,
                column_index_list,
                node_source: None,
            },
            names,
        ))
    }
}

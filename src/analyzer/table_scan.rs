use super::array::{self, path_starts_from_preceding_scan};
use super::select::EarlierItem;
use super::time_travel::AcceptedSnapshot;
use super::{
    Analyzer, EnclosingQuery, NamedColumn, Scope, TableNames, catalog_hit, ddl, no_columns,
    range_variable_name, shared_names,
};
use crate::ascii::EqIgnoreCase as _;
use crate::ast;
use crate::ast::visit::Node;
use crate::bigquery::tables_before_analysis::unsupported_table;
use crate::catalog::{CatalogError, Table, TableValuedFunctionArgumentKind};
use crate::error::{AnalysisKind, Error, Result};
use crate::resolved as r;
use std::fmt::Write as _;
use std::rc::Rc;
use std::sync::Arc;

impl Analyzer<'_> {
    pub(super) fn resolve_table_path(
        &mut self,
        tp: &ast::TablePathExpression,
    ) -> Result<(r::Scan, Scope)> {
        self.check_postfix_table_operators(tp.pivot.is_some(), &tp.postfix)?;
        if let Some(error) = unsupported_table(Node::TablePathExpression(tp)) {
            return Err(error);
        }
        let input = array::ArrayInput {
            scope: self.scope_of(no_columns()),
            ..array::ArrayInput::default()
        };
        let path = match &tp.base {
            ast::TablePathBase::Unnest(unnest) => {
                return self.resolve_array_scan(tp, array::ArraySource::Unnest(unnest), input);
            }
            ast::TablePathBase::StringLiteral(_) => unreachable!("an unsupported table"),
            ast::TablePathBase::Path(path) => path,
        };
        if path_starts_from_preceding_scan(path, &input.scope)
            || path.names.len() >= 2 && self.earlier_select_items(path).next().is_some()
        {
            return self.resolve_array_scan(tp, array::ArraySource::FieldPath(path), input);
        }
        let hints = self.resolve_hint(tp.hint.as_deref())?;
        let names = &path.names;
        let named_subquery = self.find_named_subquery(names);
        let relation_argument = match named_subquery {
            Some(_) => None,
            None => self.scan_relation_argument(names),
        };
        let reads_catalog = named_subquery.is_none() && relation_argument.is_none();
        if reads_catalog {
            self.reject_hidden_table(path)?;
        }
        let snapshot = if reads_catalog {
            tp.for_system_time
                .as_deref()
                .map(|clause| self.resolve_query_for_system_time(path, clause))
                .transpose()?
        } else {
            None
        };
        if tp.with_offset.is_some() {
            reject!(tp.span, "WITH OFFSET can only be used with array scans");
        }
        let alias = tp.alias.as_ref().map(|a| a.name.name.clone());
        let range_var = range_variable_name(alias.clone(), path);

        let (mut scan, scope) = if let Some(index) = named_subquery {
            if let Some(clause) = &tp.for_system_time {
                reject!(
                    clause.span,
                    "FOR SYSTEM_TIME AS OF cannot be used with tables defined in WITH clause"
                );
            }
            self.with_ref_scan(index, range_var, path.span)?
        } else {
            if let Some(clause) = self.enclosing.partitioning {
                reject!(path.span, "{clause} expression cannot contain a table scan");
            }

            let (scan, names) = if let Some(argument) = relation_argument {
                if let Some(clause) = &tp.for_system_time {
                    reject!(
                        clause.span,
                        "FOR SYSTEM_TIME AS OF cannot be used with TABLE parameter {} to FUNCTION",
                        names[0]
                    );
                }
                argument
            } else {
                self.scan_queried_table(path, alias, snapshot)?
            };
            (scan, self.operand_scope(Some(range_var), names))
        };
        scan.set_hint_list(hints);
        self.resolve_postfix_table_operators(tp.pivot.as_deref(), &tp.postfix, scan, scope)
    }

    /// Finds the present definition of the table at `path`.
    pub(super) fn find_table(&self, path: &ast::PathExpression) -> Result<Arc<dyn Table>> {
        self.find_table_at(path, None)
    }

    /// Finds the definition that the table at `path` had at the time of `snapshot`, or has now.
    fn find_table_at(
        &self,
        path: &ast::PathExpression,
        snapshot: Option<&AcceptedSnapshot>,
    ) -> Result<Arc<dyn Table>> {
        self.reject_hidden_table(path)?;
        let lookup = self.table_lookup_path(path)?;
        let found = match snapshot {
            Some(snapshot) => self.catalog.find_table_at(&snapshot.of_table(&lookup)),
            None => self.catalog.find_table(&lookup),
        };
        catalog_hit(found, Some(path.span))
            .and_then(|table| {
                table.ok_or_else(|| {
                    Error::analysis_of(
                        AnalysisKind::TableNotFound,
                        path.span,
                        self.table_not_found_sentence(path),
                    )
                })
            })
            .map_err(|error| error.with_object_path(lookup.iter().copied()))
    }

    /// The items before the one that `self` resolves a subquery of whose name is the first of
    /// `path`, in the innermost query that has any.
    pub(super) fn earlier_select_items<'p>(
        &'p self,
        path: &'p ast::PathExpression,
    ) -> impl Iterator<Item = &'p EarlierItem> {
        let first = &path.names[0].name;
        let scopes =
            std::iter::successors(self.correlation.as_ref(), |scope| scope.correlated.as_ref());
        let named = move |query: &'p EnclosingQuery<'_>| {
            let items = query.block.earlier_items.iter();
            items.filter(move |item| item.name.eq_ignore_case(first))
        };
        let mut queries = self.enclosing_queries.iter().rev();
        let query = queries.find(|query| {
            let mut scopes = scopes.clone();
            named(query).next().is_some() && scopes.any(|scope| Rc::ptr_eq(scope, &query.scope))
        });
        query.into_iter().flat_map(named)
    }

    /// Refuses a path that names no table here, whatever the catalog holds.
    fn reject_hidden_table(&self, path: &ast::PathExpression) -> Result<()> {
        let starts_in_scope = path_starts_from_preceding_scan(path, &self.scope_of(no_columns()));
        let may_be_hidden = path.names.len() > 1 && (starts_in_scope || self.dropped_an_alias);
        let is_hidden = || {
            let hidden = (self.hidden_tables).get_or_init(|| self.root.hidden_table_paths());
            hidden.iter().any(|hidden| std::ptr::eq(*hidden, path))
        };
        let finds_no_table = self.enclosing.evaluated_before_analysis
            || self.enclosing.finds_no_table
            || may_be_hidden && is_hidden();
        if !finds_no_table {
            return Ok(());
        }
        let mut message = self.table_not_found_sentence(path);
        if starts_in_scope {
            let _ = write!(
                message,
                " (Unqualified identifiers in a FROM clause are always resolved as tables. \
                 Identifier {} is in scope but unqualified names cannot be resolved here.)",
                path.names[0]
            );
        }
        Err(Error::name_not_found(path.span, message))
    }

    /// The path by which the catalog knows the table at `path`, which a templated function body
    /// may write without the project of the function.
    pub(super) fn table_lookup_path<'p>(
        &'p self,
        path: &'p ast::PathExpression,
    ) -> Result<Vec<&'p str>> {
        let names = path.name_strs();
        let Some(project) = self.templated_functions.default_project else {
            return Ok(names);
        };
        self.catalog
            .table_path_in_project(&names, project)
            .map_err(|error| match error {
                CatalogError::NotFound => Error::analysis_of(
                    AnalysisKind::TableNotFound,
                    path.span,
                    format!("Table not found: {}", path.to_sql()),
                ),
                CatalogError::Failed(message) => {
                    Error::from_catalog_failure(Some(path.span), message)
                }
            })
            .map_err(|error| error.with_object_path(names.iter().copied()))
    }

    pub(super) fn table_not_found_sentence(&self, path: &ast::PathExpression) -> String {
        let mut message = format!("Table not found: {}", path.to_sql());
        if self.starts_from_named_subquery(&path.names) {
            let _ = write!(
                message,
                "; Table name {} starts with a WITH clause alias and references a column from \
                 that table, which is invalid in the FROM clause",
                path.to_sql(),
            );
        }
        message
    }

    /// The scan of the table argument, of the function whose body this is, that `path` names.
    pub(super) fn scan_relation_argument(
        &mut self,
        path: &[ast::Identifier],
    ) -> Option<(r::Scan, TableNames)> {
        let [name] = path else {
            return None;
        };
        let argument =
            ddl::function::relation_argument(&self.function_arguments, &name.name)?.clone();
        let TableValuedFunctionArgumentKind::RelationWithSchema(columns) = &argument.kind else {
            unreachable!("relation_argument returns only a relation-typed argument")
        };
        let is_value_table = ddl::function::is_value_table_schema(columns);
        let producer: Arc<str> = argument.name.as_str().into();
        let mut resolved = Vec::with_capacity(columns.len());
        let mut names = Vec::with_capacity(columns.len());
        for (index, column) in columns.iter().enumerate() {
            let name: &str = if is_value_table && index == 0 {
                "$value_column"
            } else {
                &column.name
            };
            let column = self.new_column_with_collation(
                Arc::clone(&producer),
                name,
                column.ty.clone(),
                column.collation.clone(),
            );
            resolved.push(column.clone());
            names.push(if is_value_table && index == 0 {
                NamedColumn::value_table_of(column)
            } else {
                NamedColumn::explicit_of(column)
            });
        }
        let scan = r::Scan::RelationArgument(r::RelationArgumentScan {
            name: argument.name,
            is_value_table,
            node_source: None,
            column_list: resolved,
        });
        Some((scan, shared_names(names).into()))
    }

    pub(super) fn scan_table_operand(
        &mut self,
        path: &ast::PathExpression,
        alias: Option<&ast::Alias>,
    ) -> Result<(r::TableScan, Scope)> {
        let alias = alias.map(|a| a.name.name.clone());
        let range_var = range_variable_name(alias.clone(), path);
        let (scan, names) = self.scan_table(path, alias)?;
        Ok((scan, self.operand_scope(Some(range_var), names)))
    }

    /// Scans the table at `path` for a query that reads it, at the time of `snapshot` if the
    /// query gives one.
    pub(super) fn scan_queried_table(
        &mut self,
        path: &ast::PathExpression,
        alias: Option<Arc<str>>,
        snapshot: Option<Box<AcceptedSnapshot>>,
    ) -> Result<(r::Scan, TableNames)> {
        let (mut scan, names) = self.scan_table_at(path, alias, snapshot.as_deref())?;
        self.read_view_body(path, &*scan.table)?;
        scan.for_system_time_expr =
            snapshot.map(|snapshot| Box::new(self.snapshot_time(*snapshot)));
        Ok((r::Scan::Table(Box::new(scan)), names))
    }

    /// Scans the table at `path` as it is now.
    pub(super) fn scan_table(
        &mut self,
        path: &ast::PathExpression,
        alias: Option<Arc<str>>,
    ) -> Result<(r::TableScan, TableNames)> {
        self.scan_table_at(path, alias, None)
    }

    /// Scans the table at `path` with the columns that it had at the time of `snapshot`, or has
    /// now. The caller sets the time of the scan.
    pub(super) fn scan_table_at(
        &mut self,
        path: &ast::PathExpression,
        alias: Option<Arc<str>>,
        snapshot: Option<&AcceptedSnapshot>,
    ) -> Result<(r::TableScan, TableNames)> {
        let table = self.find_table_at(path, snapshot)?;
        self.uses.stored_body |= table.kind == crate::catalog::TableKind::View;
        self.privacy_policy.any_table |= table.has_privacy_unit_column;

        let table_name: Arc<str> = table.name.as_str().into();
        let columns: Vec<r::ResolvedColumn> = table
            .columns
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

        let (mut names, mut pseudo_columns) = (Vec::with_capacity(columns.len()), Vec::new());
        for (index, (catalog_column, column)) in table.columns.iter().zip(&columns).enumerate() {
            let named = if index == 0 && table.is_value_table {
                NamedColumn::value_table_of(column.clone())
            } else {
                NamedColumn::implicit_of(column.clone())
            };
            if catalog_column.is_pseudo {
                pseudo_columns.push(named);
            } else {
                names.push(named);
            }
        }
        Ok((
            r::TableScan {
                hint_list: Vec::new(),
                table,
                path: path.names.join(".").into(),
                for_system_time_expr: None,
                alias,
                column_list: columns,
                column_index_list,
                node_source: None,
            },
            TableNames {
                columns: shared_names(names),
                pseudo_columns: shared_names(pseudo_columns),
            },
        ))
    }
}

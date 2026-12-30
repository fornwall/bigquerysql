use crate::analyzer::{
    Analyzer, columns_of, is_internal_alias, produces_untyped_literal, query_stmt, types,
};
use crate::ascii::NameSet;
use crate::ast;
use crate::bigquery::deferred_errors::Before;
use crate::error::{Error, Result, Span};
use crate::lexer::keyword::to_identifier_literal;
use crate::resolved as r;
use crate::types::{Collation, Type};
use std::sync::Arc;

pub(crate) const CREATE_AS_PRODUCER: &str = "$create_as";

const CREATE_AS_CAST_PRODUCER: &str = "$create_as_cast";

impl Analyzer<'_> {
    pub(crate) fn defer_value_table_error(&mut self, object: &str, is_value_table: bool) {
        if is_value_table {
            self.deferred_errors.defer(
                Before::Declaration,
                invalid!("CREATE {object} AS SELECT AS [VALUE|STRUCT] is unsupported"),
            );
        }
    }

    /// Resolves the query that a created `object_type` stores. It has to name its columns if it
    /// `names_columns` of the object.
    pub(crate) fn resolve_stored_query(
        &mut self,
        query: &ast::Query,
        object_type: &str,
        producer: QueryProducer<'_>,
        names_columns: bool,
    ) -> Result<r::QueryStmt> {
        let (scan, columns) = match producer {
            QueryProducer::RecursiveView(path) => {
                self.resolve_recursive_query(path, query, "$view".to_owned(), true)?
            }
            QueryProducer::Named(producer) => {
                let (scan, scope) = self.resolve_query(query, producer)?;
                (scan, scope.columns)
            }
        };
        if names_columns && !columns.is_value_table() {
            let mut seen = NameSet::default();
            for (i, column) in columns.iter().enumerate() {
                if is_internal_alias(&column.name) {
                    reject!(
                        query.span,
                        "CREATE {object_type} columns must be named, but column {} has no name",
                        i + 1
                    );
                }
                if !seen.insert(&column.name) {
                    return Err(duplicate_column(object_type, &column.name, query.span));
                }
            }
        }
        Ok(query_stmt(scan, &columns))
    }

    /// The columns of the table or view `table_name` that stores the result of `query`.
    pub(crate) fn columns_of_stored_query(
        &mut self,
        query: &r::QueryStmt,
        table_name: &str,
    ) -> Vec<r::ColumnDefinition> {
        let outputs = query.output_columns.iter();
        outputs
            .map(|r::OutputColumn { name, column }| {
                let column = self.new_column_with_collation(
                    table_name,
                    Arc::clone(name),
                    column.ty.clone(),
                    column.collation.clone(),
                );
                r::ColumnDefinition::plain(name.to_string(), column)
            })
            .collect()
    }

    /// Resolves a query whose output columns are assigned to `definitions`.
    pub(super) fn resolve_query_into_columns(
        &mut self,
        query: &ast::Query,
        definitions: &[r::ColumnDefinition],
        declared: DeclaredColumns<'_>,
    ) -> Result<r::QueryStmt> {
        let (scan, scope) = self.resolve_query(query, CREATE_AS_PRODUCER)?;
        let (span, columns) = match declared {
            DeclaredColumns::LikeTable(path) => (path.span, "LIKE table"),
            DeclaredColumns::List { span, .. } => {
                if scope.columns.is_value_table() {
                    reject!(
                        span,
                        "Column definition list cannot be specified when creating a value table"
                    );
                }
                (span, "column definition list")
            }
        };
        if scope.columns.len() != definitions.len() {
            reject!(
                span,
                "The number of columns in the {columns} does not match the number of columns \
                 produced by the query"
            );
        }
        let output = columns_of(&scope.columns);
        let targets = definitions
            .iter()
            .map(|definition| (&definition.column, definition.collation()));
        self.assign_query(scan, &output, CREATE_AS_CAST_PRODUCER, targets, |i, from, to| {
            let (span, column) = match declared {
                DeclaredColumns::LikeTable(path) => {
                    (path.span, format!("{}'s column", path.to_sql()))
                }
                DeclaredColumns::List { columns, .. } => (columns[i].span, "Column".to_string()),
            };
            let name = to_identifier_literal(&to.name);
            let (from, to) = (from.short_type_name(), to.ty.short_type_name());
            let message = format!(
                "{column} '{name}' has type {to} which cannot be coerced from query output type \
                 {from}"
            );
            Error::type_mismatch(span, message)
        })
    }

    /// The query `scan` with its columns, which are `output`, cast to the types of the `targets`
    /// that they are assigned to and to the collation given with each. A column that cannot be cast
    /// is a `mismatch` of its position, its type and its target.
    pub(crate) fn assign_query<'t>(
        &mut self,
        scan: r::Scan,
        output: &[r::ResolvedColumn],
        producer: &'static str,
        targets: impl Iterator<Item = (&'t r::ResolvedColumn, Collation)> + Clone,
        mismatch: impl Fn(usize, &Type, &r::ResolvedColumn) -> Error,
    ) -> Result<r::QueryStmt> {
        let assignments = output.iter().zip(targets);
        for (i, (from, (to, _))) in assignments.clone().enumerate() {
            if !from.ty.equals(&to.ty)
                && !types::type_is_assignable(&from.ty, &to.ty)
                && !produces_untyped_literal(&scan, from)
            {
                return Err(mismatch(i, &from.ty, to));
            }
        }
        let assignments = assignments.map(|(source, (to, collation))| AssignedColumn {
            source,
            name: &to.name,
            ty: &to.ty,
            collation,
        });
        self.cast_assigned_columns(scan, producer, assignments, false)
    }

    /// The query `scan` with the columns of the `assignments`, cast to the types that they are
    /// assigned to unless all have them but for collations. `rearranges` says that they leave out
    /// columns of the query or have another order.
    pub(crate) fn cast_assigned_columns<'a>(
        &mut self,
        scan: r::Scan,
        producer: &'static str,
        assignments: impl Iterator<Item = AssignedColumn<'a>> + Clone,
        rearranges: bool,
    ) -> Result<r::QueryStmt> {
        let mut query = r::QueryStmt {
            output_columns: Vec::new(),
            is_value_table: false,
            query: scan,
        };
        let mut assigned = assignments.clone();
        let projects = rearranges || !assigned.all(|column| column.source.ty.equals(column.ty));
        let mut exprs = Vec::new();
        for AssignedColumn {
            source,
            name,
            ty,
            collation,
        } in assignments
        {
            let mut column = source.clone();
            if projects && !(source.ty.equals(ty) && source.collation == collation) {
                let argument = match crate::analyzer::column_producing_expr(&query.query, source) {
                    Some(literal @ r::Expr::Literal { .. }) => literal.clone(),
                    _ => r::Expr::local_column_ref(source.clone()),
                };
                let expr = types::add_cast_or_convert_literal_with_collation(
                    argument,
                    ty,
                    collation.clone(),
                    self.fold_env(),
                    self.literal_column_spans.get(&source.id).copied(),
                )?;
                let source_name = Arc::clone(&source.name);
                column =
                    self.new_column_with_collation(producer, source_name, ty.clone(), collation);
                self.recorded_column_access.insert(column.id);
                exprs.push(r::ComputedColumn {
                    column: column.clone(),
                    expr,
                });
            }
            query.output_columns.push(r::OutputColumn {
                name: Arc::clone(name),
                column,
            });
        }
        if projects {
            let columns = query.output_columns.iter();
            let columns = columns.map(|output| output.column.clone()).collect();
            query.query = crate::analyzer::project_scan(query.query, exprs, columns);
        }
        Ok(query)
    }
}

pub(super) fn duplicate_column(object_type: &str, name: &str, span: Span) -> Error {
    let name = to_identifier_literal(name);
    invalid!(
        span,
        "CREATE {object_type} has columns with duplicate name {name}"
    )
}

#[derive(Clone)]
pub(crate) struct AssignedColumn<'a> {
    pub(crate) source: &'a r::ResolvedColumn,
    /// The name that the query gives it.
    pub(crate) name: &'a Arc<str>,
    pub(crate) ty: &'a Type,
    pub(crate) collation: Collation,
}

/// Where the columns that a query's output is assigned to are declared.
#[derive(Clone, Copy)]
pub(super) enum DeclaredColumns<'a> {
    LikeTable(&'a ast::PathExpression),
    List {
        columns: &'a [&'a ast::ColumnDefinition],
        span: Span,
    },
}

pub(crate) enum QueryProducer<'a> {
    Named(&'a str),
    /// The path of the view.
    RecursiveView(Vec<String>),
}

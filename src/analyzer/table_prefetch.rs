use super::time_travel::relation_arguments;
use super::{Analyzer, name_parts, name_strs};
use crate::ascii;
use crate::ast;
use crate::ast::catalog_paths::{CatalogTablePath, snapshots_in_written_order};
use crate::ast::visit::Node;
use crate::bigquery::tables_before_analysis::{
    TablesLookedUpFirst, tables_looked_up_before_analysis,
};
use crate::catalog::{StoredBodyRead, Table, TableKind};
use crate::error::{AnalysisKind, Error, Result, Span};
use crate::function::BuiltinFunction;
use crate::stable_sort;
use std::sync::Arc;

/// What the table prefetch read ahead of analysis, so a table it missed can be
/// rejected.
#[derive(Default)]
pub(super) struct Prefetch<'a> {
    /// The statement or expression this analyzer resolves.
    pub(super) root: Option<Node<'a>>,
    /// The roots of the calls that reached this analyzer's templated function body.
    pub(super) callers: Vec<Node<'a>>,
    /// Clauses the prefetch skips.
    skipped_clauses: Vec<Span>,
}

pub(crate) fn tables_looked_up_first(stmt: &ast::Statement) -> Vec<&ast::PathExpression> {
    tables_looked_up_before_analysis(stmt).map_or_else(Vec::new, |reads| {
        catalog_tables_read_first(&reads)
            .into_iter()
            .map(|table| table.path)
            .collect()
    })
}

fn catalog_tables_read_first<'a>(reads: &TablesLookedUpFirst<'a>) -> Vec<CatalogTablePath<'a>> {
    let mut tables = Node::Query(reads.query).catalog_table_paths(&[]);
    remove_self_references(&mut tables, reads);
    tables
}

/// The catalog tables a statement names, less the relation arguments it declares and a
/// recursive view's reference to itself.
pub(super) fn statement_catalog_tables(stmt: &ast::Statement) -> Vec<CatalogTablePath<'_>> {
    let relation_arguments = match &stmt.kind {
        ast::StatementKind::CreateFunction(create) => {
            relation_arguments(&create.declaration.parameters)
        }
        ast::StatementKind::CreateTableFunction(create) => {
            relation_arguments(&create.declaration.parameters)
        }
        _ => Vec::new(),
    };
    let mut tables = Node::Statement(stmt).catalog_table_paths(&relation_arguments);
    if let Some(reads) = tables_looked_up_before_analysis(stmt) {
        remove_self_references(&mut tables, &reads);
    }
    tables
}

/// Removes a recursive view's references to itself.
fn remove_self_references(tables: &mut Vec<CatalogTablePath<'_>>, reads: &TablesLookedUpFirst<'_>) {
    if let Some(view) = reads.recursive_self_reference {
        tables.retain(|table| !ascii::same_names(name_parts(view), name_parts(table.path)));
    }
}

impl Analyzer<'_> {
    pub(super) fn look_up_tables(&mut self, reads: &TablesLookedUpFirst<'_>) -> Result<()> {
        let tables = catalog_tables_read_first(reads);
        for (path, clause) in snapshots_in_written_order(&tables) {
            self.evaluate_query_snapshot_time(path, clause)?;
        }
        let views = self.find_views_among(tables)?;
        self.read_stored_bodies(views, Node::Query(reads.query))
    }

    pub(super) fn find_views_among<'t>(
        &mut self,
        mut tables: Vec<CatalogTablePath<'t>>,
    ) -> Result<Vec<(&'t ast::PathExpression, Arc<dyn Table>)>> {
        sort_tables_in_path_order(&mut tables);
        let mut views = Vec::new();
        for table in tables {
            match self.find_table(table.path) {
                Ok(found) if found.kind() == Some(TableKind::View) => {
                    views.push((table.path, found));
                }
                Ok(_) => self.catalog.read_stored_body(StoredBodyRead::Table)?,
                Err(missing) => {
                    if let Some(clause) = table.for_system_time {
                        self.resolve_query_for_system_time(table.path, clause)?;
                    }
                    return Err(missing);
                }
            }
        }
        Ok(views)
    }

    /// The stored bodies a statement names, read in path order: its views, then the routines it
    /// calls. An object missing from any of them answers ahead of a body that no longer resolves.
    pub(super) fn read_stored_bodies(
        &self,
        views: Vec<(&ast::PathExpression, Arc<dyn Table>)>,
        root: Node<'_>,
    ) -> Result<()> {
        let mut broken = None;
        let mut keep_first = |read: Result<()>| match read {
            Err(error) if error.analysis_kind() != Some(AnalysisKind::CatalogFailure) => {
                broken.get_or_insert(error);
                Ok(())
            }
            read => read,
        };
        for (path, view) in views {
            keep_first(self.read_view_body(path, &*view))?;
        }
        let mut graphs = Vec::new();
        let mut calls = Vec::new();
        for node in root.descendants() {
            match node {
                Node::Expr(ast::Expr::FunctionCall { name, .. }) => calls.push((name, false)),
                Node::Tvf(call) => calls.push((&call.name, true)),
                Node::GraphTableQuery(query) => graphs.extend(&query.graph),
                Node::GqlGraphPatternQuery(query) => graphs.extend(&query.graph),
                Node::GqlLinearOpsQuery(query) => graphs.extend(&query.graph),
                _ => {}
            }
        }
        stable_sort::sort_by(&mut calls, |(a, _), (b, _)| path_order(a, b));
        for (name, is_table_function) in calls {
            keep_first(self.read_routine(name, is_table_function))?;
        }
        sort_in_path_order(&mut graphs);
        for graph in graphs {
            keep_first(self.read_graph(graph))?;
        }
        broken.map_or(Ok(()), Err)
    }

    /// A graph the catalog cannot find answers where the statement names it; one that no longer
    /// resolves answers here, ahead of the statement's own names.
    fn read_graph(&self, path: &ast::PathExpression) -> Result<()> {
        super::catalog_hit(self.catalog.find_property_graph(&name_strs(path)), None).map(|_| ())
    }

    fn read_routine(&self, name: &ast::PathExpression, is_table_function: bool) -> Result<()> {
        let names = name_strs(name);
        if is_table_function && let Ok(function) = self.catalog.find_table_valued_function(&names) {
            return self
                .catalog
                .read_stored_body(StoredBodyRead::CalledTableFunction(&*function));
        }
        let builtin = match names.as_slice() {
            [single] if !single.contains('.') => BuiltinFunction::lookup_by_name_or_alias(single),
            _ => BuiltinFunction::lookup(&names),
        };
        match self.catalog.find_function(&names) {
            Ok(function) if builtin.is_none() => self
                .catalog
                .read_stored_body(StoredBodyRead::CalledFunction(&*function)),
            _ => Ok(()),
        }
    }

    /// A statement that reads `table` through `path` answers for a view's body
    /// here, which a statement writing the view or asking about it does not.
    pub(super) fn read_view_body(
        &self,
        path: &ast::PathExpression,
        table: &dyn Table,
    ) -> Result<()> {
        if table.kind() != Some(TableKind::View) {
            return Ok(());
        }
        self.catalog.read_stored_body(StoredBodyRead::NamedView {
            view: table,
            written_path: &name_strs(path),
        })
    }

    #[inline(never)]
    pub(super) fn skip_clauses_in_prefetch(&mut self, select: &ast::Select) {
        let qualify = select.qualify.as_ref().map(|clause| clause.span);
        let window = select.window_clause.as_ref().map(|clause| clause.span);
        self.prefetch.skipped_clauses.extend(qualify);
        self.prefetch.skipped_clauses.extend(window);
    }

    /// Rejects a table named only in clauses that the prefetch skips.
    pub(super) fn reject_table_missed_by_prefetch(&self, path: &ast::PathExpression) -> Result<()> {
        let prefetch = &self.prefetch;
        let is_skipped = prefetch
            .skipped_clauses
            .iter()
            .any(|clause| clause.start <= path.span.start && path.span.end <= clause.end);
        let mut roots = prefetch.root.iter().chain(&prefetch.callers);
        if !is_skipped
            || roots.any(|&root| {
                prefetched_paths(root)
                    .any(|prefetched| dotted_components(prefetched).eq(dotted_components(path)))
            })
        {
            return Ok(());
        }
        if self
            .prefetch
            .root
            .is_some_and(policy_predicate_names_unqualified_table)
        {
            return Err(Error::unsupported(
                "a table written only in QUALIFY or WINDOW inside a row access policy predicate \
                 that names a table without its project (BigQuery rejects such a predicate \
                 before analysis)",
            ));
        }
        Err(Error::name_not_found(
            Some(path.span),
            self.table_not_found_sentence(path),
        ))
    }
}

fn unhinted(root: Node<'_>) -> Node<'_> {
    match root {
        Node::Statement(statement) => Node::Statement(statement.unhinted()),
        other => other,
    }
}

fn policy_predicate_names_unqualified_table(root: Node<'_>) -> bool {
    let Node::Statement(ast::Statement {
        kind: ast::StatementKind::CreateRowAccessPolicy(policy),
        ..
    }) = unhinted(root)
    else {
        return false;
    };
    Node::Expr(&policy.filter_using.predicate)
        .descendants()
        .filter_map(Node::as_table_path)
        .any(|path| dotted_components(path).count() < 3)
}

fn prefetched_paths(root: Node<'_>) -> impl Iterator<Item = &ast::PathExpression> {
    let unhinted = unhinted(root);
    let target = match unhinted {
        Node::Statement(ast::Statement {
            kind: ast::StatementKind::CreateTable(create),
            ..
        }) => create.like_path.as_ref(),
        Node::Statement(ast::Statement {
            kind: ast::StatementKind::CreateRowAccessPolicy(policy),
            ..
        }) => Some(&policy.target),
        Node::Statement(statement) => statement.dml_target_path(),
        _ => None,
    };
    let referenced = unhinted.descendants().filter_map(|node| match node {
        Node::ForeignKeyReference(reference) => Some(&reference.path),
        _ => None,
    });
    target.into_iter().chain(referenced).chain(
        unhinted
            .catalog_table_paths(&[])
            .into_iter()
            .map(|table| table.path),
    )
}

pub(super) fn sort_in_path_order(paths: &mut [&ast::PathExpression]) {
    stable_sort::sort_by(paths, |a, b| path_order(a, b));
}

pub(super) fn sort_tables_in_path_order(tables: &mut [CatalogTablePath<'_>]) {
    stable_sort::sort_by(tables, |a, b| path_order(a.path, b.path));
}

// Inlined, this iterator comparison is copied into every kernel of each sort that uses it: tens
// of kilobytes of code for a few short, cold sorts.
#[inline(never)]
fn path_order(a: &ast::PathExpression, b: &ast::PathExpression) -> std::cmp::Ordering {
    dotted_components(a).cmp(dotted_components(b))
}

fn dotted_components(path: &ast::PathExpression) -> impl Iterator<Item = &str> {
    crate::bigquery::temporary_table::dotted_pieces(name_parts(path))
}

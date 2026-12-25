use super::{Analyzer, name_parts};
use crate::ascii::{self, EqIgnoreCase as _};
use crate::ast;
use crate::ast::catalog_paths::{CatalogTablePath, snapshots_in_source_order};
use crate::ast::visit::Node;
use crate::bigquery::tables_before_analysis::{TableLookup, tables_looked_up_before_analysis};
use crate::bigquery::temporary_table::path_pieces;
use crate::catalog::{SnapshotChecks, StoredBodyRead, Table, TableKind};
use crate::error::{AnalysisKind, Error, Result};
use crate::function::BuiltinFunction;
use crate::stable_sort;
use std::sync::Arc;

fn catalog_tables_read_first<'a>(reads: &TableLookup<'a>) -> Vec<CatalogTablePath<'a>> {
    let mut tables = reads.reader.catalog_table_paths();
    remove_self_references(&mut tables, reads);
    tables
}

/// The catalog tables a statement names, less a recursive view's reference to itself.
pub(super) fn statement_catalog_tables(stmt: &ast::Statement) -> Vec<CatalogTablePath<'_>> {
    let mut tables = Node::Statement(stmt).catalog_table_paths();
    if let Some(reads) = tables_looked_up_before_analysis(stmt) {
        remove_self_references(&mut tables, &reads);
    }
    tables
}

/// Removes a recursive view's references to itself.
fn remove_self_references(tables: &mut Vec<CatalogTablePath<'_>>, reads: &TableLookup<'_>) {
    if let Some(view) = reads.recursive_view {
        tables.retain(|table| !ascii::same_names(name_parts(view), name_parts(table.path)));
    }
}

impl Analyzer<'_> {
    pub(super) fn look_up_tables(&mut self, reads: &TableLookup<'_>) -> Result<()> {
        let tables = catalog_tables_read_first(reads);
        let snapshots = [
            snapshots_in_source_order(&reads.named),
            snapshots_in_source_order(&tables),
        ];
        for (path, clause) in snapshots.into_iter().flatten() {
            self.read_table_snapshot_before_type(path, clause, SnapshotChecks::TimeOnly)?;
        }
        let views = (self.find_views_among(tables, &reads.named))
            .map_err(|error| self.unqualified_table(reads).unwrap_or(error))?;
        self.read_stored_bodies(views, reads.reader)
    }

    /// The error of the first table without a dataset that the catalog refuses for that, which
    /// BigQuery gives before it finds that any table is missing.
    fn unqualified_table(&self, reads: &TableLookup<'_>) -> Option<Error> {
        let mut tables = catalog_tables_read_first(reads);
        tables.extend(&reads.named);
        tables.retain(|table| {
            let mut pieces = path_pieces(table.path);
            let is_view =
                (pieces.next()).is_some_and(|name| name.eq_ignore_case("INFORMATION_SCHEMA"));
            is_view || pieces.next().is_none()
        });
        sort_tables_in_path_order(&mut tables);
        (tables.iter())
            .filter_map(|table| self.find_table(table.path).err())
            .find(|error| error.analysis_kind() == Some(AnalysisKind::CatalogFailure))
    }

    /// Finds all of `tables`, which queries read, and of `named`, and returns the views among those
    /// that queries read.
    pub(super) fn find_views_among<'t>(
        &mut self,
        mut tables: Vec<CatalogTablePath<'t>>,
        named: &[CatalogTablePath<'t>],
    ) -> Result<Vec<(&'t ast::PathExpression, Arc<dyn Table>)>> {
        sort_tables_in_path_order(&mut tables);
        let mut named = named.to_vec();
        sort_tables_in_path_order(&mut named);
        let mut named = named.into_iter().peekable();
        let mut views = Vec::new();
        for table in tables {
            while let Some(named) =
                named.next_if(|named| path_order(named.path, table.path).is_lt())
            {
                self.find_catalog_table(named)?;
            }
            let found = self.find_catalog_table(table)?;
            if found.kind == TableKind::View {
                views.push((table.path, found));
            } else {
                self.catalog.read_stored_body(StoredBodyRead::Table)?;
            }
        }
        for table in named {
            self.find_catalog_table(table)?;
        }
        Ok(views)
    }

    fn find_catalog_table(&mut self, table: CatalogTablePath<'_>) -> Result<Arc<dyn Table>> {
        self.find_table(table.path).or_else(|missing| {
            if let Some(clause) = table.for_system_time {
                self.resolve_query_for_system_time(table.path, clause)?;
            }
            Err(missing)
        })
    }

    /// Reads the stored bodies a statement names in path order: its views, the routines it calls,
    /// then its graphs. A missing object is reported ahead of a body that no longer resolves.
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

    /// Reports a graph that no longer resolves ahead of the statement's own names. A missing graph
    /// is reported where the statement names it.
    fn read_graph(&self, path: &ast::PathExpression) -> Result<()> {
        super::catalog_hit(self.catalog.find_property_graph(&path.name_strs()), None).map(|_| ())
    }

    fn read_routine(&self, name: &ast::PathExpression, is_table_function: bool) -> Result<()> {
        let names = name.name_strs();
        if is_table_function && let Ok(function) = self.catalog.find_table_valued_function(&names) {
            return self
                .catalog
                .read_stored_body(StoredBodyRead::CalledTableFunction(&*function));
        }
        let builtin = BuiltinFunction::lookup(&names);
        match self.catalog.find_function(&names) {
            Ok(function) if builtin.is_none() => self
                .catalog
                .read_stored_body(StoredBodyRead::CalledFunction(&*function)),
            _ => Ok(()),
        }
    }

    /// Reports a view that no longer resolves to a statement that reads it, as opposed to one that
    /// alters it or asks about it.
    pub(super) fn read_view_body(
        &self,
        path: &ast::PathExpression,
        table: &dyn Table,
    ) -> Result<()> {
        if table.kind != TableKind::View {
            return Ok(());
        }
        self.catalog.read_stored_body(StoredBodyRead::NamedView {
            view: table,
            path: &path.name_strs(),
        })
    }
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
    path_pieces(a).cmp(path_pieces(b))
}

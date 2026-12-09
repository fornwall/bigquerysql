use super::{Analyzer, name_parts, name_strs};
use crate::ascii;
use crate::ast;
use crate::ast::catalog_paths::{CatalogTablePath, snapshots_in_written_order};
use crate::ast::visit::Node;
use crate::catalog::{Catalog, StoredBodyRead, Table, TableKind};
use crate::error::{AnalysisKind, Error, Result, Span};
use crate::function::BuiltinFunction;
use crate::options::AnalyzeOptions;
use crate::product::tables_before_analysis::{
    ReadingStatement, TablesLookedUpFirst, string_literal_table_rejected_first,
    tables_looked_up_before_analysis,
};
use crate::resolved as r;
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
    clauses_left_out: Vec<Span>,
}

pub(crate) fn look_up_tables_before_analysis(
    stmt: &ast::Statement,
    src: &str,
    catalog: &dyn Catalog,
    analyze_options: &AnalyzeOptions,
) -> Result<()> {
    let Some(reads) = tables_looked_up_before_analysis(stmt) else {
        return Ok(());
    };
    let mut analyzer = Analyzer::new(catalog, src, Node::Statement(stmt), analyze_options);
    analyzer.history_timestamps = match reads.statement {
        ReadingStatement::View => analyzer.stored_body_history_timestamps(),
        ReadingStatement::Query
        | ReadingStatement::CreateTableAsSelect
        | ReadingStatement::MaterializedView => r::HistoryBoundsEvaluation::AtStatementTime,
    };
    analyzer
        .look_up_tables(&reads)
        .map_err(|e| e.with_source(src))?;
    if reads.statement == ReadingStatement::MaterializedView {
        crate::product::materialized_view_sources::read(reads.query, catalog)?;
    }
    Ok(())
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
    if let Some(target) = reads.recursive_self_reference {
        tables.retain(|table| !ascii::same_names(name_parts(target), name_parts(table.path)));
    }
    tables
}

/// A statement with no tables to look up first still reads the stored routines it calls ahead of
/// its own names.
pub(crate) fn read_routines_before_analysis(
    stmt: &ast::Statement,
    src: &str,
    catalog: &dyn Catalog,
    analyze_options: &AnalyzeOptions,
) -> Result<()> {
    if tables_looked_up_before_analysis(stmt).is_some()
        || matches!(
            stmt.kind,
            ast::StatementKind::CreateProcedure(_) | ast::StatementKind::Call(_)
        )
    {
        return Ok(());
    }
    Analyzer::new(catalog, src, Node::Statement(stmt), analyze_options)
        .read_stored_bodies(Vec::new(), Node::Statement(stmt))
        .map_err(|error| error.with_source(src))
}

/// What a stored routine's statement reads, looked up as a query's are, ahead of its body.
pub(crate) fn look_up_routine_reads(
    stmt: &ast::Statement,
    src: &str,
    catalog: &dyn Catalog,
    analyze_options: &AnalyzeOptions,
) -> Result<()> {
    let relation_arguments = match &stmt.kind {
        ast::StatementKind::CreateTableFunction(create) => {
            super::time_travel::relation_arguments(&create.declaration.parameters)
        }
        _ => Vec::new(),
    };
    let mut analyzer = Analyzer::new(catalog, src, Node::Statement(stmt), analyze_options);
    let tables = Node::Statement(stmt).catalog_table_paths(&relation_arguments);
    let views = analyzer
        .find_views_among(tables)
        .map_err(|error| error.with_source(src))?;
    analyzer
        .read_stored_bodies(views, Node::Statement(stmt))
        .map_err(|error| error.with_source(src))
}

pub(crate) fn read_snapshot_windows_before_analysis(
    stmt: &ast::Statement,
    src: &str,
    catalog: &dyn Catalog,
    analyze_options: &AnalyzeOptions,
) -> Result<()> {
    let Some(reads) = tables_looked_up_before_analysis(stmt) else {
        return Ok(());
    };
    let mut analyzer = Analyzer::new(catalog, src, Node::Statement(stmt), analyze_options);
    analyzer.history_timestamps = r::HistoryBoundsEvaluation::AtStatementTime;
    let mut tables = Node::Query(reads.query).catalog_table_paths(&[]);
    sort_tables_in_path_order(&mut tables);
    for table in tables {
        if let Some(clause) = table.for_system_time {
            analyzer
                .resolve_query_for_system_time(table.path, clause)
                .map_err(|error| error.with_source(src))?;
        }
    }
    Ok(())
}

pub(crate) fn read_snapshot_times_before_ids(
    stmt: &ast::Statement,
    src: &str,
    catalog: &dyn Catalog,
    analyze_options: &AnalyzeOptions,
) -> Result<()> {
    if matches!(stmt.kind, ast::StatementKind::CreateProcedure(_)) {
        return Ok(());
    }
    read_statement_snapshot_times(stmt, src, catalog, analyze_options)
        .map_err(|error| string_literal_table_rejected_first(stmt, src, error))
}

fn read_statement_snapshot_times(
    stmt: &ast::Statement,
    src: &str,
    catalog: &dyn Catalog,
    analyze_options: &AnalyzeOptions,
) -> Result<()> {
    if let ast::StatementKind::CreateTable(create) = &stmt.kind {
        super::ddl::reject_malformed_created_table_name(create)
            .map_err(|error| error.with_source(src))?;
    }
    let mut analyzer = Analyzer::new(catalog, src, Node::Statement(stmt), analyze_options);
    let tables = statement_catalog_tables(stmt);
    read_snapshot_times(Node::Statement(stmt), &tables, src, &mut analyzer)
}

/// The catalog tables a statement names, less the relation arguments it declares and a
/// recursive view's reference to itself.
pub(super) fn statement_catalog_tables(stmt: &ast::Statement) -> Vec<CatalogTablePath<'_>> {
    let relation_arguments = match &stmt.kind {
        ast::StatementKind::CreateFunction(create) => {
            super::time_travel::relation_arguments(&create.declaration.parameters)
        }
        ast::StatementKind::CreateTableFunction(create) => {
            super::time_travel::relation_arguments(&create.declaration.parameters)
        }
        _ => Vec::new(),
    };
    let mut tables = Node::Statement(stmt).catalog_table_paths(&relation_arguments);
    if let Some(reads) = tables_looked_up_before_analysis(stmt)
        && let Some(target) = reads.recursive_self_reference
    {
        tables.retain(|table| !ascii::same_names(name_parts(target), name_parts(table.path)));
    }
    tables
}

pub(crate) fn read_expression_snapshot_times_before_ids(
    expression: &ast::Expr,
    src: &str,
    catalog: &dyn Catalog,
    analyze_options: &AnalyzeOptions,
) -> Result<()> {
    let node = Node::Expr(expression);
    let mut analyzer = Analyzer::new(catalog, src, node, analyze_options);
    let tables = node.catalog_table_paths(&[]);
    read_snapshot_times(node, &tables, src, &mut analyzer)
}

fn read_snapshot_times(
    node: Node<'_>,
    tables: &[crate::ast::catalog_paths::CatalogTablePath<'_>],
    src: &str,
    analyzer: &mut Analyzer<'_>,
) -> Result<()> {
    let snapshots = snapshots_in_written_order(tables);
    for node in node.descendants() {
        let source = match node {
            Node::CloneDataSource(source) => Some((&source.path, source.for_system_time.as_ref())),
            Node::CopyDataSource(source) => Some((&source.path, source.for_system_time.as_ref())),
            _ => None,
        };
        if let Some((path, Some(clause))) = source {
            let expression = analyzer
                .resolve_ddl_snapshot_expression(clause)
                .map_err(|error| error.with_source(src))?;
            analyzer
                .read_table_snapshot_before_type(
                    path,
                    &expression,
                    crate::catalog::SnapshotChecks::TimeOnly,
                )
                .map_err(|error| error.with_source(src))?;
        }
    }
    for (path, clause) in snapshots {
        analyzer
            .evaluate_query_snapshot_time(path, clause)
            .map_err(|error| error.with_source(src))?;
    }
    Ok(())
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

    fn find_views_among<'t>(
        &mut self,
        mut tables: Vec<crate::ast::catalog_paths::CatalogTablePath<'t>>,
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
        let mut answer = |read: Result<()>| match read {
            Err(rejection) if rejection.analysis_kind() == Some(AnalysisKind::CatalogFailure) => {
                Err(rejection)
            }
            Err(rejection) => {
                broken.get_or_insert(rejection);
                Ok(())
            }
            Ok(()) => Ok(()),
        };
        for (path, view) in views {
            answer(self.read_view_body(path, &*view))?;
        }
        let mut graphs = Vec::new();
        let mut calls: Vec<_> = root
            .descendants()
            .filter_map(|node| match node {
                Node::Expr(ast::Expr::FunctionCall { name, .. }) => Some((name, false)),
                Node::Tvf(call) => Some((&call.name, true)),
                Node::GraphTableQuery(query) => {
                    graphs.extend(query.graph.as_ref());
                    None
                }
                Node::GqlGraphPatternQuery(query) => {
                    graphs.extend(query.graph.as_ref());
                    None
                }
                Node::GqlLinearOpsQuery(query) => {
                    graphs.extend(query.graph.as_ref());
                    None
                }
                _ => None,
            })
            .collect();
        stable_sort::sort_by(&mut calls, |(a, _), (b, _)| path_order(a, b));
        for (name, in_table_position) in calls {
            answer(self.read_routine(name, in_table_position))?;
        }
        sort_in_path_order(&mut graphs);
        for graph in graphs {
            answer(self.read_graph(graph))?;
        }
        broken.map_or(Ok(()), Err)
    }

    /// A graph the catalog cannot find answers where the statement names it; one that no longer
    /// resolves answers here, ahead of the statement's own names.
    fn read_graph(&self, path: &ast::PathExpression) -> Result<()> {
        super::catalog_hit(self.catalog.find_property_graph(&name_strs(path)), None).map(|_| ())
    }

    fn read_routine(&self, name: &ast::PathExpression, in_table_position: bool) -> Result<()> {
        let names = name_strs(name);
        if in_table_position && let Ok(function) = self.catalog.find_table_valued_function(&names) {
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
        table: &dyn crate::catalog::Table,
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
    pub(super) fn leave_out_of_prefetch(&mut self, select: &ast::Select) {
        if let Some(qualify) = &select.qualify {
            self.prefetch.clauses_left_out.push(qualify.span);
        }
        if let Some(window_clause) = &select.window_clause {
            self.prefetch.clauses_left_out.push(window_clause.span);
        }
    }

    pub(super) fn reject_table_left_out_of_prefetch(
        &self,
        path: &ast::PathExpression,
    ) -> Result<()> {
        let written_in_a_clause_left_out = self
            .prefetch
            .clauses_left_out
            .iter()
            .any(|clause| clause.start <= path.span.start && path.span.end <= clause.end);
        if !written_in_a_clause_left_out
            || self
                .prefetch
                .root
                .iter()
                .chain(&self.prefetch.callers)
                .any(|&root| {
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
                 that names a table without its project (real BigQuery refuses such a predicate \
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
    let mut unhinted = root;
    while let Node::Statement(ast::Statement {
        kind: ast::StatementKind::Hinted(hinted),
        ..
    }) = unhinted
    {
        unhinted = Node::Statement(&hinted.statement);
    }
    unhinted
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
    let read_by_the_statement = match unhinted {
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
    let referenced_by_a_foreign_key = unhinted.descendants().filter_map(|node| match node {
        Node::ForeignKeyReference(reference) => Some(&reference.path),
        _ => None,
    });
    read_by_the_statement
        .into_iter()
        .chain(referenced_by_a_foreign_key)
        .chain(
            unhinted
                .catalog_table_paths(&[])
                .into_iter()
                .map(|table| table.path),
        )
}

pub(super) fn sort_in_path_order(paths: &mut [&ast::PathExpression]) {
    stable_sort::sort_by(paths, |a, b| path_order(a, b));
}

fn sort_tables_in_path_order(tables: &mut [CatalogTablePath<'_>]) {
    stable_sort::sort_by(tables, |a, b| path_order(a.path, b.path));
}

// Inlined, this iterator comparison is copied into every kernel of each sort that uses it: tens
// of kilobytes of code for a few short, cold sorts.
#[inline(never)]
fn path_order(a: &ast::PathExpression, b: &ast::PathExpression) -> std::cmp::Ordering {
    dotted_components(a).cmp(dotted_components(b))
}

fn dotted_components(path: &ast::PathExpression) -> impl Iterator<Item = &str> {
    crate::product::temporary_table::dotted_pieces(name_parts(path))
}

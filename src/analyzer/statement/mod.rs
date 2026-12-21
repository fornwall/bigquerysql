use super::{Analyzer, QUERY_PRODUCER, Scope, output_columns, select::select_as, table_prefetch};
use crate::analysis::Analysis;
use crate::ast;
use crate::ast::visit::Node;
use crate::bigquery::post_resolver;
use crate::bigquery::tables_before_analysis::string_literal_table_rejected_first;
use crate::catalog::Catalog;
use crate::error::{Error, Result};
use crate::options::AnalyzeOptions;
use crate::resolved as r;

mod grant;
mod output;
mod procedure_call;

pub(crate) fn analyze(
    stmt: &ast::Statement,
    src: &str,
    catalog: &dyn Catalog,
    analyze_options: &AnalyzeOptions,
) -> Result<Analysis> {
    let mut analyzer = Analyzer::new(catalog, src, Node::Statement(stmt), analyze_options);
    analyzer.prefetch.root = Some(Node::Statement(stmt));
    let resolved = resolve(&mut analyzer, stmt)
        .map_err(|e| string_literal_table_rejected_first(stmt, src, e.with_source(src)))?;
    finish_analysis(analyzer, resolved, src, false, None)
}

pub(super) fn finish_analysis(
    analyzer: Analyzer<'_>,
    mut resolved: r::Statement,
    src: &str,
    folded_script: bool,
    request_catalog: Option<&dyn Catalog>,
) -> Result<Analysis> {
    let analyze_options = analyzer.analyze_options;
    let undeclared_parameters = analyzer
        .undeclared
        .finish(analyze_options.query_parameters())
        .map_err(|e| e.with_source(src))?;
    let facts = post_resolver::ResolverFacts {
        stored_body_catalog: analyzer.facts.reads_stored_body.then_some(analyzer.catalog),
        with_recursive_placed: analyzer.facts.with_recursive_placed_before_resolution,
        resolves_measure_aggregate: analyzer.facts.resolves_measure_aggregate,
        stored_bodies: analyze_options.stored_bodies(),
    };
    post_resolver::validate(
        &mut resolved,
        analyzer.deferred_errors,
        facts,
        analyze_options,
        folded_script,
        request_catalog,
        analyzer.catalog,
    )
    .map_err(|e| e.with_source(src))?;
    Ok(Analysis::new(
        resolved,
        analyzer.warnings.into_warnings(),
        undeclared_parameters,
    ))
}

pub(super) fn resolve(analyzer: &mut Analyzer, stmt: &ast::Statement) -> Result<r::Statement> {
    if let ast::StatementKind::Hinted(hinted) = &stmt.kind {
        let mut resolved = resolve(analyzer, &hinted.statement)?;
        resolved.set_hint_list(analyzer.resolve_hint(Some(&hinted.hint))?);
        return Ok(resolved);
    }

    if let Some(error) = crate::bigquery::unanalyzed_statement_rejection(&stmt.kind, stmt.span) {
        return Err(error);
    }
    let recursion_error =
        crate::bigquery::with_recursive::with_recursive_rejected_before_resolution(
            stmt,
            analyzer.src,
            analyzer.analyze_options.temporary_table_holder(),
        )
        .err();
    analyzer.facts.with_recursive_placed_before_resolution = true;
    // A missing table's error precedes the misplaced recursion's.
    let recursion_error = match recursion_error {
        Some(error) if all_named_tables_found(analyzer, stmt) => return Err(error),
        error => error,
    };

    let unsupported = |construct: &str| Err(Error::unsupported(format!("resolving {construct}")));
    let mut resolved = match &stmt.kind {
        ast::StatementKind::Hinted(_) => {
            unreachable!("a hinted statement returned above, with its hints attached")
        }
        ast::StatementKind::Query(qs) => {
            analyzer.history_timestamps = r::HistoryBoundsEvaluation::AtStatementTime;
            let (query, namelist) = analyzer.resolve_statement_query(&qs.query, QUERY_PRODUCER)?;
            let query = r::QueryStmt {
                hint_list: Vec::new(),
                output_columns: output_columns(&namelist),
                is_value_table: select_as::is_value_table(&namelist),
                query,
            };
            Ok(r::Statement::Query(query))
        }

        ast::StatementKind::Subpipeline(_) => unsupported("a standalone subpipeline"),
        ast::StatementKind::CreateTable(c) => {
            analyzer.history_timestamps = r::HistoryBoundsEvaluation::AtStatementTime;
            analyzer.resolve_create_table(c)
        }
        ast::StatementKind::CreateExternalTable(c) => analyzer.resolve_create_external_table(c),
        ast::StatementKind::CreateSnapshotTable(c) => analyzer.resolve_create_snapshot_table(c),
        ast::StatementKind::CreateFunction(c) => {
            analyzer.defer_body();
            analyzer.resolve_create_function(c)
        }
        ast::StatementKind::CreateTableFunction(c) => {
            analyzer.defer_body();
            analyzer.history_timestamps = analyzer.stored_body_history_timestamps();
            analyzer.resolve_create_table_function(c)
        }
        ast::StatementKind::CreateProcedure(c) => analyzer.resolve_create_procedure(c),
        ast::StatementKind::CreateView(c) => {
            analyzer.history_timestamps = match c.kind {
                ast::ViewKind::View => {
                    analyzer.defer_body();
                    analyzer.stored_body_history_timestamps()
                }
                ast::ViewKind::Materialized => r::HistoryBoundsEvaluation::AtStatementTime,
                ast::ViewKind::Approx => r::HistoryBoundsEvaluation::Unmeasured,
            };
            analyzer.resolve_create_view(c)
        }
        ast::StatementKind::CreateIndex(c) => analyzer.resolve_create_index(c),
        ast::StatementKind::CreateModel(c) => analyzer.resolve_create_model(c),
        ast::StatementKind::CreateSchema(c) => analyzer.resolve_create_schema(c),
        ast::StatementKind::CreateExternalSchema(c) => analyzer.resolve_create_external_schema(c),
        ast::StatementKind::CreateConnection(c) => analyzer.resolve_create_connection(c),
        ast::StatementKind::CreatePropertyGraph(c) => analyzer.resolve_create_property_graph(c),
        ast::StatementKind::CreateRowAccessPolicy(c) => {
            analyzer.resolve_create_row_access_policy(c)
        }
        ast::StatementKind::CreateEntity(c) => analyzer.resolve_create_entity(c),
        ast::StatementKind::Drop(d) => analyzer.resolve_drop(d),
        ast::StatementKind::DropObject(s) if s.kind == ast::SchemaObjectKind::Function => {
            analyzer.resolve_drop_function(s)
        }
        ast::StatementKind::DropObject(s) if s.kind == ast::SchemaObjectKind::TableFunction => {
            analyzer.resolve_drop_table_function(s)
        }
        ast::StatementKind::DropObject(s)
            if matches!(
                s.kind,
                ast::SchemaObjectKind::MaterializedView | ast::SchemaObjectKind::SnapshotTable
            ) =>
        {
            analyzer.resolve_drop_relation(s)
        }
        ast::StatementKind::DropObject(s) if let Some(index_type) = s.kind.index_type() => {
            analyzer.resolve_drop_index(s, index_type)
        }
        ast::StatementKind::DropObject(s) => unsupported(&format!("DROP {}", s.kind.name())),
        ast::StatementKind::DropRowAccessPolicy(d) => analyzer.resolve_drop_row_access_policy(d),
        ast::StatementKind::DropAllRowAccessPolicies(d) => {
            analyzer.resolve_drop_all_row_access_policies(d)
        }
        ast::StatementKind::Undrop(u) => analyzer.resolve_undrop(u),
        ast::StatementKind::Grant(g) => analyzer.resolve_grant(g),
        ast::StatementKind::Revoke(r) => analyzer.resolve_revoke(r),
        ast::StatementKind::DropEntity(s) => analyzer.resolve_drop_entity(s),
        ast::StatementKind::Alter(a) => analyzer.resolve_alter(a),
        ast::StatementKind::AlterIndex(s) => analyzer.resolve_alter_index(s),
        ast::StatementKind::AlterEntity(s) => analyzer.resolve_alter_entity(s),
        ast::StatementKind::Insert(i) => return analyzer.resolve_insert(i),
        ast::StatementKind::Delete(d) => return analyzer.resolve_delete(d),
        ast::StatementKind::Update(u) => return analyzer.resolve_update(u),
        ast::StatementKind::Merge(m) => return analyzer.resolve_merge(m),
        ast::StatementKind::Truncate(t) => analyzer.resolve_truncate(t),
        ast::StatementKind::Begin(b) if b.modes.is_some() => Err(Error::feature_not_enabled(
            Some(b.span),
            crate::bigquery::TRANSACTION_MODES_ARE_NOT_SUPPORTED,
        )),
        ast::StatementKind::Begin(_) => Ok(r::Statement::Begin(r::BeginStmt {
            hint_list: Vec::new(),
        })),
        ast::StatementKind::SingleAssignment(_)
        | ast::StatementKind::SystemVariableAssignment(_)
        | ast::StatementKind::AssignmentFromStruct(_) => unsupported("SET"),
        ast::StatementKind::Commit(_) => Ok(r::Statement::Commit(r::CommitStmt {
            hint_list: Vec::new(),
        })),
        ast::StatementKind::Rollback(_) => Ok(r::Statement::Rollback(r::RollbackStmt {
            hint_list: Vec::new(),
        })),
        ast::StatementKind::Assert(a) => analyzer.resolve_assert(a),
        ast::StatementKind::Call(c) => analyzer.resolve_call(c),
        ast::StatementKind::ExecuteImmediate(_) => unsupported("EXECUTE IMMEDIATE"),
        ast::StatementKind::ExportData(s) => analyzer.resolve_export_data(s),
        ast::StatementKind::ExportModel(s) => analyzer.resolve_export_model(s),
        ast::StatementKind::ExportMetadata(s) => analyzer.resolve_export_metadata(s),
        ast::StatementKind::LoadData(s) => analyzer.resolve_load_data(s),
        ast::StatementKind::BeginEndBlock(_) => unsupported("BEGIN...END"),
        ast::StatementKind::If(_) => unsupported("IF"),
        ast::StatementKind::Case(_) => unsupported("CASE"),
        ast::StatementKind::While(w) if w.condition.is_none() => unsupported("LOOP"),
        ast::StatementKind::While(_) => unsupported("WHILE"),
        ast::StatementKind::Repeat(_) => unsupported("REPEAT"),
        ast::StatementKind::ForIn(_) => unsupported("FOR...IN"),
        ast::StatementKind::VariableDeclaration(_) => unsupported("DECLARE"),
        ast::StatementKind::Break(_) => unsupported("BREAK"),
        ast::StatementKind::Continue(_) => unsupported("CONTINUE"),
        ast::StatementKind::Return(_) => unsupported("RETURN"),
        ast::StatementKind::Raise(_) => unsupported("RAISE"),
        _ => unreachable!("`unanalyzed_statement_rejection` rejects the other kinds"),
    }?;
    if let Some(error) = recursion_error {
        return Err(error);
    }
    output::reject_unreturnable_types(&resolved, stmt.span)?;
    analyzer.prune_columns(&mut resolved);
    Ok(resolved)
}

impl Analyzer<'_> {
    fn resolve_assert(&mut self, stmt: &ast::AssertStatement) -> Result<r::Statement> {
        let expression =
            self.resolve_expr_in_clause("Expression clause", &stmt.expr, &Scope::empty())?;
        let expression = self.coerce_to_bool(expression, "ASSERT expression", stmt.expr.span())?;
        let description = match &stmt.description {
            None => String::new(),
            Some(ast::Expr::StringLiteral { value, .. }) => value.clone(),
            Some(_) => {
                unreachable!("the ASSERT grammar allows only a string literal as the description")
            }
        };
        Ok(r::Statement::Assert(r::AssertStmt {
            hint_list: Vec::new(),
            expression,
            description,
        }))
    }
}

fn all_named_tables_found(analyzer: &Analyzer, stmt: &ast::Statement) -> bool {
    let probe = Analyzer::new(
        analyzer.catalog,
        analyzer.src,
        Node::Statement(stmt),
        analyzer.analyze_options,
    );
    table_prefetch::statement_catalog_tables(stmt)
        .iter()
        .all(|table| probe.find_table(table.path).is_ok())
}

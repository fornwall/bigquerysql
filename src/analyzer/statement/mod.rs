use super::ddl::{entity, row_access_policy};
use super::prune::prune;
use super::{Analyzer, QUERY_PRODUCER, Request, Scope, output_columns};
use crate::analysis::Analysis;
use crate::ast::visit::Node;
use crate::ast::{self, StatementKind as S};
use crate::bigquery::clauses::{clause_error, connection_found_before_analysis};
use crate::bigquery::object_name::target_error;
use crate::bigquery::post_resolver::{self, AnalysisRoot};
use crate::catalog::Catalog;
use crate::error::{Error, Result};
use crate::options::AnalyzeOptions;
use crate::resolved as r;
use std::mem::ManuallyDrop;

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
    let resolved = resolve(&mut analyzer, stmt).map_err(|error| {
        let request = Request::new(stmt, src, catalog, analyze_options);
        let error = request.error_before_analysis_or(error);
        match stmt.kind {
            // BigQuery runs the statement as a script.
            S::Call(_) | S::CreateProcedure(_) if !analyze_options.in_script_or_session => {
                error.of_script_step(stmt.span).with_source(src)
            }
            _ => error,
        }
    })?;
    finish_analysis(&mut analyzer, resolved, src, AnalysisRoot::Statement, None)
}

pub(super) fn finish_analysis(
    analyzer: &mut Analyzer<'_>,
    mut resolved: Box<r::Statement>,
    src: &str,
    root: AnalysisRoot,
    request_catalog: Option<&dyn Catalog>,
) -> Result<Analysis> {
    let contents = prune(
        &mut resolved,
        std::mem::take(&mut analyzer.recorded_column_access),
    );
    let analyze_options = analyzer.analyze_options;
    let undeclared_parameters = std::mem::take(&mut analyzer.undeclared)
        .finish()
        .map_err(|e| e.with_source(src))?;
    let context = post_resolver::Context {
        options: analyze_options,
        catalog: analyzer.catalog,
        request_catalog,
        root,
        uses: analyzer.uses,
        contents,
        hints: &analyzer.statement_hints,
    };
    let deferred = std::mem::take(&mut analyzer.deferred_errors);
    post_resolver::validate(&resolved, context, deferred).map_err(|e| e.with_source(src))?;
    if analyzer.uses.measure_aggregate {
        super::aggregate::aggregate_measures(&mut resolved, analyzer.next_column_id);
    }
    r::validate::debug_assert_valid(&resolved, src);
    Ok(Analysis {
        statement: ManuallyDrop::new(Some(resolved)),
        undeclared_parameters,
    })
}

pub(super) fn resolve(analyzer: &mut Analyzer, stmt: &ast::Statement) -> Result<Box<r::Statement>> {
    if let S::Hinted(hinted) = &stmt.kind {
        let resolved = resolve(analyzer, &hinted.statement)?;
        analyzer.statement_hints = analyzer.resolve_hint(Some(&hinted.hint))?;
        return Ok(resolved);
    }

    if let Some(error) = clause_error(stmt) {
        return Err(error);
    }
    let in_script_or_session = analyzer.analyze_options.in_script_or_session;
    let recursion_error =
        crate::bigquery::with_recursive::check_placement(stmt, analyzer.src, in_script_or_session)
            .err();
    // A missing table's error precedes the misplaced recursion's.
    let recursion_error = match recursion_error {
        Some(error) if all_named_tables_found(analyzer, stmt) => return Err(error),
        error => error,
    };

    analyzer.look_up_connection(connection_found_before_analysis(stmt, in_script_or_session))?;

    let transaction = |command| Ok(r::Statement::Transaction(r::TransactionStmt { command }));
    let resolved = match &stmt.kind {
        S::Hinted(_) => {
            unreachable!("a hinted statement returned above")
        }
        S::Query(qs) => {
            let (query, Scope { columns, .. }) =
                analyzer.resolve_query(&qs.query, QUERY_PRODUCER)?;
            let query = r::QueryStmt {
                output_columns: output_columns(&columns),
                is_value_table: columns.is_value_table(),
                query,
            };
            Ok(r::Statement::Query(query))
        }

        S::Subpipeline(_) => Err(Error::unsupported("a standalone subpipeline")),
        S::CreateTable(c) => analyzer.resolve_create_table(c),
        S::CreateExternalTable(c) => analyzer.resolve_create_external_table(c),
        S::CreateSnapshotTable(c) => analyzer.resolve_create_snapshot_table(c),
        S::CreateFunction(c) => {
            analyzer.defer_body();
            analyzer.resolve_create_function(c)
        }
        S::CreateTableFunction(c) => {
            analyzer.defer_body();
            analyzer.resolve_create_table_function(c)
        }
        S::CreateProcedure(c) => analyzer.resolve_create_procedure(c),
        S::CreateView(c) => {
            if c.kind == ast::ViewKind::View {
                analyzer.defer_body();
            }
            analyzer.resolve_create_view(c)
        }
        S::CreateIndex(c) => analyzer.resolve_create_index(c),
        S::CreateModel(c) => analyzer.resolve_create_model(c),
        S::CreateSchema(c) => analyzer.resolve_create_schema(c),
        S::CreateExternalSchema(c) => analyzer.resolve_create_external_schema(c),
        S::CreateConnection(c) => analyzer.resolve_create_connection(c),
        S::CreatePropertyGraph(c) => analyzer.resolve_create_property_graph(c),
        S::CreateRowAccessPolicy(c) => analyzer.resolve_create_row_access_policy(c),
        S::CreateEntity(c) => analyzer.resolve_create_entity(c),
        S::Drop(d) => analyzer.resolve_drop(d),
        S::DropRowAccessPolicy(d) => Ok(row_access_policy::resolve_drop_row_access_policy(d)),
        S::DropAllRowAccessPolicies(d) => {
            row_access_policy::resolve_drop_all_row_access_policies(d)
        }
        S::Undrop(u) => analyzer.resolve_undrop(u),
        S::GrantOrRevoke(g) => analyzer.resolve_grant_or_revoke(g),
        S::DropEntity(s) => entity::resolve_drop_entity(s),
        S::Alter(a) => analyzer.resolve_alter(a),
        S::AlterIndex(s) => analyzer.resolve_alter_index(s),
        S::AlterEntity(s) => analyzer.resolve_alter_entity(s),
        S::Insert(i) => analyzer.resolve_insert(i),
        S::Delete(d) => analyzer.resolve_delete(d),
        S::Update(u) => analyzer.resolve_update(u),
        S::Merge(m) => analyzer.resolve_merge(m),
        S::Truncate(t) => analyzer.resolve_truncate(t),
        S::Begin(b) if b.modes.is_some() => {
            Err(invalid!(b.span, "Transaction modes are not supported."))
        }
        S::Begin(_) => transaction(r::TransactionCommand::Begin),
        S::Commit(_) => transaction(r::TransactionCommand::Commit),
        S::Rollback(_) => transaction(r::TransactionCommand::Rollback),
        S::Assert(a) => analyzer.resolve_assert(a),
        S::Call(c) => analyzer.resolve_call(c),
        S::ExportData(s) => analyzer.resolve_export_data(s),
        S::ExportModel(s) => analyzer.resolve_export_model(s),
        S::ExportMetadata(s) => analyzer.resolve_export_metadata(s),
        S::LoadData(s) => analyzer.resolve_load_data(s),
        S::SingleAssignment(_)
        | S::SystemVariableAssignment(_)
        | S::AssignmentFromStruct(_)
        | S::ExecuteImmediate(_)
        | S::BeginEndBlock(_)
        | S::If(_)
        | S::Case(_)
        | S::While(_)
        | S::Repeat(_)
        | S::ForIn(_)
        | S::VariableDeclaration(_)
        | S::Jump(_)
        | S::Return(_)
        | S::Raise(_) => Err(Error::unsupported("a statement that only a script runs")),
        S::NotSupported(statement) => Err(crate::bigquery::statement_not_supported(statement)),
    }
    .map(Box::new)?;
    if let Some(error) =
        target_error(stmt, analyzer.analyze_options.in_script_or_session).or(recursion_error)
    {
        return Err(error);
    }
    output::reject_unreturnable_types(&resolved, stmt.span)?;
    Ok(resolved)
}

impl Analyzer<'_> {
    fn resolve_assert(&mut self, stmt: &ast::AssertStatement) -> Result<r::Statement> {
        let expression =
            self.resolve_expr_in("Expression clause", &stmt.expr, &Scope::default())?;
        let expression = self.coerce_to_bool(expression, "ASSERT expression", stmt.expr.span())?;
        let description = match &stmt.description {
            None => String::new(),
            Some(ast::Expr::StringLiteral { value, .. }) => value.clone(),
            Some(_) => {
                unreachable!("the ASSERT grammar allows only a string literal as the description")
            }
        };
        Ok(r::Statement::Assert(r::AssertStmt {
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
    Node::Statement(stmt)
        .catalog_table_paths()
        .iter()
        .all(|table| probe.find_table(table.path).is_ok())
}

use super::{
    Analyzer, QUERY_PRODUCER, key_before_analysis, output_columns, select::select_as,
    table_prefetch,
};
use crate::analysis::Analysis;
use crate::ascii::EqIgnoreCase as _;
use crate::ast;
use crate::ast::visit::Node;
use crate::bigquery::post_resolver;
use crate::bigquery::tables_before_analysis::{
    kms_keys_read_before_analysis, string_literal_table_rejected_first,
    tables_looked_up_before_analysis,
};
use crate::catalog::Catalog;
use crate::error::{Error, Result};
use crate::options::AnalyzeOptions;
use crate::resolved as r;
use std::borrow::Cow;

mod assert;
mod grant;
mod output;
mod procedure_call;
mod transaction;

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

pub(crate) fn analyze_request(
    stmt: &ast::Statement,
    src: &str,
    catalog: &dyn Catalog,
    analyze_options: &AnalyzeOptions,
) -> Result<Analysis> {
    analyze_request_in_service_order(stmt, src, catalog, analyze_options)
        .map_err(|e| string_literal_table_rejected_first(stmt, src, e))
}

fn analyze_request_in_service_order(
    stmt: &ast::Statement,
    src: &str,
    catalog: &dyn Catalog,
    analyze_options: &AnalyzeOptions,
) -> Result<Analysis> {
    key_before_analysis::read_location_before_analysis(stmt, src, catalog, analyze_options)?;
    let key_entries = kms_keys_read_before_analysis(stmt);
    if !key_entries.is_empty() {
        table_prefetch::read_snapshot_times_before_ids(stmt, src, catalog, analyze_options)?;
    }
    let keys =
        key_before_analysis::evaluate_kms_keys(stmt, key_entries, src, catalog, analyze_options)?;
    let tables_read_first = tables_looked_up_before_analysis(stmt);
    match &tables_read_first {
        Some(reads) => {
            table_prefetch::look_up_tables_before_analysis(
                stmt,
                reads,
                src,
                catalog,
                analyze_options,
            )?;
        }
        None => {
            table_prefetch::read_routines_before_analysis(stmt, src, catalog, analyze_options)?;
        }
    }
    if !keys.is_empty()
        && let Some(reads) = &tables_read_first
    {
        table_prefetch::read_snapshot_windows_before_analysis(
            stmt,
            reads,
            src,
            catalog,
            analyze_options,
        )?;
    }
    let materialized_view = matches!(
        &stmt.unhinted().kind,
        ast::StatementKind::CreateView(view) if view.kind == ast::ViewKind::Materialized
    );
    if !materialized_view {
        key_before_analysis::validate_kms_keys(&keys)?;
    }
    let mut analyzer = Analyzer::new(catalog, src, Node::Statement(stmt), analyze_options);
    analyzer.prefetch.root = Some(Node::Statement(stmt));
    let mut resolved = resolve(&mut analyzer, stmt).map_err(|e| e.with_source(src))?;
    if !keys.is_empty() {
        let options = match &mut resolved {
            r::Statement::CreateTableAsSelect(create) => &mut create.base.option_list,
            r::Statement::CreateMaterializedView(create) => &mut create.base.option_list,
            _ => {
                return Err(Error::catalog_failure(
                    None,
                    "Evaluated keys have no resolved option list",
                ));
            }
        };
        let options: Vec<_> = options
            .iter_mut()
            .filter(|option| option.name.eq_ignore_case("kms_key_name"))
            .collect();
        if options.len() != keys.len() {
            return Err(Error::catalog_failure(
                None,
                "Request option evaluation count did not match resolved options",
            ));
        }
        for (option, value) in options.into_iter().zip(keys) {
            option.set_evaluated_value(value);
        }
    }
    finish_analysis(analyzer, resolved, src, false, Some(catalog))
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
        analyzer.collected_rejections,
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

    if let Some(rejection) = crate::bigquery::unanalyzed_statement_rejection(&stmt.kind, stmt.span)
    {
        return Err(rejection);
    }
    let placement = crate::bigquery::with_recursive::with_recursive_rejected_before_resolution(
        stmt,
        analyzer.src,
        analyzer.analyze_options.temporary_table_holder(),
    );
    analyzer.facts.with_recursive_placed_before_resolution = true;
    let held_until_tables_resolve = match placement {
        Ok(()) => None,
        Err(rejection) if all_named_tables_found(analyzer, stmt) => return Err(rejection),
        Err(rejection) => Some(rejection),
    };

    let resolved: std::result::Result<_, Cow<'static, str>> = match &stmt.kind {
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

        ast::StatementKind::Subpipeline(_) => Err("a standalone subpipeline".into()),
        ast::StatementKind::CreateTable(c) => {
            analyzer.history_timestamps = r::HistoryBoundsEvaluation::AtStatementTime;
            Ok(analyzer.resolve_create_table(c)?)
        }
        ast::StatementKind::CreateExternalTable(c) => {
            Ok(analyzer.resolve_create_external_table(c)?)
        }
        ast::StatementKind::CreateSnapshotTable(c) => {
            Ok(analyzer.resolve_create_snapshot_table(c)?)
        }
        ast::StatementKind::CreateSnapshot(_)
        | ast::StatementKind::CreateLiveTable(_)
        | ast::StatementKind::CreatePropertyGraphType(_)
        | ast::StatementKind::AlterRowAccessPolicy(_)
        | ast::StatementKind::AlterAllRowAccessPolicies(_)
        | ast::StatementKind::Import(_)
        | ast::StatementKind::Module(_)
        | ast::StatementKind::ParameterAssignment(_)
        | ast::StatementKind::CreateDatabase(_)
        | ast::StatementKind::CreateSequence(_)
        | ast::StatementKind::CreateConstant(_)
        | ast::StatementKind::CreatePrivilegeRestriction(_)
        | ast::StatementKind::DropPrivilegeRestriction(_)
        | ast::StatementKind::AlterPrivilegeRestriction(_)
        | ast::StatementKind::StartBatch(_)
        | ast::StatementKind::RunBatch(_)
        | ast::StatementKind::AbortBatch(_)
        | ast::StatementKind::SetTransaction(_)
        | ast::StatementKind::Describe(_)
        | ast::StatementKind::Show(_)
        | ast::StatementKind::Rename(_)
        | ast::StatementKind::DefineTable(_)
        | ast::StatementKind::Analyze(_)
        | ast::StatementKind::Explain(_)
        | ast::StatementKind::CloneData(_) => {
            unreachable!("bigquery::unanalyzed_statement_rejection rejects these kinds first")
        }
        ast::StatementKind::CreateFunction(c) => {
            analyzer.defer_body();
            Ok(analyzer.resolve_create_function(c)?)
        }
        ast::StatementKind::CreateTableFunction(c) => {
            analyzer.defer_body();
            analyzer.history_timestamps = analyzer.stored_body_history_timestamps();
            Ok(analyzer.resolve_create_table_function(c)?)
        }
        ast::StatementKind::CreateProcedure(c) => Ok(analyzer.resolve_create_procedure(c)?),
        ast::StatementKind::CreateView(c) => {
            analyzer.history_timestamps = match c.kind {
                ast::ViewKind::View => {
                    analyzer.defer_body();
                    analyzer.stored_body_history_timestamps()
                }
                ast::ViewKind::Materialized => r::HistoryBoundsEvaluation::AtStatementTime,
                ast::ViewKind::Approx => r::HistoryBoundsEvaluation::Unmeasured,
            };
            Ok(analyzer.resolve_create_view(c)?)
        }
        ast::StatementKind::CreateIndex(c) => Ok(analyzer.resolve_create_index(c)?),
        ast::StatementKind::CreateModel(c) => Ok(analyzer.resolve_create_model(c)?),
        ast::StatementKind::CreateSchema(c) => Ok(analyzer.resolve_create_schema(c)?),
        ast::StatementKind::CreateExternalSchema(c) => {
            Ok(analyzer.resolve_create_external_schema(c)?)
        }
        ast::StatementKind::CreateConnection(c) => Ok(analyzer.resolve_create_connection(c)?),
        ast::StatementKind::CreatePropertyGraph(c) => {
            Ok(analyzer.resolve_create_property_graph(c)?)
        }
        ast::StatementKind::CreateRowAccessPolicy(c) => {
            Ok(analyzer.resolve_create_row_access_policy(c)?)
        }
        ast::StatementKind::CreateEntity(c) => Ok(analyzer.resolve_create_entity(c)?),
        ast::StatementKind::Drop(d) => Ok(analyzer.resolve_drop(d)?),
        ast::StatementKind::DropObject(s) if s.kind == ast::SchemaObjectKind::Function => {
            Ok(analyzer.resolve_drop_function(s)?)
        }
        ast::StatementKind::DropObject(s) if s.kind == ast::SchemaObjectKind::TableFunction => {
            Ok(analyzer.resolve_drop_table_function(s)?)
        }
        ast::StatementKind::DropObject(s)
            if matches!(
                s.kind,
                ast::SchemaObjectKind::MaterializedView | ast::SchemaObjectKind::SnapshotTable
            ) =>
        {
            Ok(analyzer.resolve_drop_relation(s)?)
        }
        ast::StatementKind::DropObject(s) if let Some(index_type) = s.kind.index_type() => {
            Ok(analyzer.resolve_drop_index(s, index_type)?)
        }
        ast::StatementKind::DropObject(s) => Err(format!("DROP {}", s.kind.name()).into()),
        ast::StatementKind::DropRowAccessPolicy(d) => {
            Ok(analyzer.resolve_drop_row_access_policy(d)?)
        }
        ast::StatementKind::DropAllRowAccessPolicies(d) => {
            Ok(analyzer.resolve_drop_all_row_access_policies(d)?)
        }
        ast::StatementKind::Undrop(u) => Ok(analyzer.resolve_undrop(u)?),
        ast::StatementKind::Grant(g) => Ok(analyzer.resolve_grant(g)?),
        ast::StatementKind::Revoke(r) => Ok(analyzer.resolve_revoke(r)?),
        ast::StatementKind::DropEntity(s) => Ok(analyzer.resolve_drop_entity(s)?),
        ast::StatementKind::Alter(a) => Ok(analyzer.resolve_alter(a)?),
        ast::StatementKind::AlterIndex(s) => Ok(analyzer.resolve_alter_index(s)?),
        ast::StatementKind::AlterEntity(s) => Ok(analyzer.resolve_alter_entity(s)?),
        ast::StatementKind::Insert(i) => return analyzer.resolve_insert(i),
        ast::StatementKind::Delete(d) => return analyzer.resolve_delete(d),
        ast::StatementKind::Update(u) => return analyzer.resolve_update(u),
        ast::StatementKind::Merge(m) => return analyzer.resolve_merge(m),
        ast::StatementKind::Truncate(t) => Ok(analyzer.resolve_truncate(t)?),
        ast::StatementKind::Begin(b) => Ok(analyzer.resolve_begin(b)?),
        ast::StatementKind::SingleAssignment(_)
        | ast::StatementKind::SystemVariableAssignment(_)
        | ast::StatementKind::AssignmentFromStruct(_) => Err("SET".into()),
        ast::StatementKind::Commit(_) => Ok(r::Statement::Commit(r::CommitStmt {
            hint_list: Vec::new(),
        })),
        ast::StatementKind::Rollback(_) => Ok(r::Statement::Rollback(r::RollbackStmt {
            hint_list: Vec::new(),
        })),
        ast::StatementKind::Assert(a) => Ok(analyzer.resolve_assert(a)?),
        ast::StatementKind::Call(c) => Ok(analyzer.resolve_call(c)?),
        ast::StatementKind::ExecuteImmediate(_) => Err("EXECUTE IMMEDIATE".into()),
        ast::StatementKind::ExportData(s) => Ok(analyzer.resolve_export_data(s)?),
        ast::StatementKind::ExportModel(s) => Ok(analyzer.resolve_export_model(s)?),
        ast::StatementKind::ExportMetadata(s) => Ok(analyzer.resolve_export_metadata(s)?),
        ast::StatementKind::LoadData(s) => Ok(analyzer.resolve_load_data(s)?),
        ast::StatementKind::BeginEndBlock(_) => Err("BEGIN...END".into()),
        ast::StatementKind::If(_) => Err("IF".into()),
        ast::StatementKind::Case(_) => Err("CASE".into()),
        ast::StatementKind::While(w) => Err(if w.condition.is_some() {
            "WHILE"
        } else {
            "LOOP"
        }
        .into()),
        ast::StatementKind::Repeat(_) => Err("REPEAT".into()),
        ast::StatementKind::ForIn(_) => Err("FOR...IN".into()),
        ast::StatementKind::VariableDeclaration(_) => Err("DECLARE".into()),
        ast::StatementKind::Break(_) => Err("BREAK".into()),
        ast::StatementKind::Continue(_) => Err("CONTINUE".into()),
        ast::StatementKind::Return(_) => Err("RETURN".into()),
        ast::StatementKind::Raise(_) => Err("RAISE".into()),
    };
    let mut resolved = resolved.map_err(|head| Error::unsupported(format!("resolving {head}")))?;
    if let Some(rejection) = held_until_tables_resolve {
        return Err(rejection);
    }
    output::reject_unreturnable_types(&resolved, stmt.span)?;
    analyzer.prune_columns(&mut resolved);
    Ok(resolved)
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

use super::*;

pub(super) fn a_statement_hint_on_a_ddl_job(stmt: &r::Statement) -> Result<()> {
    if stmt.hint_list().is_empty() || !runs_as_a_ddl_job(stmt) {
        return Ok(());
    }
    refuse("Hints (@{...}) are unsupported.")
}

pub(super) fn a_hint_the_query_plan_keeps(stmt: &r::Statement) -> Result<()> {
    let Some(name) = the_hint_the_service_answers_with(stmt) else {
        return Ok(());
    };
    refuse(format!("Unexpected identifier \"{name}\""))
}

fn the_hint_the_service_answers_with(stmt: &r::Statement) -> Option<&str> {
    let mut stack = vec![r::visit::Node::Statement(stmt)];
    let mut answer = None;
    while let Some(node) = stack.pop() {
        if let Some(hint) = kept_hint_list(node).and_then(<[_]>::first) {
            answer = Some(hint.name.as_str());
        }
        push_children_a_rule_reads(node, &mut stack);
    }
    answer
}

fn kept_hint_list(node: r::visit::Node<'_>) -> Option<&'_ [r::ResolvedOption]> {
    match node {
        r::visit::Node::Statement(stmt) => Some(stmt.hint_list()),
        r::visit::Node::AnalyticFunctionGroup(group) => {
            Some(&group.partition_by.as_ref()?.hint_list)
        }
        r::visit::Node::Scan(scan) => match scan {
            r::Scan::Project(_)
            | r::Scan::Table(_)
            | r::Scan::Array(_)
            | r::Scan::Join(_)
            | r::Scan::Aggregate(_)
            | r::Scan::OrderBy(_)
            | r::Scan::SetOperation(_) => Some(scan.hint_list()),
            r::Scan::SingleRow
            | r::Scan::RelationArgument(_)
            | r::Scan::Tvf(_)
            | r::Scan::Sample(_)
            | r::Scan::Filter(_)
            | r::Scan::DifferentialPrivacyAggregate(_)
            | r::Scan::AggregationThresholdAggregate(_)
            | r::Scan::Pivot(_)
            | r::Scan::Unpivot(_)
            | r::Scan::Analytic(_)
            | r::Scan::MatchRecognize(_)
            | r::Scan::LimitOffset(_)
            | r::Scan::Recursive(_)
            | r::Scan::RecursiveRef(_)
            | r::Scan::With(_)
            | r::Scan::WithRef(_)
            | r::Scan::GraphRef(_)
            | r::Scan::GraphPattern(_)
            | r::Scan::GraphNode(_)
            | r::Scan::GraphEdge(_)
            | r::Scan::GraphPath(_)
            | r::Scan::GraphLinear(_)
            | r::Scan::GraphTable(_)
            | r::Scan::GraphCall(_) => None,
        },
        _ => None,
    }
}

fn runs_as_a_ddl_job(stmt: &r::Statement) -> bool {
    match stmt {
        r::Statement::CreateTable(_)
        | r::Statement::CreateExternalTable(_)
        | r::Statement::CreateSnapshotTable(_)
        | r::Statement::CreateSchema(_)
        | r::Statement::CreateView(_)
        | r::Statement::CreateMaterializedView(_)
        | r::Statement::CreateFunction(_)
        | r::Statement::CreateTableFunction(_)
        | r::Statement::CreateProcedure(_)
        | r::Statement::CreatePropertyGraph(_)
        | r::Statement::CreateRowAccessPolicy(_)
        | r::Statement::Drop(_)
        | r::Statement::DropFunction(_)
        | r::Statement::DropTableFunction(_)
        | r::Statement::DropMaterializedView(_)
        | r::Statement::DropSnapshotTable(_)
        | r::Statement::DropRowAccessPolicy(_)
        | r::Statement::CreateEntity(_)
        | r::Statement::AlterEntity(_)
        | r::Statement::CreateIndex(_)
        | r::Statement::AlterIndex(_)
        | r::Statement::DropIndex(_)
        | r::Statement::AlterObject(_)
        | r::Statement::AlterTableSetOptions(_)
        | r::Statement::CreateConnection(_)
        | r::Statement::CreateExternalSchema(_)
        | r::Statement::Undrop(_) => true,
        r::Statement::Query(_)
        | r::Statement::CreateTableAsSelect(_)
        | r::Statement::CreateModel(_)
        | r::Statement::ExportData(_)
        | r::Statement::ExportModel(_)
        | r::Statement::LoadData(_)
        | r::Statement::Assert(_)
        | r::Statement::Call(_)
        | r::Statement::Insert(_)
        | r::Statement::Delete(_)
        | r::Statement::Update(_)
        | r::Statement::Merge(_)
        | r::Statement::Truncate(_)
        | r::Statement::Grant(_)
        | r::Statement::Revoke(_)
        | r::Statement::Begin(_)
        | r::Statement::Commit(_)
        | r::Statement::Rollback(_) => false,
    }
}

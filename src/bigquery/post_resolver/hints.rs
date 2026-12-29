use super::*;

/// Refuses a hint ahead of a DDL statement.
pub(super) fn ddl_statement_hint(stmt: &r::Statement) -> Result<()> {
    // BigQuery runs a statement that creates a table or a model from a query as that query.
    let runs_as_query = matches!(
        stmt,
        r::Statement::CreateTableAsSelect(_) | r::Statement::CreateModel(_)
    );
    if stmt.category() != StatementCategory::Ddl || runs_as_query {
        return Ok(());
    }
    Err(invalid!("Hints (@{{...}}) are unsupported."))
}

pub(super) fn query_plan_hint(
    stmt: &r::Statement,
    statement_hints: &[r::ResolvedOption],
) -> Result<()> {
    if matches!(
        stmt.category(),
        StatementCategory::Dml | StatementCategory::Dcl
    ) {
        return Ok(());
    }
    let hint = last_kept_hint(stmt).or_else(|| statement_hints.first());
    reject_if(hint.map(|hint| format!("Unexpected identifier \"{}\"", hint.name)))
}

fn last_kept_hint(stmt: &r::Statement) -> Option<&r::ResolvedOption> {
    let mut stack = vec![r::visit::Node::Statement(stmt)];
    let mut last = None;
    while let Some(node) = stack.pop() {
        last = kept_hint_list(node).and_then(<[_]>::first).or(last);
        push_children_except_options(node, &mut stack);
    }
    last
}

fn kept_hint_list(node: r::visit::Node<'_>) -> Option<&'_ [r::ResolvedOption]> {
    match node {
        r::visit::Node::AnalyticFunctionGroup(group) => {
            Some(&group.partition_by.as_ref()?.hint_list)
        }
        r::visit::Node::Scan(
            scan @ (r::Scan::Project(_)
            | r::Scan::Table(_)
            | r::Scan::Array(_)
            | r::Scan::Join(_)
            | r::Scan::Aggregate(_)
            | r::Scan::OrderBy(_)
            | r::Scan::SetOperation(_)
            | r::Scan::GraphNode(_)),
        ) => Some(scan.hint_list()),
        r::visit::Node::Scan(r::Scan::GraphEdge(edge)) => {
            let hints = [&edge.lhs_hint_list, &edge.hint_list, &edge.rhs_hint_list];
            hints
                .into_iter()
                .rfind(|hints| !hints.is_empty())
                .map(|hints| &**hints)
        }
        r::visit::Node::Scan(r::Scan::GraphPath(path)) => Some(&path.path_hint_list),
        // The hint of a lone MATCH in GRAPH_TABLE is dropped.
        r::visit::Node::Scan(r::Scan::GraphLinear(linear)) => {
            let mut patterns = linear.scan_list.iter().rev().filter_map(|scan| match scan {
                r::Scan::GraphPattern(pattern) => Some(&*pattern.hint_list),
                _ => None,
            });
            patterns.find(|hints| !hints.is_empty())
        }
        _ => None,
    }
}

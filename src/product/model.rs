use crate::ascii::NameSet;
use crate::ast;
use crate::ast::visit::Node;

pub(crate) const TRAINING_OPTIONS_CANNOT_BE_EMPTY: &str = "training options cannot be empty";

pub(crate) fn writes_no_training_option(stmt: &ast::CreateModelStatement) -> bool {
    let answers_its_connection_first = stmt.is_remote && stmt.with_connection.is_some();
    !answers_its_connection_first
        && stmt
            .options
            .as_ref()
            .is_none_or(|options| options.entries.is_empty())
}

pub(crate) fn queries_of(stmt: &ast::CreateModelStatement) -> impl Iterator<Item = &ast::Query> {
    stmt.query.iter().chain(
        stmt.queries
            .iter()
            .flat_map(|list| list.queries.iter().map(|aliased| &*aliased.query)),
    )
}

pub(crate) fn graphs_read_by(query: &ast::Query) -> impl Iterator<Item = &ast::PathExpression> {
    Node::Query(query)
        .descendants()
        .filter_map(|node| match node {
            Node::GraphTableQuery(graph) => graph.graph.as_ref(),
            Node::GqlGraphPatternQuery(graph) => graph.graph.as_ref(),
            Node::GqlLinearOpsQuery(graph) => graph.graph.as_ref(),
            _ => None,
        })
}

pub(crate) fn transform_calls_a_function_or_repeats_a_name(
    stmt: &ast::CreateModelStatement,
) -> bool {
    let Some(transform) = &stmt.transform else {
        return false;
    };
    let calls_a_function = Node::TransformClause(transform).descendants().any(|node| {
        matches!(
            node,
            Node::Expr(ast::Expr::FunctionCall { .. } | ast::Expr::AnalyticFunctionCall { .. })
        )
    });
    let mut names = NameSet::default();
    let repeats_a_name = transform
        .select_list
        .iter()
        .filter_map(transform_output_name)
        .any(|name| !names.insert(name));
    calls_a_function || repeats_a_name
}

fn transform_output_name(column: &ast::SelectColumn) -> Option<&str> {
    let ast::SelectColumn::Expr { expr, alias, .. } = column else {
        return None;
    };
    match (alias, expr) {
        (Some(alias), _) => Some(alias.name.as_str()),
        (None, ast::Expr::Path(path)) => path.names.last().map(ast::Identifier::as_str),
        (None, _) => None,
    }
}
